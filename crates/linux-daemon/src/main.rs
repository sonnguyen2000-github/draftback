//! Linux background daemon with private Unix-socket IPC.

#[cfg(any(target_os = "linux", all(unix, test)))]
mod engine;
#[cfg(any(target_os = "linux", all(unix, test)))]
use draftback_linux_daemon::startup;

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(run_linux());
}

#[cfg(not(target_os = "linux"))]
fn main() {
    // Keep Linux's cross-platform IPC and capture stubs type-checked by workspace builds.
    let _ = std::any::type_name::<draftback_desktop_ipc::protocol::IpcRequest>();
    let _ = std::any::type_name::<draftback_platform_linux::LinuxCapture>();
    eprintln!("draftback-daemon is only supported on Linux");
}

#[cfg(target_os = "linux")]
fn run_linux() -> i32 {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use draftback_desktop_ipc::protocol::IpcRequest;
    use draftback_desktop_ipc::unix::{UnixIpcServer, default_socket_path};

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--ipc-probe") {
        return run_ipc_probe();
    }
    if args.iter().any(|arg| arg == "--ipc-quit") {
        return match request_default_socket(&IpcRequest::Quit) {
            Ok(response) if response.ok => {
                println!("quit_ok=true");
                0
            }
            Ok(response) => {
                eprintln!("quit_error={:?}", response.error);
                1
            }
            Err(error) => {
                eprintln!("quit_ipc_error={error}");
                1
            }
        };
    }

    let _instance_guard = match startup::SingleInstanceGuard::acquire() {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("{error}");
            return 1;
        }
    };
    if !startup::has_runtime_dir() {
        eprintln!("XDG_RUNTIME_DIR unavailable; using a private temporary IPC/lock directory");
    }
    if !startup::has_session_bus() {
        eprintln!(
            "DBUS_SESSION_BUS_ADDRESS unavailable; AT-SPI and Secret Service may be unavailable"
        );
    }

    let quit_requested = Arc::new(AtomicBool::new(false));
    let quit_from_ipc = Arc::clone(&quit_requested);
    let skip_onboarding = args.iter().any(|arg| arg == "--skip-onboarding");
    let force_onboarding = args.iter().any(|arg| arg == "--onboarding");
    let engine = Arc::new(engine::DaemonEngine::start(
        skip_onboarding,
        force_onboarding,
        move || quit_from_ipc.store(true, Ordering::Release),
        |_paused| {},
    ));

    let engine_for_ipc = Arc::clone(&engine);
    let socket_path = match default_socket_path() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("failed to resolve IPC socket path: {error}");
            return 1;
        }
    };
    let ipc_server = match UnixIpcServer::start(&socket_path, move |request| {
        engine_for_ipc.handle_ipc(request)
    }) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("failed to start IPC server: {error}");
            return 1;
        }
    };

    eprintln!(
        "draftback-daemon IPC listening at {}",
        ipc_server.socket_path().display()
    );
    while !quit_requested.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(100));
    }

    drop(ipc_server);
    drop(engine);
    drop(_instance_guard);
    if let Some(runtime_dir) = socket_path.parent() {
        let _ = std::fs::remove_file(runtime_dir.join("lock"));
        let _ = std::fs::remove_file(&socket_path);
        let _ = std::fs::remove_dir(runtime_dir);
    }
    0
}

#[cfg(target_os = "linux")]
fn run_ipc_probe() -> i32 {
    use std::time::Instant;

    use draftback_desktop_ipc::protocol::IpcRequest;

    let started = Instant::now();
    let status = request_default_socket(&IpcRequest::Status);
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let status = match status {
        Ok(response) => response,
        Err(error) => {
            println!("ipc_probe_latency_ms={elapsed_ms:.2}");
            eprintln!("status_error={error}");
            return 1;
        }
    };
    let stats = request_default_socket(&IpcRequest::GetStats);
    let pause = request_default_socket(&IpcRequest::SetPaused { paused: true });
    let resume = request_default_socket(&IpcRequest::SetPaused { paused: false });
    let drafts = request_default_socket(&IpcRequest::ListDrafts {
        query: String::new(),
        mode: "auto".to_string(),
        limit: 10,
    });

    println!("ipc_probe_latency_ms={elapsed_ms:.2}");
    println!(
        "status={}",
        serde_json::to_string(&status).unwrap_or_default()
    );
    println!(
        "stats={}",
        serde_json::to_string(&stats).unwrap_or_default()
    );
    println!(
        "pause={}",
        serde_json::to_string(&pause).unwrap_or_default()
    );
    println!(
        "resume={}",
        serde_json::to_string(&resume).unwrap_or_default()
    );
    println!(
        "drafts_ok={}",
        drafts.as_ref().is_ok_and(|response| response.ok)
    );
    if let Ok(response) = drafts {
        let count = response
            .data
            .and_then(|data| data.as_array().map(Vec::len))
            .unwrap_or_default();
        println!("draft_count={count}");
    }
    if !status.ok {
        return 1;
    }
    0
}

#[cfg(target_os = "linux")]
fn request_default_socket(
    request: &draftback_desktop_ipc::protocol::IpcRequest,
) -> Result<draftback_desktop_ipc::protocol::IpcResponse, String> {
    use draftback_desktop_ipc::unix::UnixIpcClient;

    let path = draftback_desktop_ipc::unix::default_socket_path()?;
    UnixIpcClient::new(path).request(request)
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    #[test]
    fn ipc_probe_reports_a_clean_error_when_socket_is_missing() {
        use draftback_desktop_ipc::protocol::IpcRequest;
        use draftback_desktop_ipc::unix::UnixIpcClient;

        let missing = std::env::temp_dir().join(format!(
            "draftback-missing-ipc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let started = std::time::Instant::now();
        let result = UnixIpcClient::new(missing).request(&IpcRequest::Status);
        assert!(result.is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn quit_request_triggers_shutdown_flag_and_returns_ok() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        use draftback_desktop_ipc::protocol::{IpcRequest, IpcResponse};
        use draftback_desktop_ipc::unix::{UnixIpcClient, UnixIpcServer};

        let socket = std::env::temp_dir().join(format!(
            "dbq-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let quit = Arc::new(AtomicBool::new(false));
        let quit_handler = Arc::clone(&quit);
        let server = UnixIpcServer::start(&socket, move |request| match request {
            IpcRequest::Quit => {
                quit_handler.store(true, Ordering::Release);
                IpcResponse::ok_empty()
            }
            _ => IpcResponse::err("unexpected request"),
        })
        .expect("start server");

        let response = UnixIpcClient::new(&socket)
            .request(&IpcRequest::Quit)
            .expect("send quit");
        assert!(response.ok);
        assert!(quit.load(Ordering::Acquire));

        drop(server);
        assert!(!socket.exists());
    }
}
