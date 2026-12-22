//! NDJSON IPC protocol and Windows Named Pipe transport between `draftback-daemon` and `draftback-ui`.

pub use draftback_desktop_ipc::protocol;

#[cfg(target_os = "windows")]
pub mod pipe;

pub use protocol::{
    DaemonStatusDto, DraftItemDto, IpcRequest, IpcResponse, MAX_IPC_MESSAGE_BYTES,
    OnboardingStateDto, StorageStatsDto, UpdateInfoDto,
};

#[cfg(target_os = "windows")]
pub use pipe::{IpcClient, IpcServer, default_pipe_name};
