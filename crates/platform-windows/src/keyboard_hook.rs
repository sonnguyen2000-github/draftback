//! Low-level Windows keyboard hook (`WH_KEYBOARD_LL`) filtering synthetic IME events.
//!
//! Callback execution is strictly non-blocking: it copies the key event into an `mpsc` channel
//! and performs zero COM/UIA/disk work so Windows never drops the hook for exceeding
//! `LowLevelHooksTimeout`.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use draftback_core::{CaptureError, KeyInput};
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, GetKeyboardState, ToUnicodeEx, VK_BACK, VK_CAPITAL,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_PACKET, VK_RETURN, VK_RWIN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, HHOOK,
    KBDLLHOOKSTRUCT, MSG, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
};

use crate::is_injected_key_flags;

/// A physical keystroke captured by `WH_KEYBOARD_LL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardwareKeyEvent {
    pub key: KeyInput,
    pub timestamp_ms: u64,
}

struct HookContext {
    tx: Sender<HardwareKeyEvent>,
    ignore_alt_shortcuts: Arc<AtomicBool>,
    debug: bool,
}

static HOOK_CTX: OnceLock<std::sync::Mutex<Option<HookContext>>> = OnceLock::new();

fn hook_ctx_lock() -> &'static std::sync::Mutex<Option<HookContext>> {
    HOOK_CTX.get_or_init(|| std::sync::Mutex::new(None))
}

/// Handle to a running background `WH_KEYBOARD_LL` listener. Stops cleanly on drop.
pub struct KeystrokeTapHandle {
    rx: Receiver<HardwareKeyEvent>,
    thread_id: Arc<AtomicU32>,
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
    pub fn recv_batch_timeout(&self, timeout: Duration) -> Vec<HardwareKeyEvent> {
        let mut events = Vec::new();
        if let Ok(first) = self.rx.recv_timeout(timeout) {
            events.push(first);
            while let Ok(ev) = self.rx.try_recv() {
                events.push(ev);
            }
        }
        events
    }

    /// Updates whether `Alt`-modified shortcuts are ignored (mirrors macOS Option toggle).
    pub fn set_ignore_option_shortcuts(&self, ignore: bool) {
        self.ignore_option_shortcuts
            .store(ignore, Ordering::Relaxed);
    }
}

impl Drop for KeystrokeTapHandle {
    fn drop(&mut self) {
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        if let Ok(mut guard) = hook_ctx_lock().lock() {
            *guard = None;
        }
    }
}

pub(crate) fn start_keystroke_tap(debug: bool) -> Result<KeystrokeTapHandle, CaptureError> {
    let (tx, rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
    let ignore_option_shortcuts = Arc::new(AtomicBool::new(true));
    let thread_id_arc = Arc::new(AtomicU32::new(0));

    if let Ok(mut guard) = hook_ctx_lock().lock() {
        *guard = Some(HookContext {
            tx,
            ignore_alt_shortcuts: Arc::clone(&ignore_option_shortcuts),
            debug,
        });
    }

    let thread_id_for_thread = Arc::clone(&thread_id_arc);
    let handle = thread::Builder::new()
        .name("draftback-win-kbd-hook".to_string())
        .spawn(move || unsafe {
            let tid = GetCurrentThreadId();
            thread_id_for_thread.store(tid, Ordering::Release);

            let hook: HHOOK = match SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(low_level_keyboard_proc),
                HINSTANCE::default(),
                0,
            ) {
                Ok(h) => h,
                Err(err) => {
                    let _ = ready_tx.send(Err(format!("SetWindowsHookExW failed: {err}")));
                    return;
                }
            };

            let _ = ready_tx.send(Ok(tid));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {}

            let _ = UnhookWindowsHookEx(hook);
        })
        .map_err(|err| {
            CaptureError::Platform(format!("failed to spawn keyboard hook thread: {err}"))
        })?;

    match ready_rx.recv() {
        Ok(Ok(_tid)) => Ok(KeystrokeTapHandle {
            rx,
            thread_id: thread_id_arc,
            ignore_option_shortcuts,
            thread: Some(handle),
        }),
        Ok(Err(msg)) => {
            let _ = handle.join();
            Err(CaptureError::Platform(msg))
        }
        Err(_) => {
            let _ = handle.join();
            Err(CaptureError::Platform(
                "keyboard hook thread exited unexpectedly".to_string(),
            ))
        }
    }
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && (wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN) {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };

        if !is_injected_key_flags(kb.flags.0) && kb.vkCode != u32::from(VK_PACKET.0) {
            let ctrl = is_key_down(VK_CONTROL.0);
            let win = is_key_down(VK_LWIN.0) || is_key_down(VK_RWIN.0);
            let alt = is_key_down(VK_MENU.0);

            if let Ok(guard) = hook_ctx_lock().try_lock()
                && let Some(ctx) = guard.as_ref()
            {
                let ignore_alt = ctx.ignore_alt_shortcuts.load(Ordering::Relaxed);
                // Allow AltGr (Ctrl+Alt) only when ignore_alt is false; otherwise skip shortcuts.
                let is_shortcut = ctrl || win || (ignore_alt && alt);

                if !is_shortcut {
                    if let Some(key) = translate_vk_to_input(kb.vkCode, kb.scanCode) {
                        if ctx.debug {
                            println!(
                                "debug key: vk={:#x} scan={:#x} -> {:?}",
                                kb.vkCode, kb.scanCode, key
                            );
                            let _ = io::stdout().flush();
                        }
                        let _ = ctx.tx.send(HardwareKeyEvent {
                            key,
                            timestamp_ms: current_timestamp_ms(),
                        });
                    }
                }
            }
        }
    }

    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn is_key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000) != 0 }
}

fn is_key_toggled(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(i32::from(vk)) as u16 & 0x0001) != 0 }
}

fn translate_vk_to_input(vk_code: u32, scan_code: u32) -> Option<KeyInput> {
    if vk_code == u32::from(VK_BACK.0) {
        return Some(KeyInput::Backspace);
    }
    if vk_code == u32::from(VK_RETURN.0) {
        return Some(KeyInput::Enter);
    }
    if vk_code == u32::from(VK_TAB.0) {
        return Some(KeyInput::Tab);
    }

    let mut key_state = [0u8; 256];
    let _ = unsafe { GetKeyboardState(&mut key_state) };
    if is_key_down(VK_SHIFT.0) {
        key_state[usize::from(VK_SHIFT.0)] |= 0x80;
    }
    if is_key_toggled(VK_CAPITAL.0) {
        key_state[usize::from(VK_CAPITAL.0)] |= 0x01;
    }

    let fg = unsafe { GetForegroundWindow() };
    let thread_id = if !fg.0.is_null() {
        unsafe { GetWindowThreadProcessId(fg, None) }
    } else {
        0
    };
    let hkl = unsafe { GetKeyboardLayout(thread_id) };

    let mut buf = [0u16; 8];
    // Flag 0x04 (Windows 10 1607+): do not modify keyboard dead-key state.
    let count = unsafe { ToUnicodeEx(vk_code, scan_code, &key_state, &mut buf, 0x04, hkl) };
    if count <= 0 {
        return None;
    }

    let s = String::from_utf16_lossy(&buf[..count as usize]);
    let ch = s.chars().next()?;
    if ch.is_control() {
        return None;
    }
    Some(KeyInput::Char(ch))
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
