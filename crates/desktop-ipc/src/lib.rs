//! Shared desktop IPC protocol and platform transports.

pub mod protocol;

#[cfg(unix)]
pub mod unix;
