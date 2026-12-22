//! `draftback-daemon.exe` entrypoint: Win32 tray + hotkey + Named Pipe IPC + capture daemon.

#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "windows")]
mod engine;
#[cfg(target_os = "windows")]
mod startup;
#[cfg(target_os = "windows")]
mod tray;
mod updater;

fn main() {
    #[cfg(target_os = "windows")]
    {
        std::process::exit(run_windows());
    }

    #[cfg(not(target_os = "windows"))]
    {
        println!("draftback-daemon is only supported on Windows");
    }
}

#[cfg(target_os = "windows")]
fn run_windows() -> i32 {
    use std::sync::Arc;
    use std::time::Instant;

    use draftback_win_ipc::{IpcClient, IpcRequest, IpcServer};

    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--ipc-probe") {
        let t0 = Instant::now();
        let status = IpcClient::request(&IpcRequest::Status);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let stats = IpcClient::request(&IpcRequest::GetStats);
        let pause = IpcClient::request(&IpcRequest::SetPaused { paused: true });
        let resume = IpcClient::request(&IpcRequest::SetPaused { paused: false });
        let drafts = IpcClient::request(&IpcRequest::ListDrafts {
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
            "drafts={}",
            serde_json::to_string(&drafts).unwrap_or_default()
        );
        return if status.is_ok_and(|r| r.ok) { 0 } else { 1 };
    }

    if args.iter().any(|a| a == "--ipc-quit") {
        return match IpcClient::request(&IpcRequest::Quit) {
            Ok(resp) if resp.ok => {
                println!("quit_ok=true");
                0
            }
            Ok(resp) => {
                eprintln!("quit_error={:?}", resp.error);
                1
            }
            Err(err) => {
                eprintln!("quit_ipc_error={err}");
                1
            }
        };
    }

    let _instance_guard = match startup::SingleInstanceGuard::acquire() {
        Ok(g) => g,
        Err(err) => {
            eprintln!("{err}");
            return 0;
        }
    };

    let skip_onboarding = args.iter().any(|a| a == "--skip-onboarding");
    let force_onboarding = args.iter().any(|a| a == "--onboarding");

    let engine = Arc::new(engine::DaemonEngine::start(
        skip_onboarding,
        force_onboarding,
        || tray::post_quit_to_tray(),
        |_paused| tray::post_sync_tray(),
    ));

    let engine_for_ipc = Arc::clone(&engine);
    let mut ipc_server = match IpcServer::start(move |req| engine_for_ipc.handle_ipc(req)) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("failed to start IPC server: {err}");
            return 1;
        }
    };

    if !engine.is_onboarding_completed() {
        tray::launch_ui_helper("drafts");
    }

    let tray_res = tray::run_tray_message_loop(Arc::clone(&engine));
    ipc_server.stop();
    if let Err(err) = tray_res {
        eprintln!("tray loop error: {err}");
        return 1;
    }
    0
}
