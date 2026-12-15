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

    fn capture_snapshot(&self, privacy: &PrivacyConfig) -> Result<Option<CaptureEvent>, CaptureError> {
        if !ax_is_process_trusted() {
            return Err(CaptureError::PermissionDenied);
        }

        let Some((app_el, app)) = resolve_focused_app() else {
            return Ok(None);
        };

        if !privacy.is_allowed(app.bundle_id.as_deref(), false) {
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
    use super::{is_secure_role, is_text_input_role, needs_manual_accessibility};

    #[test]
    fn detects_secure_text_field_in_role_or_subrole() {
        assert!(is_secure_role(Some("AXSecureTextField"), None));
        assert!(is_secure_role(Some("AXTextField"), Some("AXSecureTextField")));
        assert!(!is_secure_role(Some("AXTextField"), Some("AXSearchField")));
        assert!(!is_secure_role(None, None));
    }

    #[test]
    fn detects_chromium_and_electron_bundle_ids() {
        assert!(needs_manual_accessibility(Some("com.google.Chrome")));
        assert!(needs_manual_accessibility(Some("com.microsoft.VSCode")));
        assert!(needs_manual_accessibility(Some("com.example.MyApp.Electron")));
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
}
