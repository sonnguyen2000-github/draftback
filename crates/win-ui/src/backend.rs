//! Named Pipe IPC client wrapper and Windows theme/shell helpers.

use draftback_core::{PruneStats, StorageSettings};
use draftback_win_ipc::{
    DaemonStatusDto, DraftItemDto, IpcRequest, IpcResponse, OnboardingStateDto, StorageStatsDto,
    UpdateInfoDto,
};
use serde::de::DeserializeOwned;

fn send_ipc(req: IpcRequest) -> Result<IpcResponse, String> {
    #[cfg(target_os = "windows")]
    {
        draftback_win_ipc::IpcClient::request(&req)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = req;
        Err("Windows Named Pipe IPC is only available on Windows".to_string())
    }
}

fn request_typed<T: DeserializeOwned>(req: IpcRequest) -> Result<T, String> {
    let resp = send_ipc(req)?;
    if !resp.ok {
        return Err(resp.error.unwrap_or_else(|| "IPC error".to_string()));
    }
    let data = resp
        .data
        .ok_or_else(|| "missing data in IPC response".to_string())?;
    serde_json::from_value(data).map_err(|e| format!("IPC decode error: {e}"))
}

fn request_empty(req: IpcRequest) -> Result<(), String> {
    let resp = send_ipc(req)?;
    if !resp.ok {
        return Err(resp.error.unwrap_or_else(|| "IPC error".to_string()));
    }
    Ok(())
}

pub fn fetch_status() -> Result<DaemonStatusDto, String> {
    request_typed(IpcRequest::Status)
}

pub fn fetch_onboarding() -> Result<OnboardingStateDto, String> {
    request_typed(IpcRequest::GetOnboarding)
}

pub fn fetch_stats() -> Result<StorageStatsDto, String> {
    request_typed(IpcRequest::GetStats)
}

pub fn fetch_update() -> Result<UpdateInfoDto, String> {
    request_typed(IpcRequest::GetUpdateStatus)
}

pub fn list_drafts(query: String, mode: String, limit: usize) -> Result<Vec<DraftItemDto>, String> {
    request_typed(IpcRequest::ListDrafts { query, mode, limit })
}

pub fn delete_draft(id: i64) -> Result<(), String> {
    request_empty(IpcRequest::DeleteDraft { id })
}

pub fn clear_all() -> Result<(), String> {
    request_empty(IpcRequest::ClearAll)
}

pub fn prune_now() -> Result<PruneStats, String> {
    request_typed(IpcRequest::PruneNow)
}

pub fn update_settings(settings: StorageSettings) -> Result<StorageSettings, String> {
    request_typed(IpcRequest::UpdateSettings { settings })
}

pub fn set_paused(paused: bool) -> Result<(), String> {
    request_empty(IpcRequest::SetPaused { paused })
}

pub fn set_onboarding_step(step: u8) -> Result<(), String> {
    request_empty(IpcRequest::SetOnboardingStep { step })
}

pub fn complete_onboarding() -> Result<(), String> {
    request_empty(IpcRequest::CompleteOnboarding)
}

pub fn set_open_at_login(enabled: bool) -> Result<(), String> {
    request_empty(IpcRequest::SetOpenAtLogin { enabled })
}

pub fn set_elevated_mode(enabled: bool) -> Result<(), String> {
    request_empty(IpcRequest::SetElevatedMode { enabled })
}

pub fn check_update() -> Result<UpdateInfoDto, String> {
    request_typed(IpcRequest::CheckUpdate)
}

pub fn install_update() -> Result<UpdateInfoDto, String> {
    request_typed(IpcRequest::InstallUpdate)
}

pub fn trim_memory() {
    let _ = request_empty(IpcRequest::TrimMemory);
}

pub fn uninstall_app() {
    let _ = request_empty(IpcRequest::UninstallApp);
}

pub fn quit_daemon() {
    let _ = request_empty(IpcRequest::Quit);
}

/// Returns `true` if Windows 10/11 Apps theme is set to Dark.
pub fn system_prefers_dark() -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_DWORD, RegCloseKey, RegGetValueW,
            RegOpenKeyExW,
        };
        use windows::core::PCWSTR;

        let subkey: Vec<u16> =
            std::ffi::OsStr::new(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
        let val_name: Vec<u16> = std::ffi::OsStr::new("AppsUseLightTheme")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut hkey = HKEY::default();
        if unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_READ,
                &mut hkey,
            )
        }
        .is_err()
        {
            return false;
        }
        let mut data: u32 = 1;
        let mut size: u32 = 4;
        let res = unsafe {
            RegGetValueW(
                hkey,
                None,
                PCWSTR(val_name.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut data).cast()),
                Some(&mut size),
            )
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        res.is_ok() && data == 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Opens a URL in the default Windows browser.
pub fn open_external_url(url: &str) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::PCWSTR;

        let verb: Vec<u16> = std::ffi::OsStr::new("open")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let target: Vec<u16> = std::ffi::OsStr::new(url)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(target.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = url;
    }
}
