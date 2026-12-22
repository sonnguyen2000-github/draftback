//! Hidden Win32 message window hosting System Tray (`Shell_NotifyIconW`) and `Ctrl+Shift+D`.

use std::os::windows::ffi::OsStrExt;
use std::process::Command;
use std::sync::{Arc, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, IDI_APPLICATION, LoadIconW, MF_SEPARATOR,
    MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TrackPopupMenu, WM_APP, WM_COMMAND, WM_DESTROY, WM_HOTKEY,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WNDCLASSW,
};
use windows::core::PCWSTR;

use crate::engine::DaemonEngine;

const HOTKEY_ID_OPEN: i32 = 1;
const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_SYNC_TRAY: u32 = WM_APP + 2;

const CMD_OPEN_DRAFTS: usize = 1001;
const CMD_TOGGLE_PAUSE: usize = 1002;
const CMD_OPEN_SETTINGS: usize = 1003;
const CMD_OPEN_ABOUT: usize = 1004;
const CMD_INSTALL_UPDATE: usize = 1005;
const CMD_QUIT: usize = 1006;

static TRAY_ENGINE: OnceLock<Arc<DaemonEngine>> = OnceLock::new();
static TRAY_HWND: OnceLock<isize> = OnceLock::new();

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn post_quit_to_tray() {
    if let Some(&raw) = TRAY_HWND.get()
        && raw != 0
    {
        unsafe {
            let _ = PostMessageW(HWND(raw as *mut _), WM_DESTROY, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn post_sync_tray() {
    if let Some(&raw) = TRAY_HWND.get()
        && raw != 0
    {
        unsafe {
            let _ = PostMessageW(HWND(raw as *mut _), WM_SYNC_TRAY, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn run_tray_message_loop(engine: Arc<DaemonEngine>) -> Result<(), String> {
    let _ = TRAY_ENGINE.set(Arc::clone(&engine));

    let class_name = to_wide_null("DraftbackDaemonTrayWindow");
    let hinstance =
        unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW failed: {e}"))?;

    let wc = WNDCLASSW {
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    unsafe {
        RegisterClassW(&wc);
    }

    let title = to_wide_null("DraftbackDaemon");
    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

    let _ = TRAY_HWND.set(hwnd.0 as isize);

    add_tray_icon(hwnd, engine.is_paused());
    let _ = unsafe {
        RegisterHotKey(
            hwnd,
            HOTKEY_ID_OPEN,
            MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
            u32::from(b'D'),
        )
    };

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            DispatchMessageW(&msg);
        }
    }

    let _ = unsafe { UnregisterHotKey(hwnd, HOTKEY_ID_OPEN) };
    remove_tray_icon(hwnd);
    Ok(())
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID_OPEN => {
            launch_ui_helper("drafts");
            LRESULT(0)
        }
        WM_SYNC_TRAY | WM_SETTINGCHANGE => {
            if let Some(engine) = TRAY_ENGINE.get() {
                update_tray_icon(hwnd, engine.is_paused());
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let event = (lparam.0 as u32) & 0xFFFF;
            if event == WM_RBUTTONUP || event == 0x0202
            /* WM_LBUTTONUP */
            {
                show_tray_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                CMD_OPEN_DRAFTS => launch_ui_helper("drafts"),
                CMD_OPEN_SETTINGS => launch_ui_helper("settings"),
                CMD_OPEN_ABOUT => launch_ui_helper("about"),
                CMD_TOGGLE_PAUSE => {
                    if let Some(engine) = TRAY_ENGINE.get() {
                        let paused = engine.toggle_paused();
                        update_tray_icon(hwnd, paused);
                    }
                }
                CMD_INSTALL_UPDATE => {
                    if let Some(engine) = TRAY_ENGINE.get() {
                        engine.updater.trigger_install_async();
                    }
                }
                CMD_QUIT => {
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn load_tray_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
    let embedded = unsafe {
        GetModuleHandleW(None)
            .ok()
            .and_then(|hmod| LoadIconW(hmod, PCWSTR(1 as *const u16)).ok())
    };
    embedded
        .or_else(|| unsafe { LoadIconW(None, IDI_APPLICATION).ok() })
        .unwrap_or_default()
}

fn build_nid(hwnd: HWND, paused: bool) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: u32::try_from(std::mem::size_of::<NOTIFYICONDATAW>()).unwrap_or(0),
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: load_tray_icon(),
        ..Default::default()
    };

    let tip = if paused {
        "Draftback (Paused)"
    } else {
        "Draftback — Capturing"
    };
    for (dst, src) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
        *dst = src;
    }
    nid
}

fn add_tray_icon(hwnd: HWND, paused: bool) {
    let nid = build_nid(hwnd, paused);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn update_tray_icon(hwnd: HWND, paused: bool) {
    let nid = build_nid(hwnd, paused);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn remove_tray_icon(hwnd: HWND) {
    let nid = build_nid(hwnd, false);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn show_tray_menu(hwnd: HWND) {
    let Ok(hmenu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };

    let paused = TRAY_ENGINE.get().is_some_and(|e| e.is_paused());
    let update = TRAY_ENGINE.get().map(|e| e.updater.snapshot());

    let open_txt = to_wide_null("Open Draftback\tCtrl+Shift+D");
    let pause_txt = to_wide_null(if paused {
        "Resume Capture"
    } else {
        "Pause Capture"
    });
    let settings_txt = to_wide_null("Settings...");
    let about_txt = to_wide_null("About Draftback");
    let quit_txt = to_wide_null("Quit");

    unsafe {
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_DRAFTS, PCWSTR(open_txt.as_ptr()));
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            CMD_TOGGLE_PAUSE,
            PCWSTR(pause_txt.as_ptr()),
        );
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, None);
        if let Some(ref upd) = update
            && upd.update_available
            && let Some(ref ver) = upd.latest_version
        {
            let upd_txt = to_wide_null(&format!("Install Update (v{ver})"));
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_INSTALL_UPDATE,
                PCWSTR(upd_txt.as_ptr()),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, None);
        }
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            CMD_OPEN_SETTINGS,
            PCWSTR(settings_txt.as_ptr()),
        );
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_ABOUT, PCWSTR(about_txt.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_QUIT, PCWSTR(quit_txt.as_ptr()));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            hmenu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = DestroyMenu(hmenu);
    }
}

pub fn launch_ui_helper(tab: &str) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let ui_exe = exe.with_file_name("draftback-ui.exe");
    if ui_exe.exists() {
        let _ = Command::new(ui_exe).args(["--tab", tab]).spawn();
    }
}
