//! Live Windows keyboard layout (`HKL`) and Vietnamese IME process detection.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;

use crate::map_hkl_to_input_source;

const IME_CACHE_TTL: Duration = Duration::from_secs(2);

struct CachedIme {
    checked_at: Instant,
    exe_name: Option<String>,
}

static IME_CACHE: OnceLock<Mutex<Option<CachedIme>>> = OnceLock::new();

pub(crate) fn current_input_source_id(foreground_thread_id: u32) -> Option<String> {
    let hkl = unsafe { GetKeyboardLayout(foreground_thread_id) };
    let lang_id = (hkl.0 as usize & 0xFFFF) as u16;
    let running_ime = detect_running_vietnamese_ime();
    map_hkl_to_input_source(lang_id, running_ime.as_deref())
}

fn detect_running_vietnamese_ime() -> Option<String> {
    let lock = IME_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock()
        && let Some(cached) = guard.as_ref()
        && cached.checked_at.elapsed() < IME_CACHE_TTL
    {
        return cached.exe_name.clone();
    }

    let found = scan_vietnamese_ime_process();
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(CachedIme {
            checked_at: Instant::now(),
            exe_name: found.clone(),
        });
    }
    found
}

fn scan_vietnamese_ime_process() -> Option<String> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..Default::default()
    };

    let mut matched: Option<String> = None;
    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
            let lower = exe.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "unikeynt.exe" | "evkey64.exe" | "evkey32.exe" | "gotiengviet.exe" | "openkey.exe"
            ) {
                matched = Some(exe);
                break;
            }
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }

    unsafe {
        let _ = CloseHandle(snap);
    }
    matched
}
