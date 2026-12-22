//! Shared NDJSON request/response types for Windows Daemon <-> UI Helper IPC.

use draftback_core::StorageSettings;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maximum single NDJSON message size (1 MiB, matching macOS `IPCServer.swift`).
pub const MAX_IPC_MESSAGE_BYTES: usize = 1_048_576;

/// Request sent by `draftback-ui.exe` (or `--ipc-probe`) to `draftback-daemon.exe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum IpcRequest {
    Status,
    ListDrafts {
        #[serde(default)]
        query: String,
        #[serde(default = "default_auto_mode")]
        mode: String,
        #[serde(default = "default_list_limit")]
        limit: usize,
    },
    DeleteDraft {
        id: i64,
    },
    ClearAll,
    PruneNow,
    GetStats,
    GetSettings,
    UpdateSettings {
        settings: StorageSettings,
    },
    SetPaused {
        paused: bool,
    },
    GetOnboarding,
    SetOnboardingStep {
        step: u8,
    },
    CompleteOnboarding,
    GetUpdateStatus,
    CheckUpdate,
    InstallUpdate,
    SetOpenAtLogin {
        enabled: bool,
    },
    SetElevatedMode {
        enabled: bool,
    },
    TrimMemory,
    UninstallApp,
    Quit,
}

fn default_auto_mode() -> String {
    "auto".to_string()
}

fn default_list_limit() -> usize {
    120
}

/// Response returned by `draftback-daemon.exe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl IpcResponse {
    pub fn ok<T: Serialize>(payload: &T) -> Self {
        match serde_json::to_value(payload) {
            Ok(val) => Self {
                ok: true,
                data: Some(val),
                error: None,
            },
            Err(err) => Self::err(format!("failed to serialize IPC payload: {err}")),
        }
    }

    pub fn ok_empty() -> Self {
        Self {
            ok: true,
            data: None,
            error: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(message.into()),
        }
    }
}

/// Daemon status payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatusDto {
    pub accessibility: bool,
    pub input_monitoring: bool,
    pub elevated: bool,
    pub store_ready: bool,
    pub store_error: Option<String>,
    pub paused: bool,
    pub shortcut: String,
    pub revision: u64,
}

/// Draft row payload (matches macOS `DraftItemDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftItemDto {
    pub id: i64,
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
    pub source: String,
    pub text: String,
    pub raw_text: String,
    pub input_source_id: Option<String>,
    pub updated_at_ms: u64,
}

/// Storage stats + active settings payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageStatsDto {
    pub draft_count: usize,
    pub total_text_bytes: usize,
    pub db_file_bytes: u64,
    pub settings: StorageSettings,
}

/// Onboarding progress payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardingStateDto {
    pub completed: bool,
    pub step: u8,
}

/// Background GitHub update status payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateInfoDto {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_url: Option<String>,
    pub update_available: bool,
    pub is_checking: bool,
    pub last_checked_ms: Option<u64>,
    pub last_error: Option<String>,
    pub is_installing: bool,
    pub install_stage: Option<String>,
    pub install_progress: f64,
    pub install_error: Option<String>,
}

/// Serializes any `Serialize` value to a single NDJSON line (`\n`-terminated) within `MAX_IPC_MESSAGE_BYTES`.
pub fn encode_ndjson_line<T: Serialize>(value: &T) -> Result<String, String> {
    let mut line = serde_json::to_string(value).map_err(|e| e.to_string())?;
    if line.len() + 1 > MAX_IPC_MESSAGE_BYTES {
        return Err(format!(
            "IPC payload exceeds {MAX_IPC_MESSAGE_BYTES} bytes ({})",
            line.len()
        ));
    }
    line.push('\n');
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_request_ndjson_roundtrip() {
        let req = IpcRequest::ListDrafts {
            query: "xin chao".to_string(),
            mode: "telex".to_string(),
            limit: 50,
        };
        let line = encode_ndjson_line(&req).expect("encode");
        assert!(line.ends_with('\n'));
        let parsed: IpcRequest = serde_json::from_str(line.trim_end()).expect("decode");
        assert_eq!(parsed, req);
    }

    #[test]
    fn ipc_response_wraps_dto_and_error() {
        let status = DaemonStatusDto {
            accessibility: true,
            input_monitoring: true,
            elevated: false,
            store_ready: true,
            store_error: None,
            paused: false,
            shortcut: "Ctrl+Shift+D".to_string(),
            revision: 7,
        };
        let resp = IpcResponse::ok(&status);
        let line = encode_ndjson_line(&resp).expect("encode");
        let parsed: IpcResponse = serde_json::from_str(line.trim_end()).expect("decode");
        assert!(parsed.ok);
        let roundtrip: DaemonStatusDto =
            serde_json::from_value(parsed.data.expect("data")).expect("dto");
        assert_eq!(roundtrip, status);

        let err_resp = IpcResponse::err("boom");
        let err_line = encode_ndjson_line(&err_resp).expect("encode err");
        let err_parsed: IpcResponse =
            serde_json::from_str(err_line.trim_end()).expect("decode err");
        assert!(!err_parsed.ok);
        assert_eq!(err_parsed.error.as_deref(), Some("boom"));
    }
}
