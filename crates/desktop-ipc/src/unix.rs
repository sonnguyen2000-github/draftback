//! NDJSON IPC transport over a private Unix-domain socket.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::protocol::{IpcRequest, IpcResponse, MAX_IPC_MESSAGE_BYTES, encode_ndjson_line};

const IO_TIMEOUT: Duration = Duration::from_secs(5);
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Returns the standard per-user socket path.
///
/// If `XDG_RUNTIME_DIR` is unavailable, the fallback uses the platform temp directory
/// with the effective uid in a private directory.
pub fn default_socket_path() -> Result<PathBuf, String> {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime_dir.is_empty()
    {
        return Ok(PathBuf::from(runtime_dir)
            .join("draftback")
            .join("ipc.sock"));
    }

    let uid = unsafe { getuid() };
    let private_dir = std::env::temp_dir().join(format!("draftback-{uid}"));
    match fs::create_dir(&private_dir) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(format!("failed to create private IPC directory: {err}")),
    }
    let metadata = fs::symlink_metadata(&private_dir)
        .map_err(|err| format!("failed to inspect private IPC directory: {err}"))?;
    if !metadata.file_type().is_dir() || metadata.uid() != uid {
        return Err(format!(
            "refusing to use non-private IPC directory {}",
            private_dir.display()
        ));
    }
    fs::set_permissions(&private_dir, fs::Permissions::from_mode(0o700))
        .map_err(|err| format!("failed to secure private IPC directory: {err}"))?;
    Ok(private_dir.join("ipc.sock"))
}

unsafe extern "C" {
    fn getuid() -> std::os::raw::c_uint;
}

/// Blocking NDJSON server with a background accept loop.
pub struct UnixIpcServer {
    path: PathBuf,
    socket_identity: SocketIdentity,
    stop_flag: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone, Copy)]
struct SocketIdentity {
    device: u64,
    inode: u64,
}

impl UnixIpcServer {
    /// Binds `path`, removes only an existing socket at that path, and starts serving requests.
    pub fn start<F>(path: impl AsRef<Path>, handler: F) -> Result<Self, String>
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        let path = path.as_ref().to_path_buf();
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create IPC socket directory: {err}"))?;

        remove_stale_socket(&path)?;
        let listener = UnixListener::bind(&path)
            .map_err(|err| format!("failed to bind IPC socket {}: {err}", path.display()))?;
        let metadata = fs::symlink_metadata(&path)
            .map_err(|err| format!("failed to inspect bound IPC socket: {err}"))?;
        let socket_identity = SocketIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        if let Err(err) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
            remove_socket_if_owned(&path, socket_identity);
            return Err(format!(
                "failed to set IPC socket permissions to 0600: {err}"
            ));
        }
        listener.set_nonblocking(true).map_err(|err| {
            remove_socket_if_owned(&path, socket_identity);
            format!("failed to configure IPC socket listener: {err}")
        })?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let handler = Arc::new(handler);
        let thread = thread::Builder::new()
            .name("draftback-unix-ipc-server".to_string())
            .spawn(move || accept_loop(listener, stop_clone, handler))
            .map_err(|err| {
                remove_socket_if_owned(&path, socket_identity);
                format!("failed to spawn IPC server thread: {err}")
            })?;

        Ok(Self {
            path,
            socket_identity,
            stop_flag,
            thread: Some(thread),
        })
    }

    /// Filesystem path bound by this server.
    pub fn socket_path(&self) -> &Path {
        &self.path
    }
}

impl Drop for UnixIpcServer {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        remove_socket_if_owned(&self.path, self.socket_identity);
    }
}

/// Client for a single synchronous NDJSON request to a configured Unix socket.
pub struct UnixIpcClient {
    path: PathBuf,
}

impl UnixIpcClient {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Connects, sends one request line, and reads one response line.
    pub fn request(&self, req: &IpcRequest) -> Result<IpcResponse, String> {
        let line = encode_ndjson_line(req)?;
        let mut stream = UnixStream::connect(&self.path).map_err(|err| {
            format!(
                "failed to connect to IPC socket {}: {err}",
                self.path.display()
            )
        })?;
        stream
            .set_read_timeout(Some(IO_TIMEOUT))
            .map_err(|err| format!("failed to set IPC read timeout: {err}"))?;
        stream
            .set_write_timeout(Some(IO_TIMEOUT))
            .map_err(|err| format!("failed to set IPC write timeout: {err}"))?;
        stream
            .write_all(line.as_bytes())
            .map_err(|err| format!("failed to write IPC request: {err}"))?;

        let response = read_ndjson_line(&mut stream, "IPC response")?;
        serde_json::from_slice::<IpcResponse>(&response)
            .map_err(|err| format!("invalid IPC response JSON: {err}"))
    }
}

fn accept_loop<F>(listener: UnixListener, stop_flag: Arc<AtomicBool>, handler: Arc<F>)
where
    F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
{
    while !stop_flag.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                let handler = Arc::clone(&handler);
                let _ = thread::Builder::new()
                    .name("draftback-unix-ipc-client".to_string())
                    .spawn(move || handle_client(stream, &*handler));
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(_) => thread::sleep(ACCEPT_POLL_INTERVAL),
        }
    }
}

fn handle_client(mut stream: UnixStream, handler: &dyn Fn(IpcRequest) -> IpcResponse) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let response = match read_ndjson_line(&mut stream, "IPC request") {
        Ok(raw_request) => match serde_json::from_slice::<IpcRequest>(&raw_request) {
            Ok(request) => handler(request),
            Err(err) => IpcResponse::err(format!("invalid IPC request: {err}")),
        },
        Err(err) => IpcResponse::err(err),
    };

    let line = encode_ndjson_line(&response)
        .or_else(|_| encode_ndjson_line(&IpcResponse::err("IPC response exceeds message limit")));
    if let Ok(line) = line {
        let _ = stream.write_all(line.as_bytes());
    }
}

fn read_ndjson_line(stream: &mut UnixStream, label: &str) -> Result<Vec<u8>, String> {
    let mut reader = BufReader::new(stream);
    let mut bytes = Vec::with_capacity(512);
    let max_read = u64::try_from(MAX_IPC_MESSAGE_BYTES + 1).unwrap_or(u64::MAX);
    let read = (&mut reader)
        .take(max_read)
        .read_until(b'\n', &mut bytes)
        .map_err(|err| format!("failed to read {label}: {err}"))?;

    if read == 0 || bytes.is_empty() {
        return Err(format!("empty {label}"));
    }
    if bytes.len() > MAX_IPC_MESSAGE_BYTES {
        return Err(format!("{label} exceeds 1 MiB limit"));
    }
    if bytes.last() != Some(&b'\n') {
        return Err(format!("{label} is not newline-terminated"));
    }
    bytes.pop();
    if bytes.is_empty() {
        return Err(format!("empty {label}"));
    }
    Ok(bytes)
}

fn remove_stale_socket(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            match UnixStream::connect(path) {
                Ok(_) => {
                    return Err(format!(
                        "IPC socket is already active at {}",
                        path.display()
                    ));
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                    ) => {}
                Err(err) => {
                    return Err(format!(
                        "cannot safely determine whether IPC socket {} is stale: {err}",
                        path.display()
                    ));
                }
            }
            fs::remove_file(path).map_err(|err| {
                format!(
                    "failed to remove stale IPC socket {}: {err}",
                    path.display()
                )
            })
        }
        Ok(_) => Err(format!(
            "refusing to replace non-socket IPC path {}",
            path.display()
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("failed to inspect IPC socket path: {err}")),
    }
}

fn remove_socket_if_owned(path: &Path, identity: SocketIdentity) {
    if let Ok(metadata) = fs::symlink_metadata(path)
        && metadata.file_type().is_socket()
        && metadata.dev() == identity.device
        && metadata.ino() == identity.inode
    {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempSocketDir(PathBuf);

    impl TempSocketDir {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("draftback-ipc-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).expect("create temp socket directory");
            Self(path)
        }

        fn socket_path(&self) -> PathBuf {
            self.0.join("nested").join("ipc.sock")
        }
    }

    impl Drop for TempSocketDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn unix_socket_ndjson_roundtrip_and_private_permissions() {
        let temp = TempSocketDir::new();
        let path = temp.socket_path();
        let server = UnixIpcServer::start(&path, |request| match request {
            IpcRequest::Status => IpcResponse::ok(&"ready"),
            _ => IpcResponse::err("unexpected request"),
        })
        .expect("start server");

        let mode = fs::symlink_metadata(&path)
            .expect("socket metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        let response = UnixIpcClient::new(&path)
            .request(&IpcRequest::Status)
            .expect("roundtrip");
        assert!(response.ok);
        assert_eq!(response.data, Some(serde_json::json!("ready")));
        drop(server);
        assert!(!path.exists());
    }

    #[test]
    fn rejects_oversized_request() {
        let temp = TempSocketDir::new();
        let path = temp.socket_path();
        let _server =
            UnixIpcServer::start(&path, |_| IpcResponse::ok_empty()).expect("start server");
        let mut stream = UnixStream::connect(&path).expect("connect");
        let oversized = vec![b'a'; MAX_IPC_MESSAGE_BYTES + 1];
        let write_result = stream
            .write_all(&oversized)
            .and_then(|()| stream.write_all(b"\n"));
        match read_ndjson_line(&mut stream, "test response") {
            Ok(response) => {
                let response: IpcResponse =
                    serde_json::from_slice(&response).expect("parse response");
                assert!(!response.ok);
                assert!(
                    response
                        .error
                        .as_deref()
                        .is_some_and(|error| error.contains("exceeds 1 MiB limit")),
                    "unexpected oversized-request response: {response:?}"
                );
            }
            Err(_) => {
                // The server may close as soon as the bounded read detects the excess.
                assert!(write_result.is_err());
            }
        }
    }

    #[test]
    fn replaces_stale_socket_but_refuses_non_socket_path() {
        let temp = TempSocketDir::new();
        let path = temp.socket_path();
        fs::create_dir_all(path.parent().expect("socket parent")).expect("create parent");
        let active_listener = UnixListener::bind(&path).expect("bind active socket");
        let result = UnixIpcServer::start(&path, |_| IpcResponse::ok_empty());
        assert!(result.is_err());
        assert!(path.exists());
        drop(active_listener);

        let server =
            UnixIpcServer::start(&path, |_| IpcResponse::ok_empty()).expect("replace stale socket");
        assert!(path.exists());
        drop(server);
        assert!(!path.exists());

        fs::write(&path, "not a socket").expect("create regular file");
        let result = UnixIpcServer::start(&path, |_| IpcResponse::ok_empty());
        assert!(result.is_err());
        assert_eq!(fs::read(&path).expect("read regular file"), b"not a socket");
    }
}
