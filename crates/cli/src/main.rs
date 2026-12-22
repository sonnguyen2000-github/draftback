use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::io::{self, Write};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::thread;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::time::Duration;

#[cfg(any(target_os = "macos", target_os = "windows"))]
use draftback_core::{
    AppContext, CaptureError, DEFAULT_MAX_SNAPSHOT_BYTES, DraftDebouncer, KeystrokeBuffer,
    NewDraft, PlatformCapture, PrivacyConfig,
};
use draftback_core::{
    CaptureEvent, DecodeMode, DraftRecord, DraftStore, RetentionConfig, decode_vietnamese,
};

#[cfg(target_os = "linux")]
mod linux;
mod setup_plan;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let debug = args.iter().any(|a| a == "--debug");
    let decode_mode = parse_decode_mode(&args);
    let cmd = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(String::as_str);

    match cmd {
        Some("history" | "search" | "prune") => {
            #[cfg(target_os = "linux")]
            {
                if let Some(result) =
                    linux::run_history_search_prune(cmd.unwrap_or_default(), &args)
                {
                    return result;
                }
            }
            match cmd {
                Some("history") => run_history(&args, decode_mode),
                Some("search") => run_search(&args, decode_mode),
                Some("prune") => run_prune(),
                _ => unreachable!("history/search/prune dispatch must have a command"),
            }
        }
        _ => {
            #[cfg(target_os = "linux")]
            {
                linux::run_linux(cmd, &args, debug, decode_mode)
            }

            #[cfg(target_os = "macos")]
            {
                run_macos(cmd, debug, decode_mode)
            }

            #[cfg(target_os = "windows")]
            {
                run_windows(cmd, debug, decode_mode)
            }

            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            {
                let _ = (cmd, debug, decode_mode, args);
                println!("draftback: no platform capture backend configured for this OS");
                ExitCode::SUCCESS
            }
        }
    }
}

fn parse_decode_mode(args: &[String]) -> DecodeMode {
    if args.iter().any(|a| a == "--raw") {
        DecodeMode::Raw
    } else if args.iter().any(|a| a == "--vni") {
        DecodeMode::Vni
    } else {
        DecodeMode::Telex
    }
}

fn run_history(args: &[String], decode_mode: DecodeMode) -> ExitCode {
    let limit = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .nth(1)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(20);

    let store = match DraftStore::open_default(RetentionConfig::default()) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error opening encrypted draft store: {err}");
            return ExitCode::from(1);
        }
    };

    match store.recent(limit) {
        Ok(rows) if rows.is_empty() => {
            println!("no drafts saved yet");
            ExitCode::SUCCESS
        }
        Ok(rows) => {
            for row in rows {
                print_record(&row, decode_mode);
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error reading history: {err}");
            ExitCode::from(1)
        }
    }
}

fn run_search(args: &[String], decode_mode: DecodeMode) -> ExitCode {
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

    let query = terms.join(" ");
    if query.trim().is_empty() {
        eprintln!("usage: draftback search <query...> [--limit N] [--telex|--vni|--raw]");
        return ExitCode::from(2);
    }

    let store = match DraftStore::open_default(RetentionConfig::default()) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error opening encrypted draft store: {err}");
            return ExitCode::from(1);
        }
    };

    match store.search(&query, limit) {
        Ok(rows) if rows.is_empty() => {
            println!("no matching drafts found");
            ExitCode::SUCCESS
        }
        Ok(rows) => {
            for row in rows {
                print_record(&row, decode_mode);
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error searching drafts: {err}");
            ExitCode::from(1)
        }
    }
}

fn run_prune() -> ExitCode {
    let mut store = match DraftStore::open_default(RetentionConfig::default()) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("error opening encrypted draft store: {err}");
            return ExitCode::from(1);
        }
    };

    match store.prune(current_timestamp_ms()) {
        Ok(stats) => {
            println!(
                "pruned drafts: expired={}, over_quota={}",
                stats.expired_deleted, stats.cap_deleted
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error pruning drafts: {err}");
            ExitCode::from(1)
        }
    }
}

#[cfg(target_os = "macos")]
fn run_macos(cmd: Option<&str>, debug: bool, decode_mode: DecodeMode) -> ExitCode {
    let capture = draftback_macos::MacOsCapture::new();

    match cmd {
        None | Some("status") => {
            let status = capture.permission_status();
            println!(
                "draftback backend: {} (accessibility: {}, input_monitoring: {})",
                capture.name(),
                status.accessibility,
                status.input_monitoring
            );
            if !status.accessibility {
                println!(
                    "hint: grant Accessibility permission in System Settings > Privacy & Security > Accessibility, or run `draftback prompt`"
                );
            }
            ExitCode::SUCCESS
        }
        Some("prompt") => {
            let granted = capture.request_accessibility_permission();
            let status = capture.permission_status();
            println!(
                "accessibility prompt triggered (accessibility: {}, input_monitoring: {})",
                granted && status.accessibility,
                status.input_monitoring
            );
            ExitCode::SUCCESS
        }
        Some("snapshot") => {
            let privacy = PrivacyConfig::default();
            if debug {
                match capture.inspect_focus(&privacy) {
                    Ok(Some(diag)) => println!("debug focus: {diag:?}"),
                    Ok(None) => println!("debug focus: none"),
                    Err(err) => eprintln!("debug focus error: {err}"),
                }
            }
            match capture.capture_snapshot(&privacy) {
                Ok(Some(event)) => {
                    print_event("ax", &event);
                    ExitCode::SUCCESS
                }
                Ok(None) => {
                    println!("no active text input snapshot (or blocked by privacy rules)");
                    ExitCode::SUCCESS
                }
                Err(CaptureError::PermissionDenied) => {
                    eprintln!(
                        "error: Accessibility permission denied. Grant it in System Settings or run `draftback prompt`."
                    );
                    ExitCode::from(1)
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::from(1)
                }
            }
        }
        Some("watch") => {
            let mut store = match DraftStore::open_default(RetentionConfig::default()) {
                Ok(mut s) => {
                    if let Err(err) = s.prune(current_timestamp_ms()) {
                        eprintln!("warning: initial prune failed: {err}");
                    }
                    Some(s)
                }
                Err(err) => {
                    eprintln!(
                        "warning: encrypted store unavailable ({err}); running without persistence"
                    );
                    None
                }
            };

            let privacy = PrivacyConfig::default();
            let mut debouncer = DraftDebouncer::new(600);
            let mut keystroke_buffer = KeystrokeBuffer::new(600, DEFAULT_MAX_SNAPSHOT_BYTES);
            let tap_handle = match capture.start_keystroke_tap(debug) {
                Ok(handle) => Some(handle),
                Err(err) => {
                    eprintln!("notice: keystroke fallback disabled ({err}); running AX-only");
                    None
                }
            };

            let mut last_diag_key: Option<(i32, Option<String>, Option<String>, bool, bool, bool)> =
                None;
            let mut last_prune_ms = current_timestamp_ms();
            println!(
                "watching focused text inputs (poll 100ms, debounce 600ms, fallback={}, mode={}, store={})...",
                tap_handle.is_some(),
                decode_mode.as_str(),
                store.is_some()
            );
            let _ = io::stdout().flush();

            loop {
                let now_ms = current_timestamp_ms();
                let focus_diag = capture.inspect_focus(&privacy).ok().flatten();

                if debug && let Some(diag) = focus_diag.as_ref() {
                    let key = (
                        diag.pid,
                        diag.role.clone(),
                        diag.subrole.clone(),
                        diag.value_settable,
                        diag.has_string_value,
                        diag.blocked_by_privacy,
                    );
                    if last_diag_key.as_ref() != Some(&key) {
                        println!(
                            "debug focus: pid={} app={:?} bundle={:?} window={:?} role={:?} subrole={:?} settable={} has_str={} blocked={}",
                            diag.pid,
                            diag.app_name,
                            diag.bundle_id,
                            diag.window_title,
                            diag.role,
                            diag.subrole,
                            diag.value_settable,
                            diag.has_string_value,
                            diag.blocked_by_privacy
                        );
                        let _ = io::stdout().flush();
                        last_diag_key = Some(key);
                    }
                }

                match capture.capture_snapshot(&privacy) {
                    Ok(Some(CaptureEvent::TextSnapshot { context, text, .. })) => {
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            handle_fallback_flush(decode_mode, &flushed, store.as_mut());
                        }
                        if let Some(tap) = tap_handle.as_ref() {
                            // AX snapshot is authoritative for this control; discard queued fallback keys.
                            let _ = tap.try_recv_all();
                        }
                        if let Some(flushed) = debouncer.observe(context, text, now_ms) {
                            handle_ax_flush(&flushed, store.as_mut());
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            handle_ax_flush(&flushed, store.as_mut());
                        }
                        if let Some(diag) = focus_diag
                            && !diag.blocked_by_privacy
                        {
                            let ctx = AppContext {
                                app_name: diag.app_name,
                                bundle_id: diag.bundle_id,
                                window_title: diag.window_title,
                            };
                            if let Some(flushed) =
                                keystroke_buffer.flush_if_app_changed(&ctx, now_ms)
                            {
                                handle_fallback_flush(decode_mode, &flushed, store.as_mut());
                            }
                            if let Some(tap) = tap_handle.as_ref() {
                                for ev in tap.try_recv_all() {
                                    if let Some(flushed) = keystroke_buffer.push_key(
                                        ctx.clone(),
                                        ev.key,
                                        ev.timestamp_ms,
                                    ) {
                                        handle_fallback_flush(
                                            decode_mode,
                                            &flushed,
                                            store.as_mut(),
                                        );
                                    }
                                }
                            }
                        } else {
                            if let Some(tap) = tap_handle.as_ref() {
                                let _ = tap.try_recv_all();
                            }
                            if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                                handle_fallback_flush(decode_mode, &flushed, store.as_mut());
                            }
                        }
                    }
                    Err(CaptureError::PermissionDenied) => {
                        eprintln!(
                            "error: Accessibility permission denied. Grant it in System Settings or run `draftback prompt`."
                        );
                        return ExitCode::from(1);
                    }
                    Err(err) => {
                        eprintln!("warning: {err}");
                    }
                }

                let flush_now_ms = current_timestamp_ms();
                if let Some(flushed) = debouncer.flush_due(flush_now_ms) {
                    handle_ax_flush(&flushed, store.as_mut());
                }
                if let Some(flushed) = keystroke_buffer.flush_due(flush_now_ms) {
                    handle_fallback_flush(decode_mode, &flushed, store.as_mut());
                }

                if flush_now_ms.saturating_sub(last_prune_ms) >= 60_000 {
                    if let Some(s) = store.as_mut()
                        && let Err(err) = s.prune(flush_now_ms)
                    {
                        eprintln!("warning: periodic prune failed: {err}");
                    }
                    last_prune_ms = flush_now_ms;
                }

                thread::sleep(Duration::from_millis(100));
            }
        }
        Some(other) => {
            eprintln!("unknown subcommand: {other}");
            eprintln!(
                "usage: draftback [status|prompt|snapshot|watch|history|search|prune] [--debug] [--telex|--vni|--raw]"
            );
            ExitCode::from(2)
        }
    }
}

#[cfg(target_os = "windows")]
fn run_windows(cmd: Option<&str>, debug: bool, decode_mode: DecodeMode) -> ExitCode {
    let capture = draftback_windows::WindowsCapture::new();

    match cmd {
        None | Some("status") => {
            let status = capture.permission_status();
            let elevated = capture.is_elevated();
            println!(
                "draftback backend: {} (accessibility: {}, input_monitoring: {}, elevated: {})",
                capture.name(),
                status.accessibility,
                status.input_monitoring,
                elevated
            );
            if !elevated {
                println!(
                    "note: running as standard user; elevated (Administrator) windows are skipped by Windows UIPI"
                );
            }
            ExitCode::SUCCESS
        }
        Some("prompt") => {
            let status = capture.permission_status();
            println!(
                "windows capture ready (accessibility: {}, input_monitoring: {}, elevated: {})",
                status.accessibility,
                status.input_monitoring,
                capture.is_elevated()
            );
            ExitCode::SUCCESS
        }
        Some("snapshot") => {
            let privacy = PrivacyConfig::default();
            if debug {
                match capture.inspect_focus(&privacy) {
                    Ok(Some(diag)) => println!("debug focus: {diag:?}"),
                    Ok(None) => println!("debug focus: none"),
                    Err(err) => eprintln!("debug focus error: {err}"),
                }
            }
            match capture.capture_snapshot(&privacy) {
                Ok(Some(event)) => {
                    print_event("uia", &event);
                    ExitCode::SUCCESS
                }
                Ok(None) => {
                    println!("no active text input snapshot (or blocked by privacy/UIPI rules)");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::from(1)
                }
            }
        }
        Some("watch") => {
            let mut store = match DraftStore::open_default(RetentionConfig::default()) {
                Ok(mut s) => {
                    if let Err(err) = s.prune(current_timestamp_ms()) {
                        eprintln!("warning: initial prune failed: {err}");
                    }
                    Some(s)
                }
                Err(err) => {
                    eprintln!(
                        "warning: encrypted store unavailable ({err}); running without persistence"
                    );
                    None
                }
            };

            let privacy = PrivacyConfig::default();
            let mut debouncer = DraftDebouncer::new(600);
            let mut keystroke_buffer = KeystrokeBuffer::new(600, DEFAULT_MAX_SNAPSHOT_BYTES);
            let tap_handle = match capture.start_keystroke_tap(debug) {
                Ok(handle) => Some(handle),
                Err(err) => {
                    eprintln!("notice: keystroke fallback disabled ({err}); running UIA-only");
                    None
                }
            };

            let mut last_diag_key: Option<(u32, Option<String>, Option<String>, bool, bool, bool)> =
                None;
            let mut last_prune_ms = current_timestamp_ms();
            let self_pid = std::process::id();
            println!(
                "watching focused text inputs (poll 100ms, debounce 600ms, fallback={}, mode={}, store={})...",
                tap_handle.is_some(),
                decode_mode.as_str(),
                store.is_some()
            );
            let _ = io::stdout().flush();

            loop {
                let now_ms = current_timestamp_ms();
                if debug && let Ok(Some(diag)) = capture.inspect_focus(&privacy) {
                    let key = (
                        diag.pid,
                        diag.control_type.clone(),
                        diag.class_name.clone(),
                        diag.value_settable,
                        diag.has_string_value,
                        diag.blocked_by_privacy || diag.elevated_window_blocked,
                    );
                    if last_diag_key.as_ref() != Some(&key) {
                        println!(
                            "debug focus: pid={} app={:?} exe={:?} window={:?} type={:?} class={:?} pw={} settable={} has_str={} blocked={} elevated_blocked={}",
                            diag.pid,
                            diag.app_name,
                            diag.bundle_id,
                            diag.window_title,
                            diag.control_type,
                            diag.class_name,
                            diag.is_password,
                            diag.value_settable,
                            diag.has_string_value,
                            diag.blocked_by_privacy,
                            diag.elevated_window_blocked
                        );
                        let _ = io::stdout().flush();
                        last_diag_key = Some(key);
                    }
                }

                match capture.poll_once(&privacy, self_pid) {
                    Ok(draftback_windows::CaptureStep::Snapshot(CaptureEvent::TextSnapshot {
                        context,
                        text,
                        ..
                    })) => {
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            handle_fallback_flush(decode_mode, &flushed, store.as_mut());
                        }
                        if let Some(tap) = tap_handle.as_ref() {
                            let _ = tap.try_recv_all();
                        }
                        if let Some(flushed) = debouncer.observe(context, text, now_ms) {
                            handle_ax_flush(&flushed, store.as_mut());
                        }
                    }
                    Ok(draftback_windows::CaptureStep::FallbackContext(ctx)) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            handle_ax_flush(&flushed, store.as_mut());
                        }
                        if let Some(flushed) = keystroke_buffer.flush_if_app_changed(&ctx, now_ms) {
                            handle_fallback_flush(decode_mode, &flushed, store.as_mut());
                        }
                        if let Some(tap) = tap_handle.as_ref() {
                            for ev in tap.try_recv_all() {
                                if let Some(flushed) =
                                    keystroke_buffer.push_key(ctx.clone(), ev.key, ev.timestamp_ms)
                                {
                                    handle_fallback_flush(decode_mode, &flushed, store.as_mut());
                                }
                            }
                        }
                    }
                    Ok(
                        draftback_windows::CaptureStep::None
                        | draftback_windows::CaptureStep::SelfApp
                        | draftback_windows::CaptureStep::Blocked
                        | draftback_windows::CaptureStep::ElevatedBlocked,
                    ) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            handle_ax_flush(&flushed, store.as_mut());
                        }
                        if let Some(tap) = tap_handle.as_ref() {
                            let _ = tap.try_recv_all();
                        }
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            handle_fallback_flush(decode_mode, &flushed, store.as_mut());
                        }
                    }
                    Ok(draftback_windows::CaptureStep::Snapshot(_)) => {}
                    Err(err) => {
                        eprintln!("warning: {err}");
                    }
                }

                let flush_now_ms = current_timestamp_ms();
                if let Some(flushed) = debouncer.flush_due(flush_now_ms) {
                    handle_ax_flush(&flushed, store.as_mut());
                }
                if let Some(flushed) = keystroke_buffer.flush_due(flush_now_ms) {
                    handle_fallback_flush(decode_mode, &flushed, store.as_mut());
                }

                if flush_now_ms.saturating_sub(last_prune_ms) >= 60_000 {
                    if let Some(s) = store.as_mut()
                        && let Err(err) = s.prune(flush_now_ms)
                    {
                        eprintln!("warning: periodic prune failed: {err}");
                    }
                    last_prune_ms = flush_now_ms;
                }

                thread::sleep(Duration::from_millis(100));
            }
        }
        Some(other) => {
            eprintln!("unknown subcommand: {other}");
            eprintln!(
                "usage: draftback [status|prompt|snapshot|watch|history|search|prune] [--debug] [--telex|--vni|--raw]"
            );
            ExitCode::from(2)
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn handle_ax_flush(event: &CaptureEvent, store: Option<&mut DraftStore>) {
    print_event("ax", event);
    let _ = io::stdout().flush();

    if let (
        Some(store),
        CaptureEvent::TextSnapshot {
            context,
            text,
            timestamp_ms,
        },
    ) = (store, event)
        && let Err(err) = store.save_draft(NewDraft {
            context: context.clone(),
            source: "ax".to_string(),
            raw_text: text.clone(),
            decoded_text: text.clone(),
            input_source_id: None,
            timestamp_ms: *timestamp_ms,
        })
    {
        eprintln!("warning: failed to persist AX draft: {err}");
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn handle_fallback_flush(mode: DecodeMode, event: &CaptureEvent, store: Option<&mut DraftStore>) {
    match event {
        CaptureEvent::TextSnapshot {
            context,
            text,
            timestamp_ms,
        } => {
            let decoded = decode_vietnamese(text, mode);
            let decoded_event = CaptureEvent::TextSnapshot {
                context: context.clone(),
                text: decoded.clone(),
                timestamp_ms: *timestamp_ms,
            };
            let source = format!("fallback/{}", mode.as_str());
            print_event(&source, &decoded_event);
            let _ = io::stdout().flush();

            if let Some(store) = store
                && let Err(err) = store.save_draft(NewDraft {
                    context: context.clone(),
                    source: "fallback".to_string(),
                    raw_text: text.clone(),
                    decoded_text: decoded,
                    input_source_id: None,
                    timestamp_ms: *timestamp_ms,
                })
            {
                eprintln!("warning: failed to persist fallback draft: {err}");
            }
        }
        CaptureEvent::RawKeystroke { .. } => {
            print_event("fallback", event);
            let _ = io::stdout().flush();
        }
    }
}

fn print_record(row: &DraftRecord, mode: DecodeMode) {
    let text = if row.source == "fallback" {
        decode_vietnamese(&row.raw_text, mode)
    } else {
        row.decoded_text.clone()
    };
    println!(
        "#{} [{}] [{}] {} ({}) | window={:?} | text={:?}",
        row.id,
        row.updated_at_ms,
        row.source,
        row.context.app_name,
        row.context.bundle_id.as_deref().unwrap_or("-"),
        row.context.window_title.as_deref().unwrap_or("-"),
        text
    );
}

fn print_event(source: &str, event: &CaptureEvent) {
    match event {
        CaptureEvent::TextSnapshot {
            context,
            text,
            timestamp_ms,
        } => {
            println!(
                "[{}] [{}] {} ({}) | window={:?} | text={:?}",
                timestamp_ms,
                source,
                context.app_name,
                context.bundle_id.as_deref().unwrap_or("-"),
                context.window_title.as_deref().unwrap_or("-"),
                text
            );
        }
        CaptureEvent::RawKeystroke {
            context,
            key,
            timestamp_ms,
        } => {
            println!(
                "[{}] [{}] {} ({}) | key={:?}",
                timestamp_ms,
                source,
                context.app_name,
                context.bundle_id.as_deref().unwrap_or("-"),
                key
            );
        }
    }
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
