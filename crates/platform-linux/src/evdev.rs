//! Passive evdev keyboard capture; devices are never grabbed.

use std::fs;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use draftback_core::{CaptureError, KeyInput};
use evdev::{Device, EventType, KeyCode};

use crate::map_keycode_with_shift;

/// Event delivered by the evdev tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeystrokeEvent {
    Key {
        key: KeyInput,
        timestamp_ms: u64,
    },
    /// Passive `Ctrl+Shift+D` activation chord.
    OpenUiHotkey,
}

/// Handle for a passive evdev listener. Dropping it stops its reader thread.
pub struct EvdevTapHandle {
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for EvdevTapHandle {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
struct Modifiers {
    ctrl: bool,
    shift: bool,
    alt: bool,
    super_key: bool,
}

impl Modifiers {
    fn update(&mut self, code: u16, down: bool) -> bool {
        match code {
            29 | 97 => self.ctrl = down,
            42 | 54 => self.shift = down,
            56 | 100 => self.alt = down,
            125 | 126 => self.super_key = down,
            _ => return false,
        }
        true
    }
}

pub fn start_keystroke_tap<F>(mut callback: F) -> Result<EvdevTapHandle, CaptureError>
where
    F: FnMut(KeystrokeEvent) + Send + 'static,
{
    let mut devices = keyboard_devices()?;
    if devices.is_empty() {
        return Err(CaptureError::PermissionDenied);
    }
    let stopped = Arc::new(AtomicBool::new(false));
    let thread_stopped = Arc::clone(&stopped);
    let thread = thread::Builder::new()
        .name("draftback-linux-evdev".to_string())
        .spawn(move || {
            let mut modifiers = Modifiers::default();
            let mut poll_fds: Vec<libc::pollfd> = devices
                .iter()
                .map(|device| libc::pollfd {
                    fd: device.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect();

            while !thread_stopped.load(Ordering::Acquire) {
                let ready = unsafe {
                    libc::poll(poll_fds.as_mut_ptr(), poll_fds.len() as libc::nfds_t, 500)
                };
                if ready <= 0 {
                    continue;
                }

                for (idx, device) in devices.iter_mut().enumerate() {
                    if poll_fds[idx].revents & libc::POLLIN == 0 {
                        if poll_fds[idx].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)
                            != 0
                        {
                            poll_fds[idx].fd = -1;
                        }
                        continue;
                    }
                    let Ok(events) = device.fetch_events() else {
                        poll_fds[idx].fd = -1;
                        continue;
                    };
                    for event in events {
                        if event.event_type() != EventType::KEY || event.value() == 2 {
                            continue;
                        }
                        let code = event.code();
                        let is_down = event.value() == 1;
                        if modifiers.update(code, is_down) {
                            continue;
                        }
                        if !is_down {
                            continue;
                        }
                        if code == KeyCode::KEY_D.code()
                            && modifiers.ctrl
                            && modifiers.shift
                            && !modifiers.alt
                            && !modifiers.super_key
                        {
                            callback(KeystrokeEvent::OpenUiHotkey);
                            continue;
                        }
                        // Ctrl/Alt/Super shortcuts are deliberately not buffered.
                        // AltGr is currently treated as Alt; IME/synthetic origin is unavailable
                        // in the evdev stream, so devices must not be grabbed.
                        if modifiers.ctrl || modifiers.alt || modifiers.super_key {
                            continue;
                        }
                        if let Some(key) = map_keycode_with_shift(code, modifiers.shift) {
                            callback(KeystrokeEvent::Key {
                                key,
                                timestamp_ms: current_timestamp_ms(),
                            });
                        }
                    }
                }
            }
        })
        .map_err(|error| {
            CaptureError::Platform(format!("failed to spawn evdev reader thread: {error}"))
        })?;

    Ok(EvdevTapHandle {
        stopped,
        thread: Some(thread),
    })
}

pub fn has_readable_keyboard() -> bool {
    keyboard_devices().is_ok_and(|devices| !devices.is_empty())
}

fn keyboard_devices() -> Result<Vec<Device>, CaptureError> {
    let entries = fs::read_dir("/dev/input")
        .map_err(|error| CaptureError::Platform(format!("cannot enumerate /dev/input: {error}")))?;
    let mut devices = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_event_device(&path) {
            continue;
        }
        let Ok(device) = Device::open(&path) else {
            continue;
        };
        if device
            .supported_keys()
            .is_some_and(|keys| keys.contains(KeyCode::KEY_A))
        {
            devices.push(device);
        }
    }
    Ok(devices)
}

fn is_event_device(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.strip_prefix("event").is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
            })
        })
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{Modifiers, is_event_device};
    use std::path::Path;

    #[test]
    fn identifies_event_device_names_only() {
        assert!(is_event_device(Path::new("/dev/input/event0")));
        assert!(!is_event_device(Path::new("/dev/input/mouse0")));
        assert!(!is_event_device(Path::new("/dev/input/eventx")));
    }

    #[test]
    fn tracks_modifier_press_and_release() {
        let mut modifiers = Modifiers::default();
        assert!(modifiers.update(29, true));
        assert!(modifiers.ctrl);
        assert!(modifiers.update(29, false));
        assert!(!modifiers.ctrl);
        assert!(!modifiers.update(200, true));
    }
}
