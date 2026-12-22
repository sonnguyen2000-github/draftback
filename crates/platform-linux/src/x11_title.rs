//! Small X11 EWMH fallback for active window title and WM_CLASS.

use draftback_core::AppContext;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
use x11rb::rust_connection::RustConnection;

pub struct X11WindowInfo {
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
}

impl X11WindowInfo {
    pub fn context(&self) -> AppContext {
        AppContext {
            app_name: self.app_name.clone(),
            bundle_id: self.bundle_id.clone(),
            window_title: self.window_title.clone(),
        }
    }
}

pub fn active_window() -> Option<X11WindowInfo> {
    if std::env::var_os("DISPLAY").is_none() {
        return None;
    }
    let (connection, screen_num) = RustConnection::connect(None).ok()?;
    let screen = connection.setup().roots.get(screen_num)?;
    let active_atom = connection
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let active = connection
        .get_property(false, screen.root, active_atom, AtomEnum::WINDOW, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let window = active.value32()?.next()?;

    let title_atom = connection
        .intern_atom(false, b"_NET_WM_NAME")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let utf8_atom = connection
        .intern_atom(false, b"UTF8_STRING")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let title = connection
        .get_property(false, window, title_atom, utf8_atom, 0, 4096)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| {
            String::from_utf8_lossy(&reply.value)
                .trim_end_matches('\0')
                .to_string()
        })
        .filter(|value| !value.is_empty());

    let class_atom = connection
        .intern_atom(false, b"WM_CLASS")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let class = connection
        .get_property(false, window, class_atom, AtomEnum::STRING, 0, 1024)
        .ok()?
        .reply()
        .ok()
        .map(|reply| {
            reply
                .value
                .split(|byte| *byte == 0)
                .filter(|part| !part.is_empty())
                .map(|part| String::from_utf8_lossy(part).to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let app_name = class
        .last()
        .cloned()
        .or_else(|| title.clone())
        .unwrap_or_else(|| "Unknown application".to_string());
    let bundle_id = class
        .first()
        .filter(|id| !id.is_empty())
        .cloned()
        .or_else(|| Some(app_name.clone()));

    Some(X11WindowInfo {
        app_name,
        bundle_id,
        window_title: title,
    })
}

#[cfg(test)]
mod tests {
    use super::X11WindowInfo;

    #[test]
    fn x11_fallback_context_preserves_metadata() {
        let info = X11WindowInfo {
            app_name: "Editor".to_string(),
            bundle_id: Some("editor".to_string()),
            window_title: Some("draft.txt".to_string()),
        };
        let ctx = info.context();
        assert_eq!(ctx.app_name, "Editor");
        assert_eq!(ctx.bundle_id.as_deref(), Some("editor"));
        assert_eq!(ctx.window_title.as_deref(), Some("draft.txt"));
    }
}
