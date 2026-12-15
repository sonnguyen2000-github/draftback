//! Frontmost application discovery via AppKit `NSWorkspace` and `NSRunningApplication`.

use objc2_app_kit::{NSRunningApplication, NSWorkspace};

/// Metadata for the currently active macOS application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontmostApp {
    pub pid: i32,
    pub app_name: String,
    pub bundle_id: Option<String>,
}

/// Looks up live application metadata for a given PID.
pub fn app_for_pid(pid: i32) -> Option<FrontmostApp> {
    if pid <= 0 {
        return None;
    }
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
    Some(metadata_from_running_app(&app, pid))
}

/// Returns metadata for the frontmost application, if one is active.
pub fn frontmost_app() -> Option<FrontmostApp> {
    let workspace = NSWorkspace::sharedWorkspace();
    let app = workspace.frontmostApplication()?;
    let pid = app.processIdentifier();
    if pid <= 0 {
        return None;
    }

    Some(metadata_from_running_app(&app, pid))
}

fn metadata_from_running_app(app: &NSRunningApplication, pid: i32) -> FrontmostApp {
    let bundle_id = app.bundleIdentifier().map(|s| s.to_string());
    let app_name = app
        .localizedName()
        .map(|s| s.to_string())
        .or_else(|| bundle_id.clone())
        .unwrap_or_else(|| format!("pid:{pid}"));

    FrontmostApp {
        pid,
        app_name,
        bundle_id,
    }
}
