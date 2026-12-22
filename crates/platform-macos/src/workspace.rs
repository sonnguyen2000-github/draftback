//! Frontmost application discovery and icon lookup via AppKit `NSWorkspace` and `NSRunningApplication`.

use std::ptr;

use objc2::AnyThread;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSRunningApplication,
    NSWorkspace,
};
use objc2_foundation::{MainThreadMarker, NSData, NSDictionary, NSPoint, NSRect, NSSize, NSString};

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
    autoreleasepool(|_| {
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
        Some(metadata_from_running_app(&app, pid))
    })
}

/// Returns metadata for the frontmost application, if one is active.
pub fn frontmost_app() -> Option<FrontmostApp> {
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let app = workspace.frontmostApplication()?;
        let pid = app.processIdentifier();
        if pid <= 0 {
            return None;
        }
        Some(metadata_from_running_app(&app, pid))
    })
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

/// Resolves the macOS application icon for `bundle_id` as a compact 32x32 PNG.
pub fn app_icon_png_bytes(bundle_id: &str) -> Option<Vec<u8>> {
    autoreleasepool(|_| {
        let ws = NSWorkspace::sharedWorkspace();
        let ns_bundle_id = NSString::from_str(bundle_id);
        let url = ws.URLForApplicationWithBundleIdentifier(&ns_bundle_id)?;
        let path = url.path()?;
        let image = ws.iconForFile(&path);
        let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(32.0, 32.0));
        let cg_image = unsafe {
            image.CGImageForProposedRect_context_hints(
                ptr::NonNull::from(&mut rect).as_ptr(),
                None,
                None,
            )
        }?;
        let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg_image);
        let empty_props = NSDictionary::new();
        let png = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &empty_props)
        }?;
        Some(png.to_vec())
    })
}

/// Sets the macOS Dock / Cmd+Tab application icon from embedded PNG bytes.
pub fn set_app_dock_icon(png_bytes: &[u8]) {
    if png_bytes.is_empty() {
        return;
    }
    autoreleasepool(|_| {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let data = NSData::with_bytes(png_bytes);
        if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
            unsafe {
                NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image));
            }
        }
    });
}
