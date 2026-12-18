//! Background hybrid capture worker, encrypted `DraftStore`, and IPC request dispatcher.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draftback_core::{
    AppContext, CaptureEvent, DEFAULT_MAX_SNAPSHOT_BYTES, DecodeMode, DraftDebouncer, DraftRecord,
    DraftStore, FallbackDecoderPreference, KeyInput, KeystrokeBuffer, NewDraft, PermissionStatus,
    PlatformCapture, PrivacyConfig, StorageSettings, decode_fallback, default_settings_path,
    load_settings, rescue_fast_submit_keys, save_settings,
};
use draftback_win_ipc::{
    DaemonStatusDto, DraftItemDto, IpcRequest, IpcResponse, OnboardingStateDto, StorageStatsDto,
};
use draftback_windows::{CaptureStep, KeystrokeTapHandle, WindowsCapture};
use serde::{Deserialize, Serialize};

use crate::startup;
use crate::updater::UpdateChecker;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct OnboardingDiskState {
    completed: bool,
    step: u8,
}

pub struct DaemonEngine {
    store: Arc<Mutex<Option<DraftStore>>>,
    store_error: Arc<Mutex<Option<String>>>,
    paused: Arc<AtomicBool>,
    ignore_option_shortcuts: Arc<AtomicBool>,
    current_input_source: Arc<Mutex<Option<String>>>,
    fallback_decoder: Arc<Mutex<FallbackDecoderPreference>>,
    settings: Arc<Mutex<StorageSettings>>,
    onboarding: Arc<Mutex<OnboardingDiskState>>,
    revision: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
    pub updater: UpdateChecker,
    worker: Option<JoinHandle<()>>,
    on_quit: Arc<dyn Fn() + Send + Sync>,
    on_status_change: Arc<dyn Fn(bool) + Send + Sync>,
}

impl DaemonEngine {
    pub fn start(
        force_skip_onboarding: bool,
        force_onboarding: bool,
        on_quit: impl Fn() + Send + Sync + 'static,
        on_status_change: impl Fn(bool) + Send + Sync + 'static,
    ) -> Self {
        let mut settings = default_settings_path()
            .map(|p| load_settings(&p))
            .unwrap_or_default()
            .sanitized();

        let mut onboarding = load_onboarding_state();
        if force_skip_onboarding {
            onboarding.completed = true;
            onboarding.step = 0;
        } else if force_onboarding {
            onboarding.completed = false;
            onboarding.step = 0;
            save_onboarding_state(&onboarding);
        }

        // Sync open_at_login / run_elevated flags with actual OS state.
        settings.open_at_login = startup::is_open_at_login();
        if startup::is_elevated_task_installed() {
            settings.run_elevated = true;
        }

        let store = Arc::new(Mutex::new(None));
        let store_error = Arc::new(Mutex::new(None));
        let paused = Arc::new(AtomicBool::new(false));
        let ignore_option_shortcuts = Arc::new(AtomicBool::new(settings.ignore_option_shortcuts));
        let current_input_source = Arc::new(Mutex::new(None));
        let fallback_decoder = Arc::new(Mutex::new(settings.fallback_decoder));
        let settings_arc = Arc::new(Mutex::new(settings));
        let onboarding_arc = Arc::new(Mutex::new(onboarding.clone()));
        let revision = Arc::new(AtomicU64::new(1));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let updater = UpdateChecker::new(env!("CARGO_PKG_VERSION"));

        if onboarding.completed || onboarding.step >= 2 {
            Self::init_store_into(&store, &store_error, settings);
        }

        let engine = Self {
            store: Arc::clone(&store),
            store_error: Arc::clone(&store_error),
            paused: Arc::clone(&paused),
            ignore_option_shortcuts: Arc::clone(&ignore_option_shortcuts),
            current_input_source: Arc::clone(&current_input_source),
            fallback_decoder: Arc::clone(&fallback_decoder),
            settings: Arc::clone(&settings_arc),
            onboarding: Arc::clone(&onboarding_arc),
            revision: Arc::clone(&revision),
            stop_flag: Arc::clone(&stop_flag),
            updater: updater.clone(),
            worker: None,
            on_quit: Arc::new(on_quit),
            on_status_change: Arc::new(on_status_change),
        };

        let onboarding_for_upd = Arc::clone(&onboarding_arc);
        let settings_for_upd = Arc::clone(&settings_arc);
        updater.start_background_loop(move || {
            let done = onboarding_for_upd.lock().is_ok_and(|g| g.completed);
            let auto = settings_for_upd.lock().is_ok_and(|g| g.auto_update);
            done && auto
        });

        let mut engine = engine;
        engine.worker = Some(spawn_capture_worker(
            store,
            paused,
            ignore_option_shortcuts,
            current_input_source,
            fallback_decoder,
            settings_arc,
            revision,
            stop_flag,
        ));
        engine
    }

    fn init_store_into(
        store_arc: &Arc<Mutex<Option<DraftStore>>>,
        err_arc: &Arc<Mutex<Option<String>>>,
        settings: StorageSettings,
    ) {
        match DraftStore::open_default(settings.to_retention_config()) {
            Ok(mut s) => {
                let _ = s.set_sqlite_cache_kb(settings.sqlite_cache_kb());
                let _ = s.prune(current_timestamp_ms());
                if let Ok(mut g) = store_arc.lock() {
                    *g = Some(s);
                }
                if let Ok(mut e) = err_arc.lock() {
                    *e = None;
                }
            }
            Err(err) => {
                if let Ok(mut e) = err_arc.lock() {
                    *e = Some(err.to_string());
                }
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub fn is_onboarding_completed(&self) -> bool {
        self.onboarding.lock().is_ok_and(|g| g.completed)
    }

    pub fn toggle_paused(&self) -> bool {
        let next = !self.is_paused();
        self.paused.store(next, Ordering::Release);
        self.revision.fetch_add(1, Ordering::Relaxed);
        (self.on_status_change)(next);
        next
    }

    pub fn handle_ipc(&self, req: IpcRequest) -> IpcResponse {
        match req {
            IpcRequest::Status => {
                let capture = WindowsCapture::new();
                let perms: PermissionStatus = capture.permission_status();
                let store_ready = self.store.lock().is_ok_and(|g| g.is_some());
                let store_error = self.store_error.lock().ok().and_then(|g| g.clone());
                IpcResponse::ok(&DaemonStatusDto {
                    accessibility: perms.accessibility,
                    input_monitoring: perms.input_monitoring,
                    elevated: capture.is_elevated(),
                    store_ready,
                    store_error,
                    paused: self.is_paused(),
                    shortcut: "Ctrl+Shift+D".to_string(),
                    revision: self.revision.load(Ordering::Acquire),
                })
            }
            IpcRequest::ListDrafts { query, mode, limit } => {
                let requested = DecodeMode::parse(&mode);
                let default_pref = self
                    .fallback_decoder
                    .lock()
                    .map(|g| *g)
                    .unwrap_or_default();
                let guard = match self.store.lock() {
                    Ok(g) => g,
                    Err(_) => return IpcResponse::err("store lock poisoned"),
                };
                let Some(store) = guard.as_ref() else {
                    return IpcResponse::ok(&Vec::<DraftItemDto>::new());
                };
                let rows = if query.trim().is_empty() {
                    store.recent(limit)
                } else {
                    store.search(&query, limit)
                };
                match rows {
                    Ok(list) => {
                        let dtos: Vec<DraftItemDto> = list
                            .into_iter()
                            .map(|r| record_to_dto(r, requested, default_pref))
                            .collect();
                        IpcResponse::ok(&dtos)
                    }
                    Err(err) => IpcResponse::err(err.to_string()),
                }
            }
            IpcRequest::DeleteDraft { id } => {
                let mut guard = match self.store.lock() {
                    Ok(g) => g,
                    Err(_) => return IpcResponse::err("store lock poisoned"),
                };
                let Some(store) = guard.as_mut() else {
                    return IpcResponse::ok_empty();
                };
                match store.delete_by_id(id) {
                    Ok(_) => {
                        self.revision.fetch_add(1, Ordering::Relaxed);
                        IpcResponse::ok_empty()
                    }
                    Err(err) => IpcResponse::err(err.to_string()),
                }
            }
            IpcRequest::ClearAll => {
                let mut guard = match self.store.lock() {
                    Ok(g) => g,
                    Err(_) => return IpcResponse::err("store lock poisoned"),
                };
                let Some(store) = guard.as_mut() else {
                    return IpcResponse::ok_empty();
                };
                match store.clear_all() {
                    Ok(_) => {
                        self.revision.fetch_add(1, Ordering::Relaxed);
                        IpcResponse::ok_empty()
                    }
                    Err(err) => IpcResponse::err(err.to_string()),
                }
            }
            IpcRequest::PruneNow => {
                let mut guard = match self.store.lock() {
                    Ok(g) => g,
                    Err(_) => return IpcResponse::err("store lock poisoned"),
                };
                let Some(store) = guard.as_mut() else {
                    return IpcResponse::err("store unavailable");
                };
                match store.prune(current_timestamp_ms()) {
                    Ok(stats) => {
                        self.revision.fetch_add(1, Ordering::Relaxed);
                        IpcResponse::ok(&stats)
                    }
                    Err(err) => IpcResponse::err(err.to_string()),
                }
            }
            IpcRequest::GetStats => {
                let settings = self.settings.lock().map(|g| *g).unwrap_or_default();
                let stats = self
                    .store
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().and_then(|s| s.stats().ok()))
                    .unwrap_or_default();
                IpcResponse::ok(&StorageStatsDto {
                    draft_count: stats.draft_count,
                    total_text_bytes: stats.total_text_bytes,
                    db_file_bytes: stats.db_file_bytes,
                    settings,
                })
            }
            IpcRequest::GetSettings => {
                let settings = self.settings.lock().map(|g| *g).unwrap_or_default();
                IpcResponse::ok(&settings)
            }
            IpcRequest::UpdateSettings { settings } => {
                let clean = settings.sanitized();
                self.ignore_option_shortcuts
                    .store(clean.ignore_option_shortcuts, Ordering::Release);
                if let Ok(mut g) = self.fallback_decoder.lock() {
                    *g = clean.fallback_decoder;
                }
                if let Ok(mut g) = self.settings.lock() {
                    *g = clean;
                }
                if let Ok(path) = default_settings_path() {
                    let _ = save_settings(&path, &clean);
                }
                if let Ok(mut guard) = self.store.lock()
                    && let Some(store) = guard.as_mut()
                {
                    store.set_retention(clean.to_retention_config());
                    let _ = store.set_sqlite_cache_kb(clean.sqlite_cache_kb());
                }
                self.revision.fetch_add(1, Ordering::Relaxed);
                IpcResponse::ok(&clean)
            }
            IpcRequest::SetPaused { paused } => {
                self.paused.store(paused, Ordering::Release);
                self.revision.fetch_add(1, Ordering::Relaxed);
                (self.on_status_change)(paused);
                IpcResponse::ok_empty()
            }
            IpcRequest::GetOnboarding => {
                let ob = self.onboarding.lock().map(|g| g.clone()).unwrap_or_default();
                IpcResponse::ok(&OnboardingStateDto {
                    completed: ob.completed,
                    step: ob.step,
                })
            }
            IpcRequest::SetOnboardingStep { step } => {
                let clamped = step.min(2);
                if let Ok(mut ob) = self.onboarding.lock() {
                    ob.step = clamped;
                    save_onboarding_state(&ob);
                }
                if clamped >= 2 && self.store.lock().is_ok_and(|g| g.is_none()) {
                    let s = self.settings.lock().map(|g| *g).unwrap_or_default();
                    Self::init_store_into(&self.store, &self.store_error, s);
                }
                IpcResponse::ok_empty()
            }
            IpcRequest::CompleteOnboarding => {
                if let Ok(mut ob) = self.onboarding.lock() {
                    ob.completed = true;
                    ob.step = 2;
                    save_onboarding_state(&ob);
                }
                if self.store.lock().is_ok_and(|g| g.is_none()) {
                    let s = self.settings.lock().map(|g| *g).unwrap_or_default();
                    Self::init_store_into(&self.store, &self.store_error, s);
                }
                IpcResponse::ok_empty()
            }
            IpcRequest::GetUpdateStatus => IpcResponse::ok(&self.updater.snapshot()),
            IpcRequest::CheckUpdate => {
                self.updater.trigger_check_async();
                IpcResponse::ok(&self.updater.snapshot())
            }
            IpcRequest::InstallUpdate => {
                self.updater.trigger_install_async();
                IpcResponse::ok(&self.updater.snapshot())
            }
            IpcRequest::SetOpenAtLogin { enabled } => match startup::set_open_at_login(enabled) {
                Ok(()) => {
                    if let Ok(mut g) = self.settings.lock() {
                        g.open_at_login = enabled;
                        if let Ok(path) = default_settings_path() {
                            let _ = save_settings(&path, &g);
                        }
                    }
                    IpcResponse::ok_empty()
                }
                Err(err) => IpcResponse::err(err),
            },
            IpcRequest::SetElevatedMode { enabled } => match startup::set_elevated_mode(enabled) {
                Ok(()) => {
                    if let Ok(mut g) = self.settings.lock() {
                        g.run_elevated = enabled;
                        if let Ok(path) = default_settings_path() {
                            let _ = save_settings(&path, &g);
                        }
                    }
                    IpcResponse::ok_empty()
                }
                Err(err) => IpcResponse::err(err),
            },
            IpcRequest::TrimMemory => {
                if let Ok(mut guard) = self.store.lock()
                    && let Some(store) = guard.as_mut()
                {
                    let _ = store.trim_memory();
                }
                IpcResponse::ok_empty()
            }
            IpcRequest::UninstallApp => {
                self.stop_flag.store(true, Ordering::Release);
                if let Ok(mut guard) = self.store.lock() {
                    *guard = None;
                }
                let _ = draftback_core::delete_default_keychain_key();
                let _ = startup::set_open_at_login(false);
                if startup::is_elevated_task_installed() {
                    let _ = startup::set_elevated_mode(false);
                }
                if let Ok(dir) = draftback_core::default_data_dir() {
                    let _ = fs::remove_dir_all(dir);
                }
                if let Ok(exe) = std::env::current_exe() {
                    let uninstaller = exe.with_file_name("Uninstall.exe");
                    if uninstaller.exists() {
                        let cmd_line = format!(
                            "timeout /t 1 /nobreak >nul & \"{}\" /S",
                            uninstaller.display()
                        );
                        let _ = std::process::Command::new("cmd.exe")
                            .args(["/c", &cmd_line])
                            .creation_flags(0x0800_0000)
                            .spawn();
                    }
                }
                (self.on_quit)();
                IpcResponse::ok_empty()
            }
            IpcRequest::Quit => {
                (self.on_quit)();
                IpcResponse::ok_empty()
            }
        }
    }
}

impl Drop for DaemonEngine {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn spawn_capture_worker(
    store_arc: Arc<Mutex<Option<DraftStore>>>,
    paused: Arc<AtomicBool>,
    ignore_option_shortcuts: Arc<AtomicBool>,
    current_input_source: Arc<Mutex<Option<String>>>,
    fallback_decoder: Arc<Mutex<FallbackDecoderPreference>>,
    settings_arc: Arc<Mutex<StorageSettings>>,
    revision: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("draftback-win-capture".to_string())
        .spawn(move || {
            let capture = WindowsCapture::new();
            let privacy = PrivacyConfig::default();
            let self_pid = std::process::id();
            let mut debouncer = DraftDebouncer::new(600);
            let mut keystroke_buffer = KeystrokeBuffer::new(600, DEFAULT_MAX_SNAPSHOT_BYTES);
            let mut tap_handle: Option<KeystrokeTapHandle> = None;
            let mut last_fallback_ctx: Option<AppContext> = None;
            let mut last_prune_ms = current_timestamp_ms();
            let mut last_activity_at = Instant::now();
            let mut last_poll_at = Instant::now();

            while !stop_flag.load(Ordering::Acquire) {
                if paused.load(Ordering::Acquire) {
                    if let Some(flushed) = debouncer.flush_now(current_timestamp_ms()) {
                        persist_snapshot(&store_arc, &flushed, &revision);
                    }
                    if let Some(flushed) = keystroke_buffer.flush_now(current_timestamp_ms()) {
                        persist_fallback(
                            &store_arc,
                            &fallback_decoder,
                            &current_input_source,
                            &flushed,
                            &revision,
                        );
                    }
                    tap_handle.take();
                    thread::sleep(Duration::from_millis(250));
                    continue;
                }

                if tap_handle.is_none()
                    && let Ok(handle) = capture.start_keystroke_tap(false)
                {
                    tap_handle = Some(handle);
                }

                if let Some(tap) = tap_handle.as_ref() {
                    tap.set_ignore_option_shortcuts(ignore_option_shortcuts.load(Ordering::Relaxed));
                }

                let now_ms = current_timestamp_ms();
                let mut had_activity = false;

                if let Ok(mut g) = current_input_source.lock() {
                    *g = capture.current_input_source_id();
                }

                match capture.poll_once(&privacy, self_pid) {
                    Ok(CaptureStep::Snapshot(CaptureEvent::TextSnapshot { context, text, .. })) => {
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist_fallback(
                                &store_arc,
                                &fallback_decoder,
                                &current_input_source,
                                &flushed,
                                &revision,
                            );
                        }
                        if let Some(tap) = tap_handle.as_ref() {
                            let events = tap.try_recv_all();
                            if !events.is_empty() {
                                had_activity = true;
                            }
                            let keys: Vec<KeyInput> = events.into_iter().map(|e| e.key).collect();
                            if !keys.is_empty()
                                && let Some(ev) = rescue_fast_submit_keys(context.clone(), &keys, now_ms)
                            {
                                persist_fallback(
                                    &store_arc,
                                    &fallback_decoder,
                                    &current_input_source,
                                    &ev,
                                    &revision,
                                );
                            }
                        }
                        if let Some(flushed) = debouncer.observe(context, text, now_ms) {
                            had_activity = true;
                            persist_snapshot(&store_arc, &flushed, &revision);
                        }
                        if debouncer.is_dirty() {
                            had_activity = true;
                        }
                        last_fallback_ctx = None;
                    }
                    Ok(CaptureStep::FallbackContext(ctx)) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            had_activity = true;
                            persist_snapshot(&store_arc, &flushed, &revision);
                        }
                        if let Some(flushed) = keystroke_buffer.flush_if_app_changed(&ctx, now_ms) {
                            had_activity = true;
                            persist_fallback(
                                &store_arc,
                                &fallback_decoder,
                                &current_input_source,
                                &flushed,
                                &revision,
                            );
                        }
                        if let Some(tap) = tap_handle.as_ref() {
                            for ev in tap.try_recv_all() {
                                had_activity = true;
                                if let Some(flushed) =
                                    keystroke_buffer.push_key(ctx.clone(), ev.key, ev.timestamp_ms)
                                {
                                    persist_fallback(
                                        &store_arc,
                                        &fallback_decoder,
                                        &current_input_source,
                                        &flushed,
                                        &revision,
                                    );
                                }
                            }
                        }
                        last_fallback_ctx = Some(ctx);
                    }
                    Ok(
                        CaptureStep::None
                        | CaptureStep::SelfApp
                        | CaptureStep::Blocked
                        | CaptureStep::ElevatedBlocked,
                    ) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist_snapshot(&store_arc, &flushed, &revision);
                        }
                        if let Some(tap) = tap_handle.as_ref() {
                            let events = tap.try_recv_all();
                            if let Some(prev_ctx) = last_fallback_ctx.take() {
                                for ev in events {
                                    if let Some(flushed) = keystroke_buffer.push_key(
                                        prev_ctx.clone(),
                                        ev.key,
                                        ev.timestamp_ms,
                                    ) {
                                        persist_fallback(
                                            &store_arc,
                                            &fallback_decoder,
                                            &current_input_source,
                                            &flushed,
                                            &revision,
                                        );
                                    }
                                }
                            }
                        }
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist_fallback(
                                &store_arc,
                                &fallback_decoder,
                                &current_input_source,
                                &flushed,
                                &revision,
                            );
                        }
                    }
                    Ok(CaptureStep::Snapshot(_)) | Err(_) => {}
                }

                let flush_now_ms = current_timestamp_ms();
                if let Some(flushed) = debouncer.flush_due(flush_now_ms) {
                    persist_snapshot(&store_arc, &flushed, &revision);
                }
                if let Some(flushed) = keystroke_buffer.flush_due(flush_now_ms) {
                    persist_fallback(
                        &store_arc,
                        &fallback_decoder,
                        &current_input_source,
                        &flushed,
                        &revision,
                    );
                }

                if flush_now_ms.saturating_sub(last_prune_ms) >= 60_000 {
                    if let Ok(mut guard) = store_arc.lock()
                        && let Some(store) = guard.as_mut()
                    {
                        let retention = settings_arc
                            .lock()
                            .map(|g| g.to_retention_config())
                            .unwrap_or_default();
                        store.set_retention(retention);
                        let _ = store.prune(flush_now_ms);
                    }
                    last_prune_ms = flush_now_ms;
                }

                if had_activity {
                    last_activity_at = Instant::now();
                }

                // 3-tier adaptive polling: 50ms active / 200ms warm / 500ms deep idle.
                let idle_elapsed = last_activity_at.elapsed();
                let target_step = if idle_elapsed < Duration::from_secs(2) {
                    Duration::from_millis(50)
                } else if idle_elapsed < Duration::from_secs(15) {
                    Duration::from_millis(200)
                } else {
                    Duration::from_millis(500)
                };
                let spent = last_poll_at.elapsed();
                if spent < target_step {
                    thread::sleep(target_step - spent);
                }
                last_poll_at = Instant::now();
            }
        })
        .expect("failed to spawn capture worker")
}

fn persist_snapshot(
    store_arc: &Arc<Mutex<Option<DraftStore>>>,
    event: &CaptureEvent,
    revision: &Arc<AtomicU64>,
) {
    if let CaptureEvent::TextSnapshot {
        context,
        text,
        timestamp_ms,
    } = event
        && let Ok(mut guard) = store_arc.lock()
        && let Some(store) = guard.as_mut()
        && store
            .save_draft(NewDraft {
                context: context.clone(),
                source: "ax".to_string(),
                raw_text: text.clone(),
                decoded_text: text.clone(),
                input_source_id: None,
                timestamp_ms: *timestamp_ms,
            })
            .is_ok()
    {
        revision.fetch_add(1, Ordering::Relaxed);
    }
}

fn persist_fallback(
    store_arc: &Arc<Mutex<Option<DraftStore>>>,
    fallback_decoder: &Arc<Mutex<FallbackDecoderPreference>>,
    current_input_source: &Arc<Mutex<Option<String>>>,
    event: &CaptureEvent,
    revision: &Arc<AtomicU64>,
) {
    if let CaptureEvent::TextSnapshot {
        context,
        text,
        timestamp_ms,
    } = event
    {
        let input_source_id = current_input_source.lock().ok().and_then(|g| g.clone());
        let mode = fallback_decoder
            .lock()
            .map(|g| g.to_decode_mode())
            .unwrap_or(DecodeMode::Auto);
        let decoded = decode_fallback(text, mode, input_source_id.as_deref());

        if let Ok(mut guard) = store_arc.lock()
            && let Some(store) = guard.as_mut()
            && store
                .save_draft(NewDraft {
                    context: context.clone(),
                    source: "fallback".to_string(),
                    raw_text: text.clone(),
                    decoded_text: decoded,
                    input_source_id,
                    timestamp_ms: *timestamp_ms,
                })
                .is_ok()
        {
            revision.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn record_to_dto(
    row: DraftRecord,
    requested_mode: DecodeMode,
    default_pref: FallbackDecoderPreference,
) -> DraftItemDto {
    let text = if row.source == "fallback" {
        let effective_mode = if requested_mode == DecodeMode::Auto {
            default_pref.to_decode_mode()
        } else {
            requested_mode
        };
        decode_fallback(&row.raw_text, effective_mode, row.input_source_id.as_deref())
    } else {
        row.decoded_text
    };
    DraftItemDto {
        id: row.id,
        app_name: row.context.app_name,
        bundle_id: row.context.bundle_id,
        window_title: row.context.window_title,
        source: row.source,
        text,
        raw_text: row.raw_text,
        input_source_id: row.input_source_id,
        updated_at_ms: row.updated_at_ms,
    }
}

fn onboarding_path() -> Option<PathBuf> {
    default_settings_path()
        .ok()
        .map(|p| p.with_file_name("onboarding.json"))
}

fn load_onboarding_state() -> OnboardingDiskState {
    onboarding_path()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<OnboardingDiskState>(&s).ok())
        .unwrap_or_default()
}

fn save_onboarding_state(state: &OnboardingDiskState) {
    if let Some(path) = onboarding_path() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(state) {
            let _ = fs::write(path, json);
        }
    }
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
