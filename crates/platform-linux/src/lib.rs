//! Linux AT-SPI, X11, and passive evdev capture adapter for `draftback`.

#[cfg(target_os = "linux")]
mod atspi;
#[cfg(target_os = "linux")]
mod evdev;
#[cfg(target_os = "linux")]
mod x11_title;

#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_os = "linux"))]
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draftback_core::{
    AppContext, CaptureError, CaptureEvent, KeyInput, PermissionStatus, PlatformCapture,
    PrivacyConfig,
};

#[cfg(target_os = "linux")]
pub use evdev::{EvdevTapHandle, KeystrokeEvent};

/// Details about the currently focused Linux accessibility element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusDiagnostics {
    pub app_name: Option<String>,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
    pub role: Option<String>,
    pub is_secure: bool,
    pub blocked_by_privacy: bool,
    pub atspi_available: bool,
    pub fallback_reason: Option<String>,
}

/// Result of a single focus and snapshot poll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureStep {
    None,
    SelfApp,
    Blocked,
    Snapshot(CaptureEvent),
    FallbackContext(AppContext),
}

/// Linux AT-SPI snapshots with passive evdev fallback capture.
pub struct LinuxCapture {
    #[cfg(target_os = "linux")]
    accessibility: atspi::AtspiMonitor,
    #[cfg(target_os = "linux")]
    last_diagnostics: std::sync::Mutex<Option<FocusDiagnostics>>,
    #[cfg(target_os = "linux")]
    keystrokes_allowed: Arc<AtomicBool>,
}

impl Default for LinuxCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxCapture {
    /// Creates a backend and starts a lightweight AT-SPI focus-event listener.
    pub fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            let keystrokes_allowed = Arc::new(AtomicBool::new(false));
            Self {
                accessibility: atspi::AtspiMonitor::new(Arc::clone(&keystrokes_allowed)),
                last_diagnostics: std::sync::Mutex::new(None),
                keystrokes_allowed,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {}
        }
    }

    /// Performs a focus check and reads text only after privacy rules allow it.
    pub fn poll_once(
        &self,
        privacy: &PrivacyConfig,
        self_pid: u32,
    ) -> Result<CaptureStep, CaptureError> {
        #[cfg(target_os = "linux")]
        {
            let result = self.accessibility.snapshot(privacy, self_pid);
            let (step, diagnostics) = match result {
                Ok(atspi::SnapshotResult::NoFocus(reason)) => match x11_title::active_window() {
                    Some(window) => {
                        let context = window.context();
                        let self_app = is_self_app(&context);
                        let allowed = context_is_allowed(privacy, &context, false);
                        let step = if self_app {
                            CaptureStep::SelfApp
                        } else if allowed {
                            CaptureStep::FallbackContext(context.clone())
                        } else {
                            CaptureStep::Blocked
                        };
                        (
                            step,
                            FocusDiagnostics {
                                app_name: Some(context.app_name),
                                bundle_id: context.bundle_id,
                                window_title: context.window_title,
                                role: None,
                                is_secure: false,
                                blocked_by_privacy: !self_app && !allowed,
                                atspi_available: self.accessibility.is_available(),
                                fallback_reason: Some(reason),
                            },
                        )
                    }
                    None => (CaptureStep::Blocked, self.empty_diagnostics(Some(reason))),
                },
                Ok(atspi::SnapshotResult::Blocked {
                    context,
                    role,
                    is_secure,
                }) => (
                    CaptureStep::Blocked,
                    FocusDiagnostics {
                        app_name: Some(context.app_name),
                        bundle_id: context.bundle_id,
                        window_title: context.window_title,
                        role: Some(role),
                        is_secure,
                        blocked_by_privacy: true,
                        atspi_available: true,
                        fallback_reason: None,
                    },
                ),
                Ok(atspi::SnapshotResult::SelfApp {
                    context,
                    role,
                    is_secure,
                }) => (
                    CaptureStep::SelfApp,
                    diagnostics_for(context, Some(role), is_secure, true, false, None),
                ),
                Ok(atspi::SnapshotResult::Context(context, role, is_secure)) => {
                    let self_app = is_self_app(&context);
                    let allowed = context_is_allowed(privacy, &context, is_secure);
                    let step = if self_app {
                        CaptureStep::SelfApp
                    } else if allowed {
                        CaptureStep::FallbackContext(context.clone())
                    } else {
                        CaptureStep::Blocked
                    };
                    (
                        step,
                        diagnostics_for(
                            context,
                            Some(role),
                            is_secure,
                            true,
                            !self_app && !allowed,
                            None,
                        ),
                    )
                }
                Ok(atspi::SnapshotResult::Text {
                    context,
                    role,
                    text,
                    is_secure,
                }) => {
                    if is_self_app(&context) {
                        (
                            CaptureStep::SelfApp,
                            diagnostics_for(context, Some(role), is_secure, true, false, None),
                        )
                    } else {
                        let event = CaptureEvent::TextSnapshot {
                            context: context.clone(),
                            text,
                            timestamp_ms: current_timestamp_ms(),
                        };
                        (
                            CaptureStep::Snapshot(event),
                            diagnostics_for(context, Some(role), is_secure, true, false, None),
                        )
                    }
                }
                Err(reason) => match x11_title::active_window() {
                    Some(window) => {
                        let context = window.context();
                        let self_app = is_self_app(&context);
                        let allowed = context_is_allowed(privacy, &context, false);
                        let step = if self_app {
                            CaptureStep::SelfApp
                        } else if allowed {
                            CaptureStep::FallbackContext(context.clone())
                        } else {
                            CaptureStep::Blocked
                        };
                        (
                            step,
                            FocusDiagnostics {
                                app_name: Some(context.app_name),
                                bundle_id: context.bundle_id,
                                window_title: context.window_title,
                                role: None,
                                is_secure: false,
                                blocked_by_privacy: !self_app && !allowed,
                                atspi_available: false,
                                fallback_reason: Some(reason),
                            },
                        )
                    }
                    None => (CaptureStep::Blocked, self.empty_diagnostics(Some(reason))),
                },
            };
            let allow_keystrokes = match &step {
                CaptureStep::Snapshot(_) => true,
                CaptureStep::FallbackContext(context) => {
                    fallback_keystrokes_allowed(privacy, context, &diagnostics)
                }
                CaptureStep::None | CaptureStep::SelfApp | CaptureStep::Blocked => false,
            };
            self.keystrokes_allowed
                .store(allow_keystrokes, Ordering::Release);
            if let Ok(mut last) = self.last_diagnostics.lock() {
                *last = Some(diagnostics);
            }
            Ok(step)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (privacy, self_pid);
            Ok(CaptureStep::None)
        }
    }

    /// Starts a passive keyboard reader. The callback runs on its reader thread.
    pub fn start_keystroke_tap<F>(&self, callback: F) -> Result<EvdevTapHandle, CaptureError>
    where
        F: FnMut(KeystrokeEvent) + Send + 'static,
    {
        #[cfg(target_os = "linux")]
        {
            let mut callback = callback;
            let keystrokes_allowed = Arc::clone(&self.keystrokes_allowed);
            evdev::start_keystroke_tap(move |event| match event {
                KeystrokeEvent::Key { .. } if !keystrokes_allowed.load(Ordering::Acquire) => {}
                _ => callback(event),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = callback;
            Err(CaptureError::Platform(
                "Linux evdev capture is only available on Linux".to_string(),
            ))
        }
    }

    /// Linux M1 does not identify IBus/fcitx input methods yet.
    pub fn current_input_source_id(&self) -> Option<String> {
        None
    }

    /// Returns metadata only; this method never reads or returns focused text.
    pub fn inspect_focus(&self, _privacy: &PrivacyConfig) -> Option<FocusDiagnostics> {
        #[cfg(target_os = "linux")]
        {
            self.last_diagnostics.lock().ok()?.clone()
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    /// Waits briefly for the AT-SPI listener/focus event and returns the first allowed snapshot.
    ///
    /// This is intended for one-shot CLI capture; the daemon should keep polling instead.
    pub fn capture_snapshot_wait(
        &self,
        privacy: &PrivacyConfig,
        timeout: Duration,
    ) -> Result<Option<CaptureEvent>, CaptureError> {
        #[cfg(target_os = "linux")]
        let started_at = Instant::now();
        #[cfg(not(target_os = "linux"))]
        let started_at = std::time::Instant::now();
        loop {
            if let CaptureStep::Snapshot(event) = self.poll_once(privacy, std::process::id())? {
                return Ok(Some(event));
            }
            let Some(remaining) = timeout.checked_sub(started_at.elapsed()) else {
                return Ok(None);
            };
            if remaining.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(remaining.min(Duration::from_millis(25)));
        }
    }

    #[cfg(target_os = "linux")]
    fn empty_diagnostics(&self, reason: Option<String>) -> FocusDiagnostics {
        FocusDiagnostics {
            app_name: None,
            bundle_id: None,
            window_title: None,
            role: None,
            is_secure: false,
            blocked_by_privacy: false,
            atspi_available: self.accessibility.is_available(),
            fallback_reason: reason,
        }
    }
}

impl PlatformCapture for LinuxCapture {
    fn name(&self) -> &'static str {
        "linux-atspi"
    }

    fn permission_status(&self) -> PermissionStatus {
        #[cfg(target_os = "linux")]
        {
            PermissionStatus {
                accessibility: self.accessibility.is_available(),
                input_monitoring: evdev::has_readable_keyboard(),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            PermissionStatus {
                accessibility: false,
                input_monitoring: false,
            }
        }
    }

    fn capture_snapshot(
        &self,
        privacy: &PrivacyConfig,
    ) -> Result<Option<CaptureEvent>, CaptureError> {
        match self.poll_once(privacy, std::process::id())? {
            CaptureStep::Snapshot(event) => Ok(Some(event)),
            _ => Ok(None),
        }
    }
}

#[cfg(target_os = "linux")]
fn diagnostics_for(
    context: AppContext,
    role: Option<String>,
    is_secure: bool,
    atspi_available: bool,
    blocked_by_privacy: bool,
    fallback_reason: Option<String>,
) -> FocusDiagnostics {
    FocusDiagnostics {
        app_name: Some(context.app_name),
        bundle_id: context.bundle_id,
        window_title: context.window_title,
        role,
        is_secure,
        blocked_by_privacy,
        atspi_available,
        fallback_reason,
    }
}

#[cfg(any(target_os = "linux", test))]
fn is_self_app(context: &AppContext) -> bool {
    let app = context.app_name.to_ascii_lowercase();
    let id = context
        .bundle_id
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        app.as_str(),
        "draftback" | "draftback-ui" | "draftback-daemon"
    ) || id.contains("draftback")
}

#[cfg(any(target_os = "linux", test))]
fn context_is_allowed(
    privacy: &PrivacyConfig,
    context: &AppContext,
    is_secure_field: bool,
) -> bool {
    privacy.is_allowed(context.bundle_id.as_deref(), is_secure_field)
        && privacy.is_allowed(Some(&context.app_name), is_secure_field)
}

#[cfg(any(target_os = "linux", test))]
fn fallback_keystrokes_allowed(
    privacy: &PrivacyConfig,
    context: &AppContext,
    diagnostics: &FocusDiagnostics,
) -> bool {
    diagnostics.atspi_available
        && diagnostics.fallback_reason.is_none()
        && context_is_allowed(privacy, context, diagnostics.is_secure)
        && !is_self_app(context)
}

/// Maps common Linux evdev keycodes to unshifted logical inputs.
///
/// The function uses Linux input-event numeric codes and stays available on
/// non-Linux hosts so its mapping is unit-tested without physical devices.
pub fn map_keycode(code: u16) -> Option<KeyInput> {
    map_keycode_with_shift(code, false)
}

/// Maps a US-ANSI evdev keycode while applying the current Shift modifier.
pub fn map_keycode_with_shift(code: u16, shift: bool) -> Option<KeyInput> {
    let ch = match code {
        2..=10 => char::from(b'1' + u8::try_from(code - 2).ok()?),
        11 => '0',
        12 => {
            if shift {
                '_'
            } else {
                '-'
            }
        }
        13 => {
            if shift {
                '+'
            } else {
                '='
            }
        }
        16 => {
            if shift {
                'Q'
            } else {
                'q'
            }
        }
        17 => {
            if shift {
                'W'
            } else {
                'w'
            }
        }
        18 => {
            if shift {
                'E'
            } else {
                'e'
            }
        }
        19 => {
            if shift {
                'R'
            } else {
                'r'
            }
        }
        20 => {
            if shift {
                'T'
            } else {
                't'
            }
        }
        21 => {
            if shift {
                'Y'
            } else {
                'y'
            }
        }
        22 => {
            if shift {
                'U'
            } else {
                'u'
            }
        }
        23 => {
            if shift {
                'I'
            } else {
                'i'
            }
        }
        24 => {
            if shift {
                'O'
            } else {
                'o'
            }
        }
        25 => {
            if shift {
                'P'
            } else {
                'p'
            }
        }
        26 => {
            if shift {
                '{'
            } else {
                '['
            }
        }
        27 => {
            if shift {
                '}'
            } else {
                ']'
            }
        }
        30 => {
            if shift {
                'A'
            } else {
                'a'
            }
        }
        31 => {
            if shift {
                'S'
            } else {
                's'
            }
        }
        32 => {
            if shift {
                'D'
            } else {
                'd'
            }
        }
        33 => {
            if shift {
                'F'
            } else {
                'f'
            }
        }
        34 => {
            if shift {
                'G'
            } else {
                'g'
            }
        }
        35 => {
            if shift {
                'H'
            } else {
                'h'
            }
        }
        36 => {
            if shift {
                'J'
            } else {
                'j'
            }
        }
        37 => {
            if shift {
                'K'
            } else {
                'k'
            }
        }
        38 => {
            if shift {
                'L'
            } else {
                'l'
            }
        }
        39 => {
            if shift {
                ':'
            } else {
                ';'
            }
        }
        40 => {
            if shift {
                '"'
            } else {
                '\''
            }
        }
        41 => {
            if shift {
                '~'
            } else {
                '`'
            }
        }
        43 => {
            if shift {
                '|'
            } else {
                '\\'
            }
        }
        44 => {
            if shift {
                'Z'
            } else {
                'z'
            }
        }
        45 => {
            if shift {
                'X'
            } else {
                'x'
            }
        }
        46 => {
            if shift {
                'C'
            } else {
                'c'
            }
        }
        47 => {
            if shift {
                'V'
            } else {
                'v'
            }
        }
        48 => {
            if shift {
                'B'
            } else {
                'b'
            }
        }
        49 => {
            if shift {
                'N'
            } else {
                'n'
            }
        }
        50 => {
            if shift {
                'M'
            } else {
                'm'
            }
        }
        51 => {
            if shift {
                '<'
            } else {
                ','
            }
        }
        52 => {
            if shift {
                '>'
            } else {
                '.'
            }
        }
        53 => {
            if shift {
                '?'
            } else {
                '/'
            }
        }
        57 => ' ',
        _ => {
            return match code {
                14 => Some(KeyInput::Backspace),
                15 => Some(KeyInput::Tab),
                28 => Some(KeyInput::Enter),
                _ => None,
            };
        }
    };

    // Number-row keys have shifted punctuation rather than shifted digits.
    let ch = if shift {
        match code {
            2 => '!',
            3 => '@',
            4 => '#',
            5 => '$',
            6 => '%',
            7 => '^',
            8 => '&',
            9 => '*',
            10 => '(',
            11 => ')',
            _ => ch,
        }
    } else {
        ch
    };
    Some(KeyInput::Char(ch))
}

#[cfg(target_os = "linux")]
fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(not(target_os = "linux"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeystrokeEvent {
    Key { key: KeyInput, timestamp_ms: u64 },
    OpenUiHotkey,
}

#[cfg(not(target_os = "linux"))]
pub struct EvdevTapHandle {
    _private: (),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_lowercase_letter_keys() {
        assert_eq!(map_keycode(30), Some(KeyInput::Char('a')));
        assert_eq!(map_keycode(48), Some(KeyInput::Char('b')));
        assert_eq!(map_keycode(44), Some(KeyInput::Char('z')));
    }

    #[test]
    fn applies_shift_to_letters() {
        assert_eq!(map_keycode_with_shift(30, true), Some(KeyInput::Char('A')));
        assert_eq!(map_keycode_with_shift(48, true), Some(KeyInput::Char('B')));
    }

    #[test]
    fn maps_number_row_and_shifted_symbols() {
        assert_eq!(map_keycode(2), Some(KeyInput::Char('1')));
        assert_eq!(map_keycode(11), Some(KeyInput::Char('0')));
        assert_eq!(map_keycode_with_shift(2, true), Some(KeyInput::Char('!')));
        assert_eq!(map_keycode_with_shift(11, true), Some(KeyInput::Char(')')));
    }

    #[test]
    fn maps_backspace_enter_tab_and_space() {
        assert_eq!(map_keycode(14), Some(KeyInput::Backspace));
        assert_eq!(map_keycode(28), Some(KeyInput::Enter));
        assert_eq!(map_keycode(15), Some(KeyInput::Tab));
        assert_eq!(map_keycode(57), Some(KeyInput::Char(' ')));
    }

    #[test]
    fn maps_us_punctuation_with_shift() {
        assert_eq!(map_keycode(12), Some(KeyInput::Char('-')));
        assert_eq!(map_keycode_with_shift(12, true), Some(KeyInput::Char('_')));
        assert_eq!(map_keycode(53), Some(KeyInput::Char('/')));
        assert_eq!(map_keycode_with_shift(53, true), Some(KeyInput::Char('?')));
        assert_eq!(map_keycode_with_shift(26, true), Some(KeyInput::Char('{')));
    }

    #[test]
    fn returns_none_for_unmapped_keys() {
        assert_eq!(map_keycode(0), None);
        assert_eq!(map_keycode(1), None);
        assert_eq!(map_keycode(103), None);
    }

    #[test]
    fn privacy_filter_blocks_secure_and_denylisted_apps() {
        let privacy = PrivacyConfig::default();
        assert!(!privacy.is_allowed(Some("org.keepassxc.KeePassXC"), false));
        assert!(!privacy.is_allowed(Some("com.example.editor"), true));
        assert!(privacy.is_allowed(Some("org.gnome.TextEditor"), false));
    }

    #[test]
    fn privacy_filter_checks_app_name_when_bundle_id_is_unknown() {
        let privacy = PrivacyConfig::default();
        let context = AppContext {
            app_name: "KeePassXC".to_string(),
            bundle_id: Some(":1.42".to_string()),
            window_title: None,
        };
        assert!(!context_is_allowed(&privacy, &context, false));
    }

    #[test]
    fn fallback_keystrokes_require_live_atspi_and_privacy_approved_context() {
        let privacy = PrivacyConfig::default();
        let context = AppContext {
            app_name: "Text Editor".to_string(),
            bundle_id: Some("org.gnome.TextEditor".to_string()),
            window_title: Some("Untitled".to_string()),
        };
        let diagnostics = FocusDiagnostics {
            app_name: Some(context.app_name.clone()),
            bundle_id: context.bundle_id.clone(),
            window_title: context.window_title.clone(),
            role: Some("text".to_string()),
            is_secure: false,
            blocked_by_privacy: false,
            atspi_available: true,
            fallback_reason: None,
        };
        assert!(fallback_keystrokes_allowed(
            &privacy,
            &context,
            &diagnostics
        ));

        let mut unavailable = diagnostics.clone();
        unavailable.atspi_available = false;
        assert!(!fallback_keystrokes_allowed(
            &privacy,
            &context,
            &unavailable
        ));

        let mut uncertain_focus = diagnostics.clone();
        uncertain_focus.fallback_reason = Some("AT-SPI has not reported focus".to_string());
        assert!(!fallback_keystrokes_allowed(
            &privacy,
            &context,
            &uncertain_focus
        ));

        let secure = AppContext {
            app_name: "Text Editor".to_string(),
            bundle_id: Some("org.gnome.TextEditor".to_string()),
            window_title: None,
        };
        let mut secure_diagnostics = diagnostics;
        secure_diagnostics.is_secure = true;
        assert!(!fallback_keystrokes_allowed(
            &privacy,
            &secure,
            &secure_diagnostics
        ));
    }

    #[test]
    fn capture_backend_initializes_without_linux_devices() {
        let capture = LinuxCapture::new();
        assert_eq!(capture.name(), "linux-atspi");
        assert_eq!(capture.current_input_source_id(), None);
        #[cfg(not(target_os = "linux"))]
        {
            assert_eq!(
                capture.permission_status(),
                PermissionStatus {
                    accessibility: false,
                    input_monitoring: false,
                }
            );
            assert_eq!(
                capture
                    .poll_once(&PrivacyConfig::default(), std::process::id())
                    .unwrap(),
                CaptureStep::None
            );
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn non_linux_tap_returns_a_clear_unsupported_error() {
        let capture = LinuxCapture::new();
        assert!(matches!(
            capture.start_keystroke_tap(|_| {}),
            Err(CaptureError::Platform(_))
        ));
    }

    #[test]
    fn self_app_detection_is_case_insensitive() {
        let context = AppContext {
            app_name: "Draftback UI".to_string(),
            bundle_id: Some("org.example.DRAFTBACK".to_string()),
            window_title: None,
        };
        assert!(is_self_app(&context));
    }
}
