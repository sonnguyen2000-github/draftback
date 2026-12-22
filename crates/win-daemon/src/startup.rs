//! Single-instance mutex, HKCU Run auto-start, and optional Elevated Scheduled Task.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::PCWSTR;

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "Draftback";
const TASK_NAME: &str = "DraftbackDaemon";

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Ensures only one `draftback-daemon.exe` runs per user session.
pub struct SingleInstanceGuard(HANDLE);

impl SingleInstanceGuard {
    pub fn acquire() -> Result<Self, String> {
        let name = to_wide_null(r"Local\DraftbackDaemonMutex");
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
            .map_err(|e| format!("CreateMutexW failed: {e}"))?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err("another draftback-daemon instance is already running".to_string());
        }
        Ok(Self(handle))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub fn is_open_at_login() -> bool {
    let subkey = to_wide_null(RUN_SUBKEY);
    let value_name = to_wide_null(RUN_VALUE_NAME);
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
    let mut size = 0u32;
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            None,
            None,
            Some(&mut size),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    res.is_ok() && size > 0
}

pub fn set_open_at_login(enabled: bool) -> Result<(), String> {
    let subkey = to_wide_null(RUN_SUBKEY);
    let value_name = to_wide_null(RUN_VALUE_NAME);
    let mut hkey = HKEY::default();
    unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    }
    .ok()
    .map_err(|e| format!("failed to open HKCU Run key: {e}"))?;

    let result = if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
        let quoted = format!("\"{}\"", exe.display());
        let wide_val = to_wide_null(&quoted);
        let bytes = unsafe {
            std::slice::from_raw_parts(wide_val.as_ptr().cast::<u8>(), wide_val.len() * 2)
        };
        unsafe { RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), 0, REG_SZ, Some(bytes)) }
            .ok()
            .map_err(|e| format!("failed to write HKCU Run value: {e}"))
    } else {
        let _ = unsafe { RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr())) };
        Ok(())
    };

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    result
}

pub fn is_elevated_task_installed() -> bool {
    Command::new("schtasks.exe")
        .args(["/Query", "/TN", TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Creates or removes the `DraftbackDaemon` ONLOGON Scheduled Task with `RL HIGHEST`.
/// Triggers a single UAC elevation prompt (`runas`) when the daemon is not already elevated.
pub fn set_elevated_mode(enabled: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let args = if enabled {
        format!(
            "/Create /TN {TASK_NAME} /TR \"\\\"{}\\\"\" /SC ONLOGON /RL HIGHEST /F",
            exe.display()
        )
    } else {
        format!("/Delete /TN {TASK_NAME} /F")
    };

    if draftback_windows::is_current_process_elevated() {
        let split_args: Vec<&str> = if enabled {
            vec!["/Create", "/TN", TASK_NAME, "/TR"]
        } else {
            vec!["/Delete", "/TN", TASK_NAME, "/F"]
        };
        let mut cmd = Command::new("schtasks.exe");
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.args(&split_args);
        if enabled {
            cmd.arg(format!("\"{}\"", exe.display()));
            cmd.args(["/SC", "ONLOGON", "/RL", "HIGHEST", "/F"]);
        }
        let out = cmd.output().map_err(|e| format!("schtasks failed: {e}"))?;
        if enabled && !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        return Ok(());
    }

    let verb = to_wide_null("runas");
    let file = to_wide_null("schtasks.exe");
    let params = to_wide_null(&args);
    let hinst = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            None,
            SW_HIDE,
        )
    };
    if (hinst.0 as usize) <= 32 {
        return Err(format!(
            "UAC elevation for Scheduled Task was declined or failed (code {})",
            hinst.0 as usize
        ));
    }
    Ok(())
}
