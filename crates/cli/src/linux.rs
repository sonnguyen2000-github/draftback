use std::fs::{self, File};
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use draftback_core::{
    CaptureEvent, DEFAULT_MAX_SNAPSHOT_BYTES, DecodeMode, DraftDebouncer, DraftStore,
    KeystrokeBuffer, NewDraft, PlatformCapture, PrivacyConfig, RetentionConfig, decode_vietnamese,
};
use draftback_desktop_ipc::protocol::{DaemonStatusDto, DraftItemDto, IpcRequest};
use draftback_desktop_ipc::unix::{UnixIpcClient, default_socket_path};
use draftback_platform_linux::{CaptureStep, KeystrokeEvent, LinuxCapture};

use crate::setup_plan::{
    CheckMark, SetupOptions, is_gnome_desktop, parse_setup_options, render_checklist_item,
    should_enable_tray_autostart,
};

static WATCH_STOPPED: AtomicBool = AtomicBool::new(false);

pub(crate) fn run_linux(
    cmd: Option<&str>,
    args: &[String],
    debug: bool,
    decode_mode: DecodeMode,
) -> ExitCode {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") || cmd == Some("help") {
        print_usage();
        return ExitCode::SUCCESS;
    }
    match cmd {
        None | Some("status") => run_status(),
        Some("prompt") => run_setup(args, true),
        Some("setup") => run_setup(args, false),
        Some("snapshot") => run_snapshot(debug),
        Some("watch") => run_watch(debug, decode_mode),
        Some(other) => {
            eprintln!("unknown subcommand: {other}");
            print_usage();
            ExitCode::from(2)
        }
    }
}

fn print_usage() {
    eprintln!(
        "usage: draftback [status|prompt|snapshot|watch|history|search|prune|setup] [--debug] [--telex|--vni|--raw]"
    );
    eprintln!("       draftback setup [--check] [--autostart-tray|--no-autostart-tray]");
}

fn run_status() -> ExitCode {
    match daemon_status() {
        Ok(status) => {
            println!(
                "draftback daemon: connected (accessibility: {}, input_monitoring: {}, store_ready: {}, paused: {}, shortcut: {})",
                status.accessibility,
                status.input_monitoring,
                status.store_ready,
                status.paused,
                status.shortcut
            );
            if let Some(error) = status.store_error {
                println!("store warning: {error}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("draftback daemon unavailable: {error}");
            print_capture_diagnostics("daemon is unavailable");
            ExitCode::from(1)
        }
    }
}

fn daemon_status() -> Result<DaemonStatusDto, String> {
    let path = default_socket_path()?;
    let response = UnixIpcClient::new(path).request(&IpcRequest::Status)?;
    if !response.ok {
        return Err(response
            .error
            .unwrap_or_else(|| "daemon rejected status request".to_string()));
    }
    let data = response
        .data
        .ok_or_else(|| "daemon returned no status payload".to_string())?;
    serde_json::from_value(data).map_err(|error| format!("invalid daemon status payload: {error}"))
}

pub(crate) fn run_history_search_prune(command: &str, args: &[String]) -> Option<ExitCode> {
    let request = match command {
        "history" => IpcRequest::ListDrafts {
            query: String::new(),
            mode: list_decode_mode(args),
            limit: args
                .iter()
                .filter(|arg| !arg.starts_with('-'))
                .nth(1)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(20),
        },
        "search" => {
            let (query, limit) = search_query_and_limit(args);
            if query.trim().is_empty() {
                eprintln!("usage: draftback search <query...> [--limit N] [--telex|--vni|--raw]");
                return Some(ExitCode::from(2));
            }
            IpcRequest::ListDrafts {
                query,
                mode: list_decode_mode(args),
                limit,
            }
        }
        "prune" => IpcRequest::PruneNow,
        _ => return None,
    };

    let socket_path = default_socket_path().ok()?;
    let response = UnixIpcClient::new(socket_path).request(&request).ok()?;
    if !response.ok {
        let error = response
            .error
            .unwrap_or_else(|| "daemon rejected request".to_string());
        match command {
            "history" => eprintln!("error reading history: {error}"),
            "search" => eprintln!("error searching drafts: {error}"),
            "prune" => eprintln!("error pruning drafts: {error}"),
            _ => unreachable!("request command was checked above"),
        }
        return Some(ExitCode::from(1));
    }

    match command {
        "history" | "search" => {
            let empty_message = if command == "history" {
                "no drafts saved yet"
            } else {
                "no matching drafts found"
            };
            let Some(data) = response.data else {
                eprintln!("error: daemon returned no draft list");
                return Some(ExitCode::from(1));
            };
            match serde_json::from_value::<Vec<DraftItemDto>>(data) {
                Ok(drafts) if drafts.is_empty() => println!("{empty_message}"),
                Ok(drafts) => {
                    for draft in drafts {
                        println!("{}", format_draft_item(&draft));
                    }
                }
                Err(error) => {
                    eprintln!("error: invalid daemon draft list: {error}");
                    return Some(ExitCode::from(1));
                }
            }
        }
        "prune" => {
            let Some(data) = response.data else {
                eprintln!("error: daemon returned no prune statistics");
                return Some(ExitCode::from(1));
            };
            match prune_counts(&data) {
                Ok((expired, over_quota)) => {
                    println!("{}", format_prune_stats(expired, over_quota));
                }
                Err(error) => {
                    eprintln!("error: invalid daemon prune statistics: {error}");
                    return Some(ExitCode::from(1));
                }
            }
        }
        _ => unreachable!("request command was checked above"),
    }
    Some(ExitCode::SUCCESS)
}

fn list_decode_mode(args: &[String]) -> String {
    if args.iter().any(|arg| arg == "--raw") {
        "raw".to_string()
    } else if args.iter().any(|arg| arg == "--vni") {
        "vni".to_string()
    } else if args.iter().any(|arg| arg == "--telex") {
        "telex".to_string()
    } else {
        "auto".to_string()
    }
}

fn search_query_and_limit(args: &[String]) -> (String, usize) {
    let mut limit = 20usize;
    let mut terms = Vec::new();
    let mut iter = args.iter().peekable();
    let mut skipped_cmd = false;

    while let Some(arg) = iter.next() {
        if arg == "--limit" {
            if let Some(val) = iter.next()
                && let Ok(parsed) = val.parse::<usize>()
            {
                limit = parsed;
            }
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        if !skipped_cmd {
            skipped_cmd = true;
            continue;
        }
        terms.push(arg.as_str());
    }

    (terms.join(" "), limit)
}

fn format_draft_item(draft: &DraftItemDto) -> String {
    format!(
        "#{} [{}] [{}] {} ({}) | window={:?} | text={:?}",
        draft.id,
        draft.updated_at_ms,
        draft.source,
        draft.app_name,
        draft.bundle_id.as_deref().unwrap_or("-"),
        draft.window_title.as_deref().unwrap_or("-"),
        draft.text
    )
}

fn prune_counts(data: &serde_json::Value) -> Result<(usize, usize), String> {
    let count = |field: &str| {
        data.get(field)
            .and_then(serde_json::Value::as_u64)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or_else(|| format!("missing or invalid {field}"))
    };
    Ok((count("expired_deleted")?, count("cap_deleted")?))
}

fn format_prune_stats(expired: usize, over_quota: usize) -> String {
    format!("pruned drafts: expired={expired}, over_quota={over_quota}")
}

fn print_capture_diagnostics(context: &str) {
    println!("capture diagnostics ({context}):");
    let (readable, unreadable) = inspect_input_nodes();
    println!(
        "  /dev/input/event*: {} readable node(s), {} unreadable node(s)",
        readable.len(),
        unreadable.len()
    );
    for path in readable {
        println!("    readable: {}", path.display());
    }
    for (path, error) in unreadable {
        println!("    unreadable: {} ({error})", path.display());
    }

    let capture = LinuxCapture::new();
    thread::sleep(Duration::from_millis(250));
    let permissions = capture.permission_status();
    println!(
        "  keyboard capture: {}",
        if permissions.input_monitoring {
            "at least one readable keyboard"
        } else {
            "no readable keyboard; check /dev/input permissions"
        }
    );
    println!(
        "  DBUS_SESSION_BUS_ADDRESS: {}",
        env_state("DBUS_SESSION_BUS_ADDRESS")
    );
    println!("  XDG_RUNTIME_DIR: {}", env_state("XDG_RUNTIME_DIR"));
    println!(
        "  AT-SPI: {}",
        if permissions.accessibility {
            "available"
        } else {
            "unavailable"
        }
    );
    println!(
        "  next steps: run `draftback setup`; inspect `systemctl --user status draftback-daemon`."
    );
}

fn run_snapshot(debug: bool) -> ExitCode {
    let capture = LinuxCapture::new();
    let privacy = PrivacyConfig::default();
    let result = capture.capture_snapshot_wait(&privacy, Duration::from_millis(500));
    if debug {
        match capture.inspect_focus(&privacy) {
            Some(diag) => println!(
                "debug focus: app={:?} bundle={:?} window={:?} role={:?} secure={} blocked={} atspi={} fallback={:?}",
                diag.app_name,
                diag.bundle_id,
                diag.window_title,
                diag.role,
                diag.is_secure,
                diag.blocked_by_privacy,
                diag.atspi_available,
                diag.fallback_reason
            ),
            None => println!("debug focus: none"),
        }
    }
    match result {
        Ok(Some(event)) => {
            crate::print_event("atspi", &event);
            ExitCode::SUCCESS
        }
        Ok(None) => {
            println!("no active text input snapshot (or blocked by privacy rules)");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}

fn run_watch(debug: bool, decode_mode: DecodeMode) -> ExitCode {
    WATCH_STOPPED.store(false, Ordering::Release);
    if unsafe { libc::signal(libc::SIGINT, stop_watch as *const () as libc::sighandler_t) }
        == libc::SIG_ERR
    {
        eprintln!(
            "warning: could not install Ctrl+C handler; watch will still stop on process termination"
        );
    }

    let capture = LinuxCapture::new();
    let mut store = match DraftStore::open_default(RetentionConfig::default()) {
        Ok(mut store) => {
            if let Err(error) = store.prune(crate::current_timestamp_ms()) {
                eprintln!("warning: initial prune failed: {error}");
            }
            Some(store)
        }
        Err(error) => {
            eprintln!(
                "warning: encrypted store unavailable ({error}); running without persistence"
            );
            None
        }
    };
    let privacy = PrivacyConfig::default();
    let mut debouncer = DraftDebouncer::new(600);
    let mut keystroke_buffer = KeystrokeBuffer::new(600, DEFAULT_MAX_SNAPSHOT_BYTES);
    let (sender, receiver) = mpsc::channel();
    let tap_handle = match capture.start_keystroke_tap(move |event| {
        let _ = sender.send(event);
    }) {
        Ok(handle) => Some(handle),
        Err(error) => {
            eprintln!("notice: keystroke fallback disabled ({error}); running AT-SPI-only");
            None
        }
    };
    println!(
        "watching focused text inputs (poll 100ms, debounce 600ms, fallback={}, mode={}, store={}); draft contents are not printed",
        tap_handle.is_some(),
        decode_mode.as_str(),
        store.is_some()
    );
    let _ = io::stdout().flush();

    let mut last_prune_ms = crate::current_timestamp_ms();
    let mut last_diag_key: Option<(Option<String>, Option<String>, bool, bool, bool)> = None;
    while !WATCH_STOPPED.load(Ordering::Acquire) {
        let now_ms = crate::current_timestamp_ms();
        match capture.poll_once(&privacy, std::process::id()) {
            Ok(CaptureStep::Snapshot(CaptureEvent::TextSnapshot { context, text, .. })) => {
                if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                    persist_fallback(decode_mode, &flushed, store.as_mut());
                }
                drain_keys(&receiver);
                if let Some(flushed) = debouncer.observe(context, text, now_ms) {
                    persist_ax(&flushed, store.as_mut());
                }
            }
            Ok(CaptureStep::FallbackContext(context)) => {
                if let Some(flushed) = debouncer.flush_now(now_ms) {
                    persist_ax(&flushed, store.as_mut());
                }
                if let Some(flushed) = keystroke_buffer.flush_if_app_changed(&context, now_ms) {
                    persist_fallback(decode_mode, &flushed, store.as_mut());
                }
                for event in receive_keys(&receiver) {
                    if let KeystrokeEvent::Key { key, timestamp_ms } = event
                        && let Some(flushed) =
                            keystroke_buffer.push_key(context.clone(), key, timestamp_ms)
                    {
                        persist_fallback(decode_mode, &flushed, store.as_mut());
                    }
                }
            }
            Ok(CaptureStep::None | CaptureStep::SelfApp | CaptureStep::Blocked) => {
                if let Some(flushed) = debouncer.flush_now(now_ms) {
                    persist_ax(&flushed, store.as_mut());
                }
                drain_keys(&receiver);
                if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                    persist_fallback(decode_mode, &flushed, store.as_mut());
                }
            }
            Ok(CaptureStep::Snapshot(_)) => {}
            Err(error) => eprintln!("warning: {error}"),
        }

        if debug && let Some(diag) = capture.inspect_focus(&privacy) {
            let key = (
                diag.app_name.clone(),
                diag.role.clone(),
                diag.is_secure,
                diag.blocked_by_privacy,
                diag.atspi_available,
            );
            if last_diag_key.as_ref() != Some(&key) {
                println!(
                    "debug focus: app={:?} role={:?} secure={} blocked={} atspi={} fallback={:?}",
                    diag.app_name,
                    diag.role,
                    diag.is_secure,
                    diag.blocked_by_privacy,
                    diag.atspi_available,
                    diag.fallback_reason
                );
                last_diag_key = Some(key);
            }
        }

        let flush_now_ms = crate::current_timestamp_ms();
        if let Some(flushed) = debouncer.flush_due(flush_now_ms) {
            persist_ax(&flushed, store.as_mut());
        }
        if let Some(flushed) = keystroke_buffer.flush_due(flush_now_ms) {
            persist_fallback(decode_mode, &flushed, store.as_mut());
        }
        if flush_now_ms.saturating_sub(last_prune_ms) >= 60_000 {
            if let Some(store) = store.as_mut()
                && let Err(error) = store.prune(flush_now_ms)
            {
                eprintln!("warning: periodic prune failed: {error}");
            }
            last_prune_ms = flush_now_ms;
        }
        thread::sleep(Duration::from_millis(100));
    }
    println!("watch stopped");
    ExitCode::SUCCESS
}

extern "C" fn stop_watch(_: libc::c_int) {
    WATCH_STOPPED.store(true, Ordering::Release);
}

fn receive_keys(receiver: &mpsc::Receiver<KeystrokeEvent>) -> Vec<KeystrokeEvent> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    events
}

fn drain_keys(receiver: &mpsc::Receiver<KeystrokeEvent>) {
    while receiver.try_recv().is_ok() {}
}

fn persist_ax(event: &CaptureEvent, store: Option<&mut DraftStore>) {
    if let (
        Some(store),
        CaptureEvent::TextSnapshot {
            context,
            text,
            timestamp_ms,
        },
    ) = (store, event)
        && let Err(error) = store.save_draft(NewDraft {
            context: context.clone(),
            source: "ax".to_string(),
            raw_text: text.clone(),
            decoded_text: text.clone(),
            input_source_id: None,
            timestamp_ms: *timestamp_ms,
        })
    {
        eprintln!("warning: failed to persist AT-SPI draft: {error}");
    }
}

fn persist_fallback(mode: DecodeMode, event: &CaptureEvent, store: Option<&mut DraftStore>) {
    if let (
        Some(store),
        CaptureEvent::TextSnapshot {
            context,
            text,
            timestamp_ms,
        },
    ) = (store, event)
    {
        let decoded = decode_vietnamese(text, mode);
        if let Err(error) = store.save_draft(NewDraft {
            context: context.clone(),
            source: "fallback".to_string(),
            raw_text: text.clone(),
            decoded_text: decoded,
            input_source_id: None,
            timestamp_ms: *timestamp_ms,
        }) {
            eprintln!("warning: failed to persist fallback draft: {error}");
        }
    }
}

fn run_setup(args: &[String], prompt_alias: bool) -> ExitCode {
    let options = if prompt_alias {
        SetupOptions {
            check_only: true,
            autostart_tray: None,
        }
    } else {
        match parse_setup_options(args) {
            Ok(options) => options,
            Err(error) => {
                eprintln!("{error}");
                eprintln!(
                    "usage: draftback setup [--check] [--autostart-tray|--no-autostart-tray]"
                );
                return ExitCode::from(2);
            }
        }
    };

    println!(
        "Draftback Linux setup{}",
        if options.check_only {
            " (check only)"
        } else {
            ""
        }
    );
    let mut critical_failure = false;
    let (readable, unreadable) = inspect_input_nodes();
    let capture = LinuxCapture::new();
    thread::sleep(Duration::from_millis(250));
    let permissions = capture.permission_status();
    if permissions.input_monitoring {
        report(
            CheckMark::Ok,
            "evdev",
            &format!(
                "keyboard access available; {} readable event node(s), {} unreadable",
                readable.len(),
                unreadable.len()
            ),
        );
    } else {
        critical_failure = true;
        report(
            CheckMark::Failed,
            "evdev",
            "no readable keyboard device; install the package/udev rule with TAG+=\"uaccess\", reload udev, then log in again",
        );
    }
    for path in &readable {
        println!("    readable: {}", path.display());
    }
    for (path, error) in &unreadable {
        println!("    unreadable: {} ({error})", path.display());
    }

    if !env_is_set("DBUS_SESSION_BUS_ADDRESS") {
        report(
            CheckMark::Warning,
            "session D-Bus",
            "DBUS_SESSION_BUS_ADDRESS is unset; graphical-session services may be unavailable",
        );
    } else {
        report(
            CheckMark::Ok,
            "session D-Bus",
            "DBUS_SESSION_BUS_ADDRESS is set",
        );
    }
    if !env_is_set("XDG_RUNTIME_DIR") {
        report(
            CheckMark::Warning,
            "runtime directory",
            "XDG_RUNTIME_DIR is unset; IPC uses a private temporary path",
        );
    } else {
        report(CheckMark::Ok, "runtime directory", "XDG_RUNTIME_DIR is set");
    }

    if is_gnome_desktop(
        std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
        std::env::var("XDG_SESSION_DESKTOP").ok().as_deref(),
    ) {
        configure_gnome_accessibility(options.check_only);
    } else {
        report(
            CheckMark::Warning,
            "GNOME accessibility",
            "GNOME desktop not detected; no setting changed",
        );
    }

    if service_present("org.freedesktop.secrets") {
        report(
            CheckMark::Ok,
            "Secret Service",
            "org.freedesktop.secrets is present on the session bus; unlock/key availability is not verified",
        );
    } else {
        report(
            CheckMark::Warning,
            "Secret Service",
            "not available; daemon may use RAM-only storage until a keyring is installed and unlocked",
        );
    }

    drop(capture);
    let atspi_capture = LinuxCapture::new();
    let atspi_ready = wait_for_atspi(&atspi_capture);
    if atspi_ready {
        report(CheckMark::Ok, "AT-SPI", "accessibility bus is available");
    } else {
        report(
            CheckMark::Warning,
            "AT-SPI",
            "not available; snapshots are unavailable until at-spi2-core/accessibility is enabled",
        );
    }

    if options.check_only {
        report(
            CheckMark::Warning,
            "daemon service",
            "check only; run `draftback setup` to enable it",
        );
        report(
            CheckMark::Warning,
            "tray autostart",
            if draftback_linux_daemon::startup::is_autostart_enabled() {
                "already enabled (no changes made)"
            } else {
                "not enabled (no changes made)"
            },
        );
    } else if ensure_daemon_service() {
        report(
            CheckMark::Ok,
            "daemon service",
            "enabled and started for this user",
        );
    } else {
        critical_failure = true;
        report(
            CheckMark::Failed,
            "daemon service",
            "could not enable/start draftback-daemon.service; install the .deb and check `systemctl --user status draftback-daemon`",
        );
    }

    if !options.check_only {
        let autostart = choose_autostart(options.autostart_tray);
        match draftback_linux_daemon::startup::set_autostart(autostart) {
            Ok(()) => report(
                CheckMark::Ok,
                "tray autostart",
                if autostart { "enabled" } else { "disabled" },
            ),
            Err(error) => report(CheckMark::Warning, "tray autostart", &error),
        }
    }

    if critical_failure {
        println!("setup incomplete: resolve failed items above; exit status 1");
        ExitCode::from(1)
    } else {
        println!(
            "setup checks complete; review warnings above. Use `draftback prompt` or `draftback setup --check` to recheck."
        );
        ExitCode::SUCCESS
    }
}

fn configure_gnome_accessibility(check_only: bool) {
    let current = run_command(
        "gsettings",
        &[
            "get",
            "org.gnome.desktop.interface",
            "toolkit-accessibility",
        ],
    );
    match current {
        Ok(output) if output.trim() == "true" => report(
            CheckMark::Ok,
            "GNOME accessibility",
            "toolkit-accessibility is already true",
        ),
        Ok(_) if check_only => report(
            CheckMark::Warning,
            "GNOME accessibility",
            "toolkit-accessibility is off; rerun `draftback setup` to enable",
        ),
        Ok(_) => match run_command(
            "gsettings",
            &[
                "set",
                "org.gnome.desktop.interface",
                "toolkit-accessibility",
                "true",
            ],
        ) {
            Ok(_) => report(
                CheckMark::Ok,
                "GNOME accessibility",
                "enabled toolkit-accessibility",
            ),
            Err(error) => report(CheckMark::Warning, "GNOME accessibility", &error),
        },
        Err(error) => report(CheckMark::Warning, "GNOME accessibility", &error),
    }
}

fn ensure_daemon_service() -> bool {
    let load_state = run_command(
        "systemctl",
        &[
            "--user",
            "show",
            "-p",
            "LoadState",
            "--value",
            "draftback-daemon.service",
        ],
    );
    match load_state {
        Ok(state) if state.trim() != "not-found" && !state.trim().is_empty() => {}
        _ => {
            report(
                CheckMark::Failed,
                "daemon unit",
                "draftback-daemon.service is not installed; install the .deb first (no sudo used)",
            );
            return false;
        }
    }
    run_command(
        "systemctl",
        &["--user", "enable", "--now", "draftback-daemon.service"],
    )
    .is_ok()
}

fn service_present(name: &str) -> bool {
    run_command("busctl", &["--user", "--no-pager", "status", name]).is_ok()
}

fn run_command(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run {program}: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("{program} failed: {}", stderr.trim()))
    }
}

fn choose_autostart(explicit_choice: Option<bool>) -> bool {
    if explicit_choice.is_some() {
        return should_enable_tray_autostart(explicit_choice, false, None);
    }
    if !io::stdin().is_terminal() {
        println!("tray autostart: skipped (non-interactive; use --autostart-tray to enable)");
        return false;
    }
    print!("Enable Draftback tray at login? [y/N] ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    let read = io::stdin().read_line(&mut answer).is_ok();
    should_enable_tray_autostart(None, true, read.then_some(answer.as_str()))
}

fn wait_for_atspi(capture: &LinuxCapture) -> bool {
    for _ in 0..5 {
        if capture.permission_status().accessibility {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

fn inspect_input_nodes() -> (Vec<std::path::PathBuf>, Vec<(std::path::PathBuf, String)>) {
    let mut readable = Vec::new();
    let mut unreadable = Vec::new();
    let Ok(entries) = fs::read_dir("/dev/input") else {
        return (
            readable,
            vec![(
                Path::new("/dev/input").to_path_buf(),
                "cannot enumerate directory".to_string(),
            )],
        );
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_event = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.strip_prefix("event").is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                })
            });
        if !is_event {
            continue;
        }
        match File::open(&path) {
            Ok(_) => readable.push(path),
            Err(error) => unreadable.push((path, error.to_string())),
        }
    }
    (readable, unreadable)
}

fn env_is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

fn env_state(name: &str) -> &'static str {
    if env_is_set(name) { "set" } else { "not set" }
}

fn report(mark: CheckMark, label: &str, detail: &str) {
    println!("{}", render_checklist_item(mark, label, detail));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_decode_mode_defaults_to_auto_and_honors_explicit_flags() {
        assert_eq!(list_decode_mode(&[]), "auto");
        assert_eq!(list_decode_mode(&["--telex".to_string()]), "telex");
        assert_eq!(list_decode_mode(&["--vni".to_string()]), "vni");
        assert_eq!(list_decode_mode(&["--raw".to_string()]), "raw");
        assert_eq!(
            list_decode_mode(&["--telex".to_string(), "--raw".to_string()]),
            "raw"
        );
    }

    #[test]
    fn draft_item_format_matches_history_output() {
        let draft = DraftItemDto {
            id: 7,
            app_name: "Editor".to_string(),
            bundle_id: Some("org.example.Editor".to_string()),
            window_title: Some("Draft".to_string()),
            source: "ax".to_string(),
            text: "hello".to_string(),
            raw_text: "hello".to_string(),
            input_source_id: None,
            updated_at_ms: 20,
        };
        assert_eq!(
            format_draft_item(&draft),
            "#7 [20] [ax] Editor (org.example.Editor) | window=\"Draft\" | text=\"hello\""
        );
    }

    #[test]
    fn prune_stats_parse_and_format_like_local_prune() {
        let data = serde_json::json!({"expired_deleted": 2, "cap_deleted": 3});
        let counts = prune_counts(&data).expect("parse prune statistics");
        assert_eq!(counts, (2, 3));
        assert_eq!(
            format_prune_stats(counts.0, counts.1),
            "pruned drafts: expired=2, over_quota=3"
        );
    }

    #[test]
    fn search_query_and_limit_preserve_existing_argument_behavior() {
        let args = ["search", "first", "second", "--limit", "8", "--raw"].map(str::to_string);
        assert_eq!(
            search_query_and_limit(&args),
            ("first second".to_string(), 8)
        );
    }
}
