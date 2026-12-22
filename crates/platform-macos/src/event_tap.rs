//! Hardware `CGEventTap` keystroke capture filtering out synthetic IME events.

use std::ffi::c_void;
use std::io::{self, Write};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use draftback_core::{CaptureError, KeyInput};

type CGEventTapProxy = *mut c_void;
type CGEventRef = *mut c_void;
type CGEventMask = u64;
type CFMachPortRef = *mut c_void;
type CFRunLoopSourceRef = *mut c_void;
type CFRunLoopRef = *mut c_void;
type CFStringRef = *const c_void;

const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_SESSION_EVENT_TAP: u32 = 1;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;

const K_CG_EVENT_KEY_DOWN: u32 = 10;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;
const K_CG_EVENT_SOURCE_UNIX_PROCESS_ID: u32 = 41;
const K_CG_EVENT_SOURCE_USER_DATA: u32 = 42;
const K_CG_EVENT_SOURCE_STATE_ID: u32 = 45;

const K_CG_EVENT_FLAG_MASK_CONTROL: u64 = 1 << 18;
const K_CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 1 << 19;
const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 1 << 20;
const K_CG_EVENT_FLAG_MASK_SECONDARY_FN: u64 = 1 << 23;

const ALWAYS_IGNORED_MODIFIER_MASK: u64 =
    K_CG_EVENT_FLAG_MASK_CONTROL | K_CG_EVENT_FLAG_MASK_COMMAND | K_CG_EVENT_FLAG_MASK_SECONDARY_FN;

type CGEventTapCallBack = unsafe extern "C" fn(
    proxy: CGEventTapProxy,
    event_type: u32,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: CGEventMask,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
    fn CGEventGetFlags(event: CGEventRef) -> u64;
    fn CGEventKeyboardGetUnicodeString(
        event: CGEventRef,
        max_string_length: usize,
        actual_string_length: *mut usize,
        unicode_string: *mut u16,
    );
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: CFStringRef;

    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: CFMachPortRef,
        order: isize,
    ) -> CFRunLoopSourceRef;
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRunLoopRef);
}

/// A physical keystroke captured by `CGEventTap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardwareKeyEvent {
    pub key: KeyInput,
    pub timestamp_ms: u64,
}

/// Handle to a running background `CGEventTap` listener. Stops cleanly on drop.
pub struct KeystrokeTapHandle {
    rx: Receiver<HardwareKeyEvent>,
    run_loop: AtomicPtr<c_void>,
    ignore_option_shortcuts: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl KeystrokeTapHandle {
    /// Drains all currently queued hardware keystroke events without blocking.
    pub fn try_recv_all(&self) -> Vec<HardwareKeyEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            events.push(ev);
        }
        events
    }

    /// Waits up to `timeout` for at least one keystroke event, then drains any
    /// immediately queued events. Returns an empty `Vec` on timeout.
    pub fn recv_batch_timeout(&self, timeout: std::time::Duration) -> Vec<HardwareKeyEvent> {
        let mut events = Vec::new();
        if let Ok(first) = self.rx.recv_timeout(timeout) {
            events.push(first);
            while let Ok(ev) = self.rx.try_recv() {
                events.push(ev);
            }
        }
        events
    }

    /// Updates whether `Option` (`Alternate`) key combinations are filtered out.
    pub fn set_ignore_option_shortcuts(&self, ignore: bool) {
        self.ignore_option_shortcuts
            .store(ignore, Ordering::Release);
    }
}

impl Drop for KeystrokeTapHandle {
    fn drop(&mut self) {
        let rl = self.run_loop.swap(ptr::null_mut(), Ordering::AcqRel);
        if !rl.is_null() {
            unsafe {
                CFRunLoopStop(rl);
                CFRelease(rl);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

struct TapContext {
    tx: Sender<HardwareKeyEvent>,
    mach_port: CFMachPortRef,
    ignore_option_shortcuts: Arc<AtomicBool>,
    debug: bool,
}

/// Starts a listen-only `CGEventTap` on a background thread.
pub fn start_keystroke_tap(debug: bool) -> Result<KeystrokeTapHandle, CaptureError> {
    let (tx, rx) = mpsc::channel::<HardwareKeyEvent>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<usize, CaptureError>>();
    let ignore_option_shortcuts = Arc::new(AtomicBool::new(true));
    let bg_ignore_option = Arc::clone(&ignore_option_shortcuts);

    let thread = thread::Builder::new()
        .name("draftback-event-tap".to_string())
        .spawn(move || {
            let mut ctx = Box::new(TapContext {
                tx,
                mach_port: ptr::null_mut(),
                ignore_option_shortcuts: bg_ignore_option,
                debug,
            });
            let ctx_ptr = (&mut *ctx) as *mut TapContext as *mut c_void;

            let mask: CGEventMask = 1u64 << K_CG_EVENT_KEY_DOWN;
            let (port, tap_kind) = unsafe {
                let hid = CGEventTapCreate(
                    K_CG_HID_EVENT_TAP,
                    K_CG_HEAD_INSERT_EVENT_TAP,
                    K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                    mask,
                    event_tap_callback,
                    ctx_ptr,
                );
                if !hid.is_null() {
                    (hid, "HID")
                } else {
                    let sess = CGEventTapCreate(
                        K_CG_SESSION_EVENT_TAP,
                        K_CG_HEAD_INSERT_EVENT_TAP,
                        K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                        mask,
                        event_tap_callback,
                        ctx_ptr,
                    );
                    (sess, "Session")
                }
            };
            if port.is_null() {
                let _ = ready_tx.send(Err(CaptureError::PermissionDenied));
                return;
            }
            if debug {
                println!("debug tap: created on {tap_kind}");
                let _ = io::stdout().flush();
            }
            ctx.mach_port = port;

            let source = unsafe { CFMachPortCreateRunLoopSource(ptr::null(), port, 0) };
            if source.is_null() {
                unsafe { CFRelease(port) };
                let _ = ready_tx.send(Err(CaptureError::Platform(
                    "failed to create CFRunLoopSource for CGEventTap".to_string(),
                )));
                return;
            }

            let rl = unsafe { CFRunLoopGetCurrent() };
            unsafe {
                CFRetain(rl);
                CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
                CGEventTapEnable(port, true);
            }

            let _ = ready_tx.send(Ok(rl as usize));
            unsafe {
                CFRunLoopRun();
                CFRelease(source);
                CFRelease(port);
            }
        })
        .map_err(|err| {
            CaptureError::Platform(format!("failed to spawn event-tap thread: {err}"))
        })?;

    let rl_addr = ready_rx.recv().map_err(|_| {
        CaptureError::Platform("event-tap thread exited before ready".to_string())
    })??;

    Ok(KeystrokeTapHandle {
        rx,
        run_loop: AtomicPtr::new(rl_addr as *mut c_void),
        ignore_option_shortcuts,
        thread: Some(thread),
    })
}

unsafe extern "C" fn event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: u32,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef {
    if user_info.is_null() {
        return event;
    }
    let ctx = unsafe { &*(user_info as *const TapContext) };

    if event_type == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT
        || event_type == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
    {
        if !ctx.mach_port.is_null() {
            unsafe { CGEventTapEnable(ctx.mach_port, true) };
        }
        return event;
    }

    if event_type != K_CG_EVENT_KEY_DOWN || event.is_null() {
        return event;
    }

    let source_pid =
        unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_UNIX_PROCESS_ID) };
    let user_data = unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_USER_DATA) };
    let state_id = unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_STATE_ID) };
    let flags = unsafe { CGEventGetFlags(event) };

    let keycode = unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) };
    let mut utf16 = [0u16; 8];
    let mut actual_len: usize = 0;
    unsafe {
        CGEventKeyboardGetUnicodeString(event, utf16.len(), &mut actual_len, utf16.as_mut_ptr());
    }
    let unicode = String::from_utf16_lossy(&utf16[..actual_len.min(utf16.len())]);

    let ignore_option = ctx.ignore_option_shortcuts.load(Ordering::Acquire);
    let accepted = is_hardware_key_event(source_pid, flags, ignore_option);
    let mapped = if accepted {
        map_keycode_to_input(keycode, &unicode)
    } else {
        None
    };

    if ctx.debug {
        println!(
            "debug key: keycode={keycode} source_pid={source_pid} user_data={user_data} state_id={state_id} flags=0x{flags:x} unicode={unicode:?} mapped={mapped:?}"
        );
        let _ = io::stdout().flush();
    }

    if let Some(key) = mapped {
        let _ = ctx.tx.send(HardwareKeyEvent {
            key,
            timestamp_ms: current_timestamp_ms(),
        });
    }

    event
}

/// Returns `true` only for physical keyboard events without shortcut modifiers
/// (`Command`, `Control`, `Fn`, and optionally `Option`) and without synthetic IME source PID markers.
pub fn is_hardware_key_event(source_pid: i64, flags: u64, ignore_option: bool) -> bool {
    if source_pid != 0 {
        return false;
    }
    if (flags & ALWAYS_IGNORED_MODIFIER_MASK) != 0 {
        return false;
    }
    if ignore_option && (flags & K_CG_EVENT_FLAG_MASK_ALTERNATE) != 0 {
        return false;
    }
    true
}

/// Maps a macOS virtual keycode and UTF-16 unicode string to a `KeyInput`.
pub fn map_keycode_to_input(keycode: i64, unicode_chars: &str) -> Option<KeyInput> {
    match keycode {
        51 => Some(KeyInput::Backspace),
        36 | 76 => Some(KeyInput::Enter),
        48 => Some(KeyInput::Tab),
        // Esc, ForwardDelete, navigation keys, and F1..F20
        53
        | 117
        | 115
        | 116
        | 119
        | 121
        | 123..=126
        | 96..=101
        | 103
        | 105
        | 107
        | 109
        | 111
        | 113
        | 118
        | 120
        | 122 => None,
        _ => unicode_chars
            .chars()
            .find(|c| !c.is_control())
            .map(KeyInput::Char),
    }
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{
        K_CG_EVENT_FLAG_MASK_ALTERNATE, K_CG_EVENT_FLAG_MASK_COMMAND, K_CG_EVENT_FLAG_MASK_CONTROL,
        K_CG_EVENT_FLAG_MASK_SECONDARY_FN, is_hardware_key_event, map_keycode_to_input,
    };
    use draftback_core::KeyInput;

    #[test]
    fn filters_out_injected_ime_and_shortcut_events() {
        assert!(is_hardware_key_event(0, 0, true));
        // Shift (1 << 17) and Caps Lock (1 << 16) are normal typing modifiers.
        assert!(is_hardware_key_event(0, 1 << 17, true));
        assert!(is_hardware_key_event(0, 1 << 16, true));
        assert!(!is_hardware_key_event(1234, 0, true));
        assert!(!is_hardware_key_event(
            0,
            K_CG_EVENT_FLAG_MASK_COMMAND,
            true
        ));
        assert!(!is_hardware_key_event(
            0,
            K_CG_EVENT_FLAG_MASK_CONTROL,
            true
        ));
        assert!(!is_hardware_key_event(
            0,
            K_CG_EVENT_FLAG_MASK_SECONDARY_FN,
            true
        ));
        assert!(!is_hardware_key_event(
            0,
            K_CG_EVENT_FLAG_MASK_ALTERNATE,
            true
        ));
        assert!(is_hardware_key_event(
            0,
            K_CG_EVENT_FLAG_MASK_ALTERNATE,
            false
        ));
    }

    #[test]
    fn maps_special_and_text_keycodes() {
        assert_eq!(map_keycode_to_input(51, "\x08"), Some(KeyInput::Backspace));
        assert_eq!(map_keycode_to_input(36, "\r"), Some(KeyInput::Enter));
        assert_eq!(map_keycode_to_input(48, "\t"), Some(KeyInput::Tab));
        assert_eq!(map_keycode_to_input(123, ""), None);
        assert_eq!(map_keycode_to_input(0, "a"), Some(KeyInput::Char('a')));
    }
}
