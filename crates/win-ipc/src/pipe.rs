//! Windows Named Pipe server and client (`\\.\pipe\draftback-<USER_SID>`).
//!
//! Uses a custom `SECURITY_DESCRIPTOR` (`D:(A;;GA;;;<USER_SID>)`) so both a non-elevated UI
//! helper and an elevated daemon running under the same user can communicate while other
//! local accounts are denied access.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    FlushFileBuffers, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{PCWSTR, PWSTR};

use crate::protocol::{IpcRequest, IpcResponse, MAX_IPC_MESSAGE_BYTES, encode_ndjson_line};

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && self.0 != HANDLE::default() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct OwnedLocalAlloc(*mut c_void);

impl Drop for OwnedLocalAlloc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(self.0));
            }
        }
    }
}

/// Returns the per-user Named Pipe path `\\.\pipe\draftback-<USER_SID>`.
pub fn default_pipe_name() -> String {
    match current_user_sid_string() {
        Some(sid) => format!(r"\\.\pipe\draftback-{sid}"),
        None => r"\\.\pipe\draftback-default".to_string(),
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn current_user_sid_string() -> Option<String> {
    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return None;
    }
    let _token = OwnedHandle(token);

    let mut needed = 0u32;
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return None;
    }

    let mut buf = vec![0u8; needed as usize];
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .is_err()
    {
        return None;
    }

    let token_user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    let mut sid_pwstr = PWSTR::null();
    if unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr) }.is_err()
        || sid_pwstr.is_null()
    {
        return None;
    }
    let _sid_guard = OwnedLocalAlloc(sid_pwstr.0.cast());
    unsafe { sid_pwstr.to_string().ok() }
}

/// Named Pipe IPC server running on a background listener thread.
pub struct IpcServer {
    pipe_name: String,
    stop_flag: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl IpcServer {
    /// Starts the Named Pipe server for the current user.
    pub fn start<F>(handler: F) -> Result<Self, String>
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        let pipe_name = default_pipe_name();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let pipe_clone = pipe_name.clone();
        let handler = Arc::new(handler);
        let sid_str = current_user_sid_string();

        let thread = thread::Builder::new()
            .name("draftback-win-ipc-server".to_string())
            .spawn(move || {
                accept_loop(&pipe_clone, sid_str.as_deref(), &stop_clone, &handler);
            })
            .map_err(|e| format!("failed to spawn IPC server thread: {e}"))?;

        Ok(Self {
            pipe_name,
            stop_flag,
            thread: Some(thread),
        })
    }

    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// Signals the server to stop and wakes any blocked `ConnectNamedPipe`.
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        // Poke the pipe to unblock ConnectNamedPipe if waiting.
        let wide = to_wide_null(&self.pipe_name);
        unsafe {
            if let Ok(h) = CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            ) && !h.is_invalid()
            {
                let _ = CloseHandle(h);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn accept_loop<F>(pipe_name: &str, user_sid: Option<&str>, stop_flag: &AtomicBool, handler: &Arc<F>)
where
    F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
{
    let wide_name = to_wide_null(pipe_name);

    // Build SDDL `D:(A;;GA;;;<USER_SID>)` if SID is available so only this user can connect.
    let sddl = user_sid.map(|sid| format!("D:(A;;GA;;;{sid})"));
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let _sd_guard = if let Some(ref sddl_str) = sddl {
        let wide_sddl = to_wide_null(sddl_str);
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide_sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        };
        if ok.is_ok() && !sd.0.is_null() {
            Some(OwnedLocalAlloc(sd.0))
        } else {
            sd = PSECURITY_DESCRIPTOR::default();
            None
        }
    } else {
        None
    };

    let mut sa = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(std::mem::size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let sa_ptr = if sd.0.is_null() {
        None
    } else {
        Some(&raw const sa)
    };

    while !stop_flag.load(Ordering::Acquire) {
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide_name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                65_536,
                65_536,
                0,
                sa_ptr,
            )
        };

        if pipe == INVALID_HANDLE_VALUE || pipe.is_invalid() {
            thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }

        let connected = match unsafe { ConnectNamedPipe(pipe, None) } {
            Ok(()) => true,
            Err(err) => err.code() == ERROR_PIPE_CONNECTED.to_hresult(),
        };

        if stop_flag.load(Ordering::Acquire) {
            unsafe {
                let _ = DisconnectNamedPipe(pipe);
                let _ = CloseHandle(pipe);
            }
            break;
        }

        if !connected {
            unsafe {
                let _ = CloseHandle(pipe);
            }
            continue;
        }

        let raw_pipe = pipe.0 as usize;
        let handler = Arc::clone(handler);
        thread::spawn(move || {
            handle_pipe_client(HANDLE(raw_pipe as *mut _), &*handler);
        });
    }
}

fn handle_pipe_client<F>(pipe: HANDLE, handler: &F)
where
    F: Fn(IpcRequest) -> IpcResponse,
{
    let mut raw_req = Vec::with_capacity(512);
    let mut chunk = [0u8; 4096];
    let mut too_large = false;

    loop {
        let mut read_bytes = 0u32;
        let ok = unsafe { ReadFile(pipe, Some(&mut chunk), Some(&mut read_bytes), None) };
        if ok.is_err() || read_bytes == 0 {
            break;
        }
        let slice = &chunk[..read_bytes as usize];
        if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
            raw_req.extend_from_slice(&slice[..pos]);
            break;
        }
        raw_req.extend_from_slice(slice);
        if raw_req.len() > MAX_IPC_MESSAGE_BYTES {
            too_large = true;
            break;
        }
    }

    let response = if too_large {
        IpcResponse::err("request exceeds 1 MiB limit")
    } else if raw_req.is_empty() {
        IpcResponse::err("empty IPC request")
    } else {
        match serde_json::from_slice::<IpcRequest>(&raw_req) {
            Ok(req) => handler(req),
            Err(err) => IpcResponse::err(format!("invalid IPC request: {err}")),
        }
    };

    if let Ok(line) = encode_ndjson_line(&response) {
        let mut written = 0u32;
        let _ = unsafe { WriteFile(pipe, Some(line.as_bytes()), Some(&mut written), None) };
        let _ = unsafe { FlushFileBuffers(pipe) };
    }

    unsafe {
        let _ = DisconnectNamedPipe(pipe);
        let _ = CloseHandle(pipe);
    }
}

/// Client for sending a single synchronous NDJSON request to `draftback-daemon`.
pub struct IpcClient;

impl IpcClient {
    /// Sends `req` to the default per-user Named Pipe and returns the daemon's `IpcResponse`.
    pub fn request(req: &IpcRequest) -> Result<IpcResponse, String> {
        let pipe_name = default_pipe_name();
        let wide = to_wide_null(&pipe_name);
        let line = encode_ndjson_line(req)?;

        let handle = Self::open_pipe_with_retry(&wide)?;
        let _guard = OwnedHandle(handle);

        let mut written = 0u32;
        unsafe { WriteFile(handle, Some(line.as_bytes()), Some(&mut written), None) }
            .map_err(|e| format!("failed to write to IPC pipe: {e}"))?;
        let _ = unsafe { FlushFileBuffers(handle) };

        let mut resp_bytes = Vec::with_capacity(1024);
        let mut chunk = [0u8; 4096];
        loop {
            let mut read_bytes = 0u32;
            let ok = unsafe { ReadFile(handle, Some(&mut chunk), Some(&mut read_bytes), None) };
            if ok.is_err() || read_bytes == 0 {
                break;
            }
            let slice = &chunk[..read_bytes as usize];
            if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
                resp_bytes.extend_from_slice(&slice[..pos]);
                break;
            }
            resp_bytes.extend_from_slice(slice);
            if resp_bytes.len() > MAX_IPC_MESSAGE_BYTES {
                return Err("IPC response exceeded 1 MiB limit".to_string());
            }
        }

        if resp_bytes.is_empty() {
            return Err("empty IPC response from daemon".to_string());
        }

        serde_json::from_slice::<IpcResponse>(&resp_bytes)
            .map_err(|e| format!("invalid IPC response JSON: {e}"))
    }

    fn open_pipe_with_retry(wide_name: &[u16]) -> Result<HANDLE, String> {
        for attempt in 0..3 {
            let res = unsafe {
                CreateFileW(
                    PCWSTR(wide_name.as_ptr()),
                    FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            };
            if let Ok(h) = res
                && !h.is_invalid()
            {
                return Ok(h);
            }
            if attempt < 2 {
                let _ = unsafe { WaitNamedPipeW(PCWSTR(wide_name.as_ptr()), 200) };
            }
        }
        Err("could not connect to draftback-daemon Named Pipe (is daemon running?)".to_string())
    }
}
