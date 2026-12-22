//! Windows UI Automation and `WH_KEYBOARD_LL` capture adapter for `draftback`.

#[cfg(target_os = "windows")]
mod ime;
#[cfg(target_os = "windows")]
mod keyboard_hook;
#[cfg(target_os = "windows")]
mod uia;
#[cfg(target_os = "windows")]
mod window;

use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(target_os = "windows"))]
use draftback_core::KeyInput;
#[cfg_attr(not(target_os = "windows"), allow(unused_imports))]
use draftback_core::{
    AppContext, CaptureError, CaptureEvent, PermissionStatus, PlatformCapture, PrivacyConfig,
};

#[cfg(target_os = "windows")]
pub use keyboard_hook::{HardwareKeyEvent, KeystrokeTapHandle};
#[cfg(target_os = "windows")]
pub use window::is_current_process_elevated;

/// Non-Windows placeholder for `HardwareKeyEvent`.
#[cfg(not(target_os = "windows"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardwareKeyEvent {
    pub key: KeyInput,
    pub timestamp_ms: u64,
}

/// Diagnostic details about the currently focused Windows UI element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusDiagnostics {
    pub pid: u32,
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
    pub control_type: Option<String>,
    pub class_name: Option<String>,
    pub is_password: bool,
    pub value_settable: bool,
    pub has_string_value: bool,
    pub blocked_by_privacy: bool,
    pub elevated_window_blocked: bool,
}

/// Result of a single-pass focus + snapshot poll on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureStep {
    None,
    SelfApp,
    Blocked,
    ElevatedBlocked,
    Snapshot(CaptureEvent),
    FallbackContext(AppContext),
}

/// Windows UI Automation and `WH_KEYBOARD_LL` capture backend.
#[derive(Debug, Default)]
pub struct WindowsCapture;

impl WindowsCapture {
    /// Creates a new Windows capture backend instance.
    pub fn new() -> Self {
        Self
    }

    /// Returns `true` if the current process is running with elevated (Administrator) privileges.
    pub fn is_elevated(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            window::is_current_process_elevated()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    /// Starts the hardware `WH_KEYBOARD_LL` fallback listener for non-UIA controls.
    #[cfg(target_os = "windows")]
    pub fn start_keystroke_tap(&self, debug: bool) -> Result<KeystrokeTapHandle, CaptureError> {
        keyboard_hook::start_keystroke_tap(debug)
    }

    /// Returns an `input_source_id` compatible with `draftback_core::resolve_decode_mode_for_input_source`.
    pub fn current_input_source_id(&self) -> Option<String> {
        #[cfg(target_os = "windows")]
        {
            let fg = window::foreground_window_info()?;
            ime::current_input_source_id(fg.thread_id)
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    /// Performs a single-pass focus check and UIA snapshot read.
    #[cfg(target_os = "windows")]
    pub fn poll_once(
        &self,
        privacy: &PrivacyConfig,
        self_pid: u32,
    ) -> Result<CaptureStep, CaptureError> {
        let Some(fg) = window::foreground_window_info() else {
            return Ok(CaptureStep::None);
        };

        if fg.elevated_blocked {
            return Ok(CaptureStep::ElevatedBlocked);
        }

        if is_self_app(fg.pid, self_pid, fg.exe_name.as_deref(), &fg.app_name) {
            return Ok(CaptureStep::SelfApp);
        }

        if !privacy.is_allowed(fg.exe_name.as_deref(), false) {
            return Ok(CaptureStep::Blocked);
        }

        let context = AppContext {
            app_name: fg.app_name.clone(),
            bundle_id: fg.exe_name.clone(),
            window_title: fg.window_title.clone(),
        };

        if prefers_keystroke_fallback(fg.exe_name.as_deref()) {
            return Ok(CaptureStep::FallbackContext(context));
        }

        let uia_res = uia::read_focused_element();
        if uia_res.access_denied {
            return Ok(CaptureStep::ElevatedBlocked);
        }

        if !privacy.is_allowed(fg.exe_name.as_deref(), uia_res.is_password) {
            return Ok(CaptureStep::Blocked);
        }

        if is_terminal_element(uia_res.class_name.as_deref(), fg.window_title.as_deref()) {
            return Ok(CaptureStep::FallbackContext(context));
        }

        let Some(text) = uia_res.text else {
            return Ok(CaptureStep::FallbackContext(context));
        };

        Ok(CaptureStep::Snapshot(CaptureEvent::TextSnapshot {
            context,
            text,
            timestamp_ms: current_timestamp_ms(),
        }))
    }

    /// Inspects the currently focused app and element without returning text content.
    #[cfg(target_os = "windows")]
    pub fn inspect_focus(
        &self,
        privacy: &PrivacyConfig,
    ) -> Result<Option<FocusDiagnostics>, CaptureError> {
        let Some(fg) = window::foreground_window_info() else {
            return Ok(None);
        };

        if fg.elevated_blocked {
            return Ok(Some(FocusDiagnostics {
                pid: fg.pid,
                app_name: fg.app_name,
                bundle_id: fg.exe_name,
                window_title: fg.window_title,
                control_type: None,
                class_name: None,
                is_password: false,
                value_settable: false,
                has_string_value: false,
                blocked_by_privacy: false,
                elevated_window_blocked: true,
            }));
        }

        if !privacy.is_allowed(fg.exe_name.as_deref(), false) {
            return Ok(Some(FocusDiagnostics {
                pid: fg.pid,
                app_name: fg.app_name,
                bundle_id: fg.exe_name,
                window_title: fg.window_title,
                control_type: None,
                class_name: None,
                is_password: false,
                value_settable: false,
                has_string_value: false,
                blocked_by_privacy: true,
                elevated_window_blocked: false,
            }));
        }

        let uia_res = uia::read_focused_element();
        let blocked_by_privacy = !privacy.is_allowed(fg.exe_name.as_deref(), uia_res.is_password);

        Ok(Some(FocusDiagnostics {
            pid: fg.pid,
            app_name: fg.app_name,
            bundle_id: fg.exe_name,
            window_title: fg.window_title,
            control_type: uia_res.control_type,
            class_name: uia_res.class_name,
            is_password: uia_res.is_password,
            value_settable: uia_res.value_settable,
            has_string_value: uia_res.text.is_some(),
            blocked_by_privacy,
            elevated_window_blocked: uia_res.access_denied,
        }))
    }
}

#[cfg(target_os = "windows")]
impl PlatformCapture for WindowsCapture {
    fn name(&self) -> &'static str {
        "windows-uia"
    }

    fn permission_status(&self) -> PermissionStatus {
        PermissionStatus {
            accessibility: true,
            input_monitoring: true,
        }
    }

    fn capture_snapshot(
        &self,
        privacy: &PrivacyConfig,
    ) -> Result<Option<CaptureEvent>, CaptureError> {
        match self.poll_once(privacy, std::process::id())? {
            CaptureStep::Snapshot(ev) => Ok(Some(ev)),
            _ => Ok(None),
        }
    }
}

/// Returns `true` if `LLKHF_INJECTED` (0x10) or `LLKHF_LOWER_IL_INJECTED` (0x02) is set.
pub fn is_injected_key_flags(flags: u32) -> bool {
    const LLKHF_LOWER_IL_INJECTED: u32 = 0x0000_0002;
    const LLKHF_INJECTED: u32 = 0x0000_0010;
    (flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED)) != 0
}

/// Returns `true` if the focused window belongs to `draftback` itself.
pub fn is_self_app(pid: u32, self_pid: u32, exe_name: Option<&str>, app_name: &str) -> bool {
    if pid == self_pid && self_pid != 0 {
        return true;
    }
    if let Some(exe) = exe_name {
        let lower = exe.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "draftback.exe" | "draftback-daemon.exe" | "draftback-ui.exe" | "draftback-app.exe"
        ) {
            return true;
        }
    }
    let lower_app = app_name.to_ascii_lowercase();
    lower_app == "draftback" || lower_app == "draftback-ui" || lower_app == "draftback-daemon"
}

/// Returns `true` for code editors/IDEs whose UIA text exposes full file buffers.
pub fn is_code_editor(exe_name: Option<&str>) -> bool {
    let Some(exe) = exe_name else {
        return false;
    };
    let lower = exe.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "code.exe"
            | "code - insiders.exe"
            | "cursor.exe"
            | "windsurf.exe"
            | "zed.exe"
            | "sublime_text.exe"
            | "devenv.exe"
            | "idea64.exe"
            | "clion64.exe"
            | "pycharm64.exe"
            | "goland64.exe"
            | "rustrover64.exe"
            | "webstorm64.exe"
            | "rider64.exe"
    )
}

/// Returns `true` for terminal emulators whose UIA text contains stdout scrollback.
pub fn is_terminal_app(exe_name: Option<&str>) -> bool {
    let Some(exe) = exe_name else {
        return false;
    };
    let lower = exe.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "windowsterminal.exe"
            | "wt.exe"
            | "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "conhost.exe"
            | "mintty.exe"
            | "alacritty.exe"
            | "wezterm-gui.exe"
            | "kitty.exe"
            | "termius.exe"
            | "tabby.exe"
            | "putty.exe"
            | "xshell.exe"
            | "securecrt.exe"
    )
}

/// Returns `true` when the active element looks like an embedded terminal (`xterm.js`).
pub fn is_terminal_element(class_name: Option<&str>, window_title: Option<&str>) -> bool {
    for val in [class_name, window_title].into_iter().flatten() {
        let lower = val.to_ascii_lowercase();
        if lower.contains("xterm") {
            return true;
        }
    }
    false
}

/// Returns `true` for apps that should bypass UIA snapshots and use keystroke fallback only.
pub fn prefers_keystroke_fallback(exe_name: Option<&str>) -> bool {
    is_code_editor(exe_name) || is_terminal_app(exe_name)
}

/// Maps a Windows primary/full `LANGID` and optional running Vietnamese IME exe to an `input_source_id`
/// understood by `draftback_core::resolve_decode_mode_for_input_source`.
pub fn map_hkl_to_input_source(lang_id: u16, running_ime_exe: Option<&str>) -> Option<String> {
    let primary_lang = lang_id & 0x03FF;
    match primary_lang {
        0x2A => Some("windows.vietnamese.telex".to_string()),
        0x12 => Some("windows.korean.2set".to_string()),
        0x11 => Some("windows.japanese.romaji".to_string()),
        0x09 => {
            if let Some(ime) = running_ime_exe {
                let lower = ime.to_ascii_lowercase();
                if lower.contains("unikey") {
                    return Some("windows.unikey.telex".to_string());
                }
                if lower.contains("evkey") {
                    return Some("windows.evkey.telex".to_string());
                }
                if lower.contains("gotiengviet") {
                    return Some("windows.gotiengviet.telex".to_string());
                }
                if lower.contains("openkey") {
                    return Some("windows.openkey.telex".to_string());
                }
            }
            Some("windows.us".to_string())
        }
        _ => Some(format!("windows.lang.{lang_id:04x}")),
    }
}

#[allow(dead_code)]
fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use draftback_core::{DecodeMode, resolve_decode_mode_for_input_source};

    #[test]
    fn self_app_detection_matches_pid_and_exe_names() {
        assert!(is_self_app(1234, 1234, None, "Other"));
        assert!(is_self_app(999, 1, Some("Draftback-UI.exe"), "Draftback"));
        assert!(is_self_app(999, 1, Some("draftback-daemon.exe"), "Daemon"));
        assert!(is_self_app(999, 1, Some("draftback.exe"), "CLI"));
        assert!(!is_self_app(999, 1, Some("notepad.exe"), "Notepad"));
    }

    #[test]
    fn code_editors_and_terminals_prefer_keystroke_fallback() {
        assert!(prefers_keystroke_fallback(Some("Code.exe")));
        assert!(prefers_keystroke_fallback(Some("Cursor.exe")));
        assert!(prefers_keystroke_fallback(Some("sublime_text.exe")));
        assert!(prefers_keystroke_fallback(Some("WindowsTerminal.exe")));
        assert!(prefers_keystroke_fallback(Some("pwsh.exe")));
        assert!(!prefers_keystroke_fallback(Some("notepad.exe")));
        assert!(!prefers_keystroke_fallback(Some("msedge.exe")));
    }

    #[test]
    fn injected_key_flags_filter_synthetic_events() {
        assert!(!is_injected_key_flags(0));
        assert!(!is_injected_key_flags(0x01)); // LLKHF_EXTENDED
        assert!(is_injected_key_flags(0x10)); // LLKHF_INJECTED
        assert!(is_injected_key_flags(0x02)); // LLKHF_LOWER_IL_INJECTED
    }

    #[test]
    fn hkl_and_ime_map_to_expected_decode_modes() {
        let vi = map_hkl_to_input_source(0x042A, None);
        assert_eq!(
            resolve_decode_mode_for_input_source(vi.as_deref()),
            DecodeMode::Telex
        );

        let ko = map_hkl_to_input_source(0x0412, None);
        assert_eq!(
            resolve_decode_mode_for_input_source(ko.as_deref()),
            DecodeMode::Korean2Set
        );

        let ja = map_hkl_to_input_source(0x0411, None);
        assert_eq!(
            resolve_decode_mode_for_input_source(ja.as_deref()),
            DecodeMode::JapaneseRomaji
        );

        let unikey = map_hkl_to_input_source(0x0409, Some("UniKeyNT.exe"));
        assert_eq!(
            resolve_decode_mode_for_input_source(unikey.as_deref()),
            DecodeMode::Telex
        );

        let us = map_hkl_to_input_source(0x0409, None);
        assert_eq!(
            resolve_decode_mode_for_input_source(us.as_deref()),
            DecodeMode::Raw
        );
    }
}
