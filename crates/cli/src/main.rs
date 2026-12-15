use std::io::{self, Write};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use draftback_core::{
    AppContext, CaptureError, CaptureEvent, DEFAULT_MAX_SNAPSHOT_BYTES, DecodeMode,
    DraftDebouncer, KeystrokeBuffer, PlatformCapture, PrivacyConfig, decode_vietnamese,
};

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    {
        run_macos()
    }

    #[cfg(not(target_os = "macos"))]
    {
        println!("draftback: no platform capture backend configured for this OS");
        ExitCode::SUCCESS
    }
}

#[cfg(target_os = "macos")]
fn run_macos() -> ExitCode {
    let capture = draftback_macos::MacOsCapture::new();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let debug = args.iter().any(|a| a == "--debug");
    let decode_mode = if args.iter().any(|a| a == "--raw") {
        DecodeMode::Raw
    } else if args.iter().any(|a| a == "--vni") {
        DecodeMode::Vni
    } else {
        DecodeMode::Telex
    };
    let cmd = args.iter().find(|a| !a.starts_with('-')).map(String::as_str);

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
            let privacy = PrivacyConfig::default();
            let mut debouncer = DraftDebouncer::new(1200);
            let mut keystroke_buffer = KeystrokeBuffer::new(1200, DEFAULT_MAX_SNAPSHOT_BYTES);
            let tap_handle = match capture.start_keystroke_tap(debug) {
                Ok(handle) => Some(handle),
                Err(err) => {
                    eprintln!("notice: keystroke fallback disabled ({err}); running AX-only");
                    None
                }
            };

            let mut last_diag_key: Option<(i32, Option<String>, Option<String>, bool, bool, bool)> =
                None;
            println!(
                "watching focused text inputs (poll 100ms, debounce 1200ms, fallback={}, mode={})...",
                tap_handle.is_some(),
                decode_mode.as_str()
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
                            print_decoded_fallback(decode_mode, &flushed);
                        }
                        if let Some(tap) = tap_handle.as_ref() {
                            // AX snapshot is authoritative for this control; discard queued fallback keys.
                            let _ = tap.try_recv_all();
                        }
                        if let Some(flushed) = debouncer.observe(context, text, now_ms) {
                            print_event("ax", &flushed);
                            let _ = io::stdout().flush();
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        if let Some(tap) = tap_handle.as_ref() {
                            let keys = tap.try_recv_all();
                            if !keys.is_empty()
                                && let Some(diag) = focus_diag
                                && !diag.blocked_by_privacy
                            {
                                let ctx = AppContext {
                                    app_name: diag.app_name,
                                    bundle_id: diag.bundle_id,
                                    window_title: diag.window_title,
                                };
                                for ev in keys {
                                    if let Some(flushed) =
                                        keystroke_buffer.push_key(ctx.clone(), ev.key, ev.timestamp_ms)
                                    {
                                        print_decoded_fallback(decode_mode, &flushed);
                                    }
                                }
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
                    print_event("ax", &flushed);
                    let _ = io::stdout().flush();
                }
                if let Some(flushed) = keystroke_buffer.flush_due(flush_now_ms) {
                    print_decoded_fallback(decode_mode, &flushed);
                }

                thread::sleep(Duration::from_millis(100));
            }
        }
        Some(other) => {
            eprintln!("unknown subcommand: {other}");
            eprintln!("usage: draftback [status|prompt|snapshot|watch] [--debug] [--telex|--vni|--raw]");
            ExitCode::from(2)
        }
    }
}

fn print_decoded_fallback(mode: DecodeMode, event: &CaptureEvent) {
    match event {
        CaptureEvent::TextSnapshot {
            context,
            text,
            timestamp_ms,
        } => {
            let decoded = decode_vietnamese(text, mode);
            let decoded_event = CaptureEvent::TextSnapshot {
                context: context.clone(),
                text: decoded,
                timestamp_ms: *timestamp_ms,
            };
            let source = format!("fallback/{}", mode.as_str());
            print_event(&source, &decoded_event);
            let _ = io::stdout().flush();
        }
        CaptureEvent::RawKeystroke { .. } => {
            print_event("fallback", event);
            let _ = io::stdout().flush();
        }
    }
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
