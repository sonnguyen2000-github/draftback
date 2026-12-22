//! macOS capture adapter for `draftback`.

mod ax_ffi;
mod event_tap;
mod workspace;

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use draftback_core::{
    AppContext, CaptureError, CaptureEvent, PermissionStatus, PlatformCapture, PrivacyConfig,
};

pub use event_tap::{HardwareKeyEvent, KeystrokeTapHandle};
pub use workspace::{app_icon_png_bytes, set_app_dock_icon};

use crate::ax_ffi::{
    AxElement, ax_is_process_trusted, ax_is_process_trusted_with_prompt,
    cg_preflight_listen_event_access, frontmost_pid_from_window_list,
};
use crate::workspace::{FrontmostApp, app_for_pid, frontmost_app};

/// Diagnostic details about the currently focused macOS UI element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusDiagnostics {
    pub pid: i32,
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
    pub role: Option<String>,
    pub subrole: Option<String>,
    pub value_settable: bool,
    pub has_string_value: bool,
    pub blocked_by_privacy: bool,
}

/// Result of a single-pass focus + snapshot poll on macOS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureStep {
    None,
    SelfApp,
    Blocked,
    Snapshot(CaptureEvent),
    FallbackContext(AppContext),
}

/// macOS Accessibility and Input Monitoring capture backend.
#[derive(Debug, Default)]
pub struct MacOsCapture {
    manual_ax_pids: Mutex<HashSet<i32>>,
}

impl MacOsCapture {
    /// Creates a new macOS capture backend instance.
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks Accessibility permission and prompts macOS to show the trust dialog if needed.
    pub fn request_accessibility_permission(&self) -> bool {
        ax_is_process_trusted_with_prompt()
    }

    /// Starts the hardware `CGEventTap` fallback listener for non-AX controls.
    pub fn start_keystroke_tap(&self, debug: bool) -> Result<KeystrokeTapHandle, CaptureError> {
        event_tap::start_keystroke_tap(debug)
    }

    /// Performs a single-pass focus check and AX snapshot read without duplicate FFI calls.
    pub fn poll_once(
        &self,
        privacy: &PrivacyConfig,
        self_pid: i32,
    ) -> Result<CaptureStep, CaptureError> {
        if !ax_is_process_trusted() {
            return Err(CaptureError::PermissionDenied);
        }

        let Some((app_el, app)) = resolve_focused_app() else {
            return Ok(CaptureStep::None);
        };

        if is_self_app(app.pid, self_pid, app.bundle_id.as_deref(), &app.app_name) {
            return Ok(CaptureStep::SelfApp);
        }

        if !privacy.is_allowed(app.bundle_id.as_deref(), false) {
            return Ok(CaptureStep::Blocked);
        }

        let window_title = app_el
            .copy_element_attribute("AXFocusedWindow")
            .and_then(|win| win.copy_string_attribute("AXTitle"));

        let context = AppContext {
            app_name: app.app_name.clone(),
            bundle_id: app.bundle_id.clone(),
            window_title,
        };

        // Code editors and terminals expose entire buffers / stdout scrollback via AXValue;
        // route them to keystroke fallback so only actually typed commands/edits are recorded.
        if prefers_keystroke_fallback(app.bundle_id.as_deref()) {
            return Ok(CaptureStep::FallbackContext(context));
        }

        self.ensure_manual_accessibility(&app_el, &app)?;

        let focused_el = app_el
            .copy_element_attribute("AXFocusedUIElement")
            .or_else(|| AxElement::system_wide()?.copy_element_attribute("AXFocusedUIElement"));
        let Some(focused_el) = focused_el else {
            return Ok(CaptureStep::FallbackContext(context));
        };

        let role = focused_el.copy_string_attribute("AXRole");
        let subrole = focused_el.copy_string_attribute("AXSubrole");
        let is_secure = is_secure_role(role.as_deref(), subrole.as_deref());

        if !privacy.is_allowed(app.bundle_id.as_deref(), is_secure) {
            return Ok(CaptureStep::Blocked);
        }

        if !is_text_input_role(role.as_deref()) && !focused_el.is_attribute_settable("AXValue") {
            return Ok(CaptureStep::FallbackContext(context));
        }

        let desc = focused_el.copy_string_attribute("AXDescription");
        let el_title = focused_el.copy_string_attribute("AXTitle");
        if is_terminal_element(desc.as_deref(), el_title.as_deref()) {
            return Ok(CaptureStep::FallbackContext(context));
        }

        let Some(text) = focused_el.copy_string_attribute("AXValue") else {
            return Ok(CaptureStep::FallbackContext(context));
        };

        Ok(CaptureStep::Snapshot(CaptureEvent::TextSnapshot {
            context,
            text,
            timestamp_ms: current_timestamp_ms(),
        }))
    }

    /// Inspects the currently focused app and element without returning text content.
    pub fn inspect_focus(
        &self,
        privacy: &PrivacyConfig,
    ) -> Result<Option<FocusDiagnostics>, CaptureError> {
        if !ax_is_process_trusted() {
            return Err(CaptureError::PermissionDenied);
        }

        let Some((app_el, app)) = resolve_focused_app() else {
            return Ok(None);
        };

        if !privacy.is_allowed(app.bundle_id.as_deref(), false) {
            return Ok(Some(FocusDiagnostics {
                pid: app.pid,
                app_name: app.app_name,
                bundle_id: app.bundle_id,
                window_title: None,
                role: None,
                subrole: None,
                value_settable: false,
                has_string_value: false,
                blocked_by_privacy: true,
            }));
        }

        self.ensure_manual_accessibility(&app_el, &app)?;

        let window_title = app_el
            .copy_element_attribute("AXFocusedWindow")
            .and_then(|win| win.copy_string_attribute("AXTitle"));

        let focused_el = app_el
            .copy_element_attribute("AXFocusedUIElement")
            .or_else(|| AxElement::system_wide()?.copy_element_attribute("AXFocusedUIElement"));
        let Some(focused_el) = focused_el else {
            return Ok(Some(FocusDiagnostics {
                pid: app.pid,
                app_name: app.app_name,
                bundle_id: app.bundle_id,
                window_title,
                role: None,
                subrole: None,
                value_settable: false,
                has_string_value: false,
                blocked_by_privacy: false,
            }));
        };

        let role = focused_el.copy_string_attribute("AXRole");
        let subrole = focused_el.copy_string_attribute("AXSubrole");
        let is_secure = is_secure_role(role.as_deref(), subrole.as_deref());
        let blocked_by_privacy = !privacy.is_allowed(app.bundle_id.as_deref(), is_secure);
        let value_settable = focused_el.is_attribute_settable("AXValue");
        let has_string_value = if blocked_by_privacy {
            false
        } else {
            focused_el.copy_string_attribute("AXValue").is_some()
        };

        Ok(Some(FocusDiagnostics {
            pid: app.pid,
            app_name: app.app_name,
            bundle_id: app.bundle_id,
            window_title,
            role,
            subrole,
            value_settable,
            has_string_value,
            blocked_by_privacy,
        }))
    }

    fn ensure_manual_accessibility(
        &self,
        app_el: &AxElement,
        app: &FrontmostApp,
    ) -> Result<(), CaptureError> {
        if needs_manual_accessibility(app.bundle_id.as_deref()) {
            let mut pids = self
                .manual_ax_pids
                .lock()
                .map_err(|_| CaptureError::Platform("manual_ax_pids lock poisoned".to_string()))?;
            if pids.insert(app.pid) {
                // Chromium/Electron apps lazily build their AX tree unless AXManualAccessibility is enabled.
                let _ = app_el.set_bool_attribute("AXManualAccessibility", true);
            }
        }
        Ok(())
    }
}

impl PlatformCapture for MacOsCapture {
    fn name(&self) -> &'static str {
        "macos-accessibility"
    }

    fn permission_status(&self) -> PermissionStatus {
        PermissionStatus {
            accessibility: ax_is_process_trusted(),
            input_monitoring: cg_preflight_listen_event_access(),
        }
    }

    fn capture_snapshot(
        &self,
        privacy: &PrivacyConfig,
    ) -> Result<Option<CaptureEvent>, CaptureError> {
        if !ax_is_process_trusted() {
            return Err(CaptureError::PermissionDenied);
        }

        let Some((app_el, app)) = resolve_focused_app() else {
            return Ok(None);
        };

        if !privacy.is_allowed(app.bundle_id.as_deref(), false) {
            return Ok(None);
        }

        // Code editors and terminals expose entire open files / stdout scrollback via AXValue;
        // route them to keystroke fallback so only actually typed edits/commands are kept.
        if prefers_keystroke_fallback(app.bundle_id.as_deref()) {
            return Ok(None);
        }

        self.ensure_manual_accessibility(&app_el, &app)?;

        let focused_el = app_el
            .copy_element_attribute("AXFocusedUIElement")
            .or_else(|| AxElement::system_wide()?.copy_element_attribute("AXFocusedUIElement"));
        let Some(focused_el) = focused_el else {
            return Ok(None);
        };

        let role = focused_el.copy_string_attribute("AXRole");
        let subrole = focused_el.copy_string_attribute("AXSubrole");
        let is_secure = is_secure_role(role.as_deref(), subrole.as_deref());

        if !privacy.is_allowed(app.bundle_id.as_deref(), is_secure) {
            return Ok(None);
        }

        if !is_text_input_role(role.as_deref()) && !focused_el.is_attribute_settable("AXValue") {
            return Ok(None);
        }

        let desc = focused_el.copy_string_attribute("AXDescription");
        let el_title = focused_el.copy_string_attribute("AXTitle");
        if is_terminal_element(desc.as_deref(), el_title.as_deref()) {
            return Ok(None);
        }

        let Some(text) = focused_el.copy_string_attribute("AXValue") else {
            return Ok(None);
        };

        let window_title = app_el
            .copy_element_attribute("AXFocusedWindow")
            .and_then(|win| win.copy_string_attribute("AXTitle"));

        Ok(Some(CaptureEvent::TextSnapshot {
            context: AppContext {
                app_name: app.app_name,
                bundle_id: app.bundle_id,
                window_title,
            },
            text,
            timestamp_ms: current_timestamp_ms(),
        }))
    }
}

fn resolve_focused_app() -> Option<(AxElement, FrontmostApp)> {
    if let Some(sys) = AxElement::system_wide()
        && let Some(app_el) = sys.copy_element_attribute("AXFocusedApplication")
        && let Some(pid) = app_el.pid()
    {
        let meta = app_meta_for_pid(pid, &app_el);
        return Some((app_el, meta));
    }

    if let Some(pid) = frontmost_pid_from_window_list()
        && let Some(app_el) = AxElement::from_pid(pid)
    {
        let meta = app_meta_for_pid(pid, &app_el);
        return Some((app_el, meta));
    }

    let app = frontmost_app()?;
    let app_el = AxElement::from_pid(app.pid)?;
    Some((app_el, app))
}

fn app_meta_for_pid(pid: i32, app_el: &AxElement) -> FrontmostApp {
    app_for_pid(pid).unwrap_or_else(|| FrontmostApp {
        pid,
        app_name: app_el
            .copy_string_attribute("AXTitle")
            .unwrap_or_else(|| format!("pid:{pid}")),
        bundle_id: None,
    })
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Returns `true` for code editors/IDEs that should use keystroke fallback instead of full-file `AXValue` dumps.
pub fn is_code_editor(bundle_id: Option<&str>) -> bool {
    let Some(id) = bundle_id else {
        return false;
    };

    const CODE_EDITOR_BUNDLES: &[&str] = &[
        "com.microsoft.VSCode",
        "com.microsoft.VSCodeInsiders",
        "com.todesktop.230313mzl4w4u92",
        "com.sublimetext.4",
        "com.sublimetext.3",
        "dev.zed.Zed",
        "com.apple.dt.Xcode",
        "com.vscodium",
    ];

    CODE_EDITOR_BUNDLES.contains(&id) || id.starts_with("com.jetbrains.")
}

/// Returns `true` for the Draftback daemon or its UI helper process (`DraftbackUI`).
pub fn is_self_app(pid: i32, self_pid: i32, bundle_id: Option<&str>, app_name: &str) -> bool {
    if pid == self_pid {
        return true;
    }
    if matches!(
        bundle_id,
        Some("com.draftback.app") | Some("com.draftback.ui")
    ) {
        return true;
    }
    app_name.eq_ignore_ascii_case("Draftback") || app_name.eq_ignore_ascii_case("DraftbackUI")
}

/// Returns `true` for terminal emulators whose `AXTextArea` `AXValue` includes stdout/scrollback.
pub fn is_terminal_app(bundle_id: Option<&str>) -> bool {
    let Some(id) = bundle_id else {
        return false;
    };

    const TERMINAL_BUNDLES: &[&str] = &[
        "com.apple.Terminal",
        "com.googlecode.iterm2",
        "dev.warp.Warp-Stable",
        "dev.warp.Warp",
        "com.mitchellh.ghostty",
        "net.kovidgoyal.kitty",
        "org.alacritty",
        "io.alacritty",
        "com.github.wez.wezterm",
        "co.zeit.hyper",
        "com.raphaelamorim.rio",
        "com.termius-dmg.mac",
        "com.termius.mac",
        "org.tabby",
        "com.vandyke.SecureCRT",
    ];

    TERMINAL_BUNDLES.contains(&id)
}

/// Returns `true` if a focused UI element's description or title identifies an embedded terminal (e.g., xterm.js).
pub fn is_terminal_element(description: Option<&str>, title: Option<&str>) -> bool {
    [description, title].into_iter().flatten().any(|s| {
        let lower = s.to_ascii_lowercase();
        lower.contains("terminal") || lower.contains("xterm")
    })
}

/// Returns `true` for apps that should bypass `AXValue` and use keystroke fallback only.
pub fn prefers_keystroke_fallback(bundle_id: Option<&str>) -> bool {
    is_code_editor(bundle_id) || is_terminal_app(bundle_id)
}

/// Returns `true` for Chromium/Electron apps that require `AXManualAccessibility`.
pub fn needs_manual_accessibility(bundle_id: Option<&str>) -> bool {
    let Some(id) = bundle_id else {
        return false;
    };

    const CHROMIUM_OR_ELECTRON_BUNDLES: &[&str] = &[
        "com.google.Chrome",
        "com.google.Chrome.canary",
        "com.brave.Browser",
        "com.microsoft.edgemac",
        "company.thebrowser.Browser",
        "com.vivaldi.Vivaldi",
        "com.operasoftware.Opera",
        "org.chromium.Chromium",
        "com.microsoft.VSCode",
        "com.todesktop.230313mzl4w4u92",
        "com.tinyspeck.slackmacgap",
        "com.hnc.Discord",
        "notion.id",
        "md.obsidian",
        "com.figma.Desktop",
        "com.github.Electron",
    ];

    CHROMIUM_OR_ELECTRON_BUNDLES.contains(&id) || id.to_ascii_lowercase().contains(".electron")
}

/// Returns `true` if the focused element's role or subrole indicates a password/secure field.
pub fn is_secure_role(role: Option<&str>, subrole: Option<&str>) -> bool {
    role == Some("AXSecureTextField") || subrole == Some("AXSecureTextField")
}

/// Returns `true` if the Accessibility role represents a text input control.
pub fn is_text_input_role(role: Option<&str>) -> bool {
    matches!(
        role,
        Some("AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField")
    )
}

#[cfg(test)]
mod tests {
    use super::{
        app_icon_png_bytes, is_code_editor, is_secure_role, is_self_app, is_terminal_app,
        is_terminal_element, is_text_input_role, needs_manual_accessibility,
        prefers_keystroke_fallback,
    };

    #[test]
    fn detects_terminal_bundle_ids() {
        assert!(is_terminal_app(Some("com.apple.Terminal")));
        assert!(is_terminal_app(Some("com.googlecode.iterm2")));
        assert!(is_terminal_app(Some("dev.warp.Warp-Stable")));
        assert!(is_terminal_app(Some("com.termius-dmg.mac")));
        assert!(prefers_keystroke_fallback(Some("com.apple.Terminal")));
        assert!(prefers_keystroke_fallback(Some("com.microsoft.VSCode")));
        assert!(!is_terminal_app(Some("com.apple.Notes")));
        assert!(!prefers_keystroke_fallback(None));
    }

    #[test]
    fn detects_embedded_terminal_elements() {
        assert!(is_terminal_element(Some("Terminal input"), None));
        assert!(is_terminal_element(None, Some("xterm-256color")));
        assert!(!is_terminal_element(Some("Search messages"), Some("Notes")));
        assert!(!is_terminal_element(None, None));
    }

    #[test]
    fn fetches_notes_app_icon_png() {
        let png = app_icon_png_bytes("com.apple.Notes").expect("Notes app icon should exist");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(
            png.len() < 32 * 1024,
            "expected compact 32x32 PNG (<32 KiB), got {} bytes",
            png.len()
        );
    }

    #[test]
    fn detects_code_editor_bundle_ids() {
        assert!(is_code_editor(Some("com.microsoft.VSCode")));
        assert!(is_code_editor(Some("com.sublimetext.4")));
        assert!(is_code_editor(Some("com.jetbrains.intellij")));
        assert!(!is_code_editor(Some("com.apple.Notes")));
        assert!(!is_code_editor(None));
    }

    #[test]
    fn detects_secure_text_field_in_role_or_subrole() {
        assert!(is_secure_role(Some("AXSecureTextField"), None));
        assert!(is_secure_role(
            Some("AXTextField"),
            Some("AXSecureTextField")
        ));
        assert!(!is_secure_role(Some("AXTextField"), Some("AXSearchField")));
        assert!(!is_secure_role(None, None));
    }

    #[test]
    fn detects_chromium_and_electron_bundle_ids() {
        assert!(needs_manual_accessibility(Some("com.google.Chrome")));
        assert!(needs_manual_accessibility(Some("com.microsoft.VSCode")));
        assert!(needs_manual_accessibility(Some(
            "com.example.MyApp.Electron"
        )));
        assert!(!needs_manual_accessibility(Some("com.apple.Notes")));
        assert!(!needs_manual_accessibility(None));
    }

    #[test]
    fn detects_text_input_roles() {
        assert!(is_text_input_role(Some("AXTextField")));
        assert!(is_text_input_role(Some("AXTextArea")));
        assert!(is_text_input_role(Some("AXComboBox")));
        assert!(is_text_input_role(Some("AXSearchField")));
        assert!(!is_text_input_role(Some("AXButton")));
        assert!(!is_text_input_role(None));
    }

    #[test]
    fn excludes_draftback_and_ui_helper() {
        assert!(is_self_app(100, 100, None, "anything"));
        assert!(is_self_app(
            200,
            100,
            Some("com.draftback.app"),
            "Draftback"
        ));
        assert!(is_self_app(
            200,
            100,
            Some("com.draftback.ui"),
            "DraftbackUI"
        ));
        assert!(is_self_app(200, 100, None, "DraftbackUI"));
        assert!(is_self_app(200, 100, None, "Draftback"));
        assert!(!is_self_app(200, 100, Some("com.apple.Notes"), "Notes"));
    }
}
