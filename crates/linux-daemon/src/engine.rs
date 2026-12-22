//! Background hybrid Linux capture worker, encrypted `DraftStore`, and IPC dispatcher.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draftback_core::{
    AppContext, CaptureEvent, DEFAULT_MAX_SNAPSHOT_BYTES, DecodeMode, DraftDebouncer, DraftRecord,
    DraftStore, FallbackDecoderPreference, KeyInput, KeystrokeBuffer, NewDraft, PermissionStatus,
    PlatformCapture, PrivacyConfig, StorageError, StorageSettings, decode_fallback,
    default_settings_path, load_settings, rescue_fast_submit_keys, save_settings,
};
use draftback_desktop_ipc::protocol::{
    DaemonStatusDto, DraftItemDto, IpcRequest, IpcResponse, OnboardingStateDto, StorageStatsDto,
};
use draftback_platform_linux::{CaptureStep, EvdevTapHandle, KeystrokeEvent, LinuxCapture};
use serde::{Deserialize, Serialize};

use crate::startup;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct OnboardingDiskState {
    completed: bool,
    step: u8,
}

pub struct DaemonEngine {
    store: Arc<Mutex<Option<DraftStore>>>,
    store_error: Arc<Mutex<Option<String>>>,
    capture: Arc<LinuxCapture>,
    paused: Arc<AtomicBool>,
    fallback_decoder: Arc<Mutex<FallbackDecoderPreference>>,
    settings: Arc<Mutex<StorageSettings>>,
    onboarding: Arc<Mutex<OnboardingDiskState>>,
    revision: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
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

        // Sync persisted controls with the current XDG desktop state.
        settings.open_at_login = startup::is_autostart_enabled();
        settings.run_elevated = false;

        let store = Arc::new(Mutex::new(None));
        let store_error = Arc::new(Mutex::new(None));
        let capture = Arc::new(LinuxCapture::new());
        let paused = Arc::new(AtomicBool::new(false));
        let current_input_source = Arc::new(Mutex::new(None));
        let fallback_decoder = Arc::new(Mutex::new(settings.fallback_decoder));
        let settings_arc = Arc::new(Mutex::new(settings));
        let onboarding_arc = Arc::new(Mutex::new(onboarding.clone()));
        let revision = Arc::new(AtomicU64::new(1));
        let stop_flag = Arc::new(AtomicBool::new(false));
        if onboarding.completed || onboarding.step >= 2 {
            Self::init_store_into(&store, &store_error, settings);
        }

        let engine = Self {
            store: Arc::clone(&store),
            store_error: Arc::clone(&store_error),
            capture: Arc::clone(&capture),
            paused: Arc::clone(&paused),
            fallback_decoder: Arc::clone(&fallback_decoder),
            settings: Arc::clone(&settings_arc),
            onboarding: Arc::clone(&onboarding_arc),
            revision: Arc::clone(&revision),
            stop_flag: Arc::clone(&stop_flag),
            worker: None,
            on_quit: Arc::new(on_quit),
            on_status_change: Arc::new(on_status_change),
        };

        let mut engine = engine;
        engine.worker = Some(spawn_capture_worker(
            store,
            capture,
            paused,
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
        let retention = settings.to_retention_config();
        let (mut opened, error) =
            open_store_with_fallback(retention, || DraftStore::open_default(retention));
        if let Some(s) = opened.as_mut() {
            let _ = s.set_sqlite_cache_kb(settings.sqlite_cache_kb());
            let _ = s.prune(current_timestamp_ms());
        }
        if let Ok(mut g) = store_arc.lock() {
            *g = opened;
        }
        if let Ok(mut e) = err_arc.lock() {
            *e = error;
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub fn handle_ipc(&self, req: IpcRequest) -> IpcResponse {
        match req {
            IpcRequest::Status => {
                let perms: PermissionStatus = self.capture.permission_status();
                let store_ready = self.store.lock().is_ok_and(|g| g.is_some());
                let store_error = self.store_error.lock().ok().and_then(|g| g.clone());
                IpcResponse::ok(&DaemonStatusDto {
                    accessibility: perms.accessibility,
                    input_monitoring: perms.input_monitoring,
                    elevated: false,
                    store_ready,
                    store_error,
                    paused: self.is_paused(),
                    shortcut: "Ctrl+Shift+D".to_string(),
                    revision: self.revision.load(Ordering::Acquire),
                })
            }
            IpcRequest::ListDrafts { query, mode, limit } => {
                let requested = DecodeMode::parse(&mode);
                let default_pref = self.fallback_decoder.lock().map(|g| *g).unwrap_or_default();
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
                let mut clean = settings.sanitized();
                clean.open_at_login = startup::is_autostart_enabled();
                clean.run_elevated = false;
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
                let ob = self
                    .onboarding
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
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
            IpcRequest::GetUpdateStatus | IpcRequest::CheckUpdate | IpcRequest::InstallUpdate => {
                IpcResponse::ok_empty()
            }
            IpcRequest::SetOpenAtLogin { enabled } => match startup::set_autostart(enabled) {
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
            IpcRequest::SetElevatedMode { .. } => IpcResponse::ok_empty(),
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
                let _ = startup::set_autostart(false);
                if let Ok(dir) = draftback_core::default_data_dir() {
                    let _ = fs::remove_dir_all(dir);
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
    capture: Arc<LinuxCapture>,
    paused: Arc<AtomicBool>,
    current_input_source: Arc<Mutex<Option<String>>>,
    fallback_decoder: Arc<Mutex<FallbackDecoderPreference>>,
    settings_arc: Arc<Mutex<StorageSettings>>,
    revision: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("draftback-linux-capture".to_string())
        .spawn(move || {
            let privacy = PrivacyConfig::default();
            let self_pid = std::process::id();
            let mut debouncer = DraftDebouncer::new(600);
            let mut keystroke_buffer = KeystrokeBuffer::new(600, DEFAULT_MAX_SNAPSHOT_BYTES);
            let (event_tx, event_rx) = std::sync::mpsc::channel();
            let mut tap_handle: Option<EvdevTapHandle> = None;
            let mut last_fallback_ctx: Option<AppContext> = None;
            let mut last_prune_ms = current_timestamp_ms();
            let mut last_activity_at = Instant::now();
            let mut last_poll_at = Instant::now();
            let mut last_tap_attempt_at: Option<Instant> = None;
            let mut last_ui_open_at: Option<Instant> = None;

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
                    while event_rx.try_recv().is_ok() {}
                    thread::sleep(Duration::from_millis(250));
                    continue;
                }

                if tap_handle.is_none()
                    && last_tap_attempt_at
                        .is_none_or(|attempt| attempt.elapsed() >= Duration::from_secs(5))
                {
                    let sender = event_tx.clone();
                    if let Ok(handle) = capture.start_keystroke_tap(move |event| {
                        let _ = sender.send(event);
                    }) {
                        tap_handle = Some(handle);
                    }
                    last_tap_attempt_at = Some(Instant::now());
                }

                let now_ms = current_timestamp_ms();
                let mut had_activity = false;

                if let Ok(mut g) = current_input_source.lock() {
                    *g = capture.current_input_source_id();
                }

                match capture.poll_once(&privacy, self_pid) {
                    Ok(CaptureStep::Snapshot(CaptureEvent::TextSnapshot {
                        context, text, ..
                    })) => {
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist_fallback(
                                &store_arc,
                                &fallback_decoder,
                                &current_input_source,
                                &flushed,
                                &revision,
                            );
                        }
                        let events = drain_keystroke_events(&event_rx);
                        open_ui_for_hotkey_events(&events, &mut last_ui_open_at);
                        let keys: Vec<KeyInput> = events
                            .iter()
                            .filter_map(|event| match event {
                                KeystrokeEvent::Key { key, .. } => Some(*key),
                                KeystrokeEvent::OpenUiHotkey => None,
                            })
                            .collect();
                        had_activity |= !keys.is_empty();
                        if !keys.is_empty()
                            && let Some(ev) =
                                rescue_fast_submit_keys(context.clone(), &keys, now_ms)
                        {
                            persist_fallback(
                                &store_arc,
                                &fallback_decoder,
                                &current_input_source,
                                &ev,
                                &revision,
                            );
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
                        let events = drain_keystroke_events(&event_rx);
                        open_ui_for_hotkey_events(&events, &mut last_ui_open_at);
                        for event in events {
                            if let KeystrokeEvent::Key { key, timestamp_ms } = event {
                                had_activity = true;
                                if let Some(flushed) =
                                    keystroke_buffer.push_key(ctx.clone(), key, timestamp_ms)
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
                    Ok(CaptureStep::None | CaptureStep::SelfApp | CaptureStep::Blocked) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist_snapshot(&store_arc, &flushed, &revision);
                        }
                        let events = drain_keystroke_events(&event_rx);
                        open_ui_for_hotkey_events(&events, &mut last_ui_open_at);
                        if let Some(prev_ctx) = last_fallback_ctx.take() {
                            for event in events {
                                if let KeystrokeEvent::Key { key, timestamp_ms } = event
                                    && let Some(flushed) = keystroke_buffer.push_key(
                                        prev_ctx.clone(),
                                        key,
                                        timestamp_ms,
                                    )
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

                let target_step = adaptive_poll_interval(last_activity_at.elapsed());
                let spent = last_poll_at.elapsed();
                if spent < target_step {
                    thread::sleep(target_step - spent);
                }
                last_poll_at = Instant::now();
            }
        })
        .expect("failed to spawn capture worker")
}

fn drain_keystroke_events(
    receiver: &std::sync::mpsc::Receiver<KeystrokeEvent>,
) -> Vec<KeystrokeEvent> {
    receiver.try_iter().collect()
}

fn open_ui_for_hotkey_events(events: &[KeystrokeEvent], last_open_at: &mut Option<Instant>) {
    if events
        .iter()
        .any(|event| matches!(event, KeystrokeEvent::OpenUiHotkey))
        && last_open_at.is_none_or(|last| last.elapsed() >= Duration::from_millis(500))
    {
        *last_open_at = Some(Instant::now());
        spawn_ui();
    }
}

fn ui_open_command(
    current_exe: &Path,
    search_path: Option<&OsStr>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<UiOpenCommand> {
    let sibling_binary = current_exe.parent()?.join("draftback-ui");
    let program = if is_file(&sibling_binary) {
        sibling_binary
    } else {
        search_path
            .into_iter()
            .flat_map(std::env::split_paths)
            .map(|directory| directory.join("draftback-ui"))
            .find(|candidate| is_file(candidate))?
    };

    Some(UiOpenCommand {
        program,
        args: ["--tab", "drafts"],
    })
}

struct UiOpenCommand {
    program: PathBuf,
    args: [&'static str; 2],
}

fn spawn_ui() {
    let current_exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("warning: could not locate draftback-daemon executable: {error}");
            return;
        }
    };
    let search_path = std::env::var_os("PATH");
    let Some(command) = ui_open_command(&current_exe, search_path.as_deref(), Path::is_file) else {
        eprintln!("warning: could not find draftback-ui beside daemon or in PATH");
        return;
    };

    match std::process::Command::new(&command.program)
        .args(command.args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            if let Err(error) = thread::Builder::new()
                .name("draftback-ui-reaper".to_string())
                .spawn(move || match child.wait() {
                    Ok(status) if !status.success() => {
                        eprintln!("warning: draftback-ui exited with status {status}");
                    }
                    Ok(_) => {}
                    Err(error) => eprintln!("warning: failed waiting for draftback-ui: {error}"),
                })
            {
                eprintln!("warning: failed to monitor draftback-ui process: {error}");
            }
        }
        Err(error) => {
            eprintln!(
                "warning: failed to spawn draftback-ui at {}: {error}",
                command.program.display()
            );
        }
    }
}

fn open_store_with_fallback(
    retention: draftback_core::RetentionConfig,
    open_default: impl FnOnce() -> Result<DraftStore, StorageError>,
) -> (Option<DraftStore>, Option<String>) {
    match open_default() {
        Ok(store) => (Some(store), None),
        Err(original_error) => {
            let original_error = original_error.to_string();
            match DraftStore::open_in_memory_default(retention) {
                Ok(store) => {
                    eprintln!(
                        "warning: encrypted draft store unavailable ({original_error}); drafts are being kept in RAM only"
                    );
                    (
                        Some(store),
                        Some(format!(
                            "{original_error}; drafts are being kept in RAM only and will be lost when Draftback exits"
                        )),
                    )
                }
                Err(memory_error) => {
                    eprintln!(
                        "error: encrypted and RAM-only draft stores are unavailable ({original_error}; {memory_error})"
                    );
                    (
                        None,
                        Some(format!(
                            "{original_error}; RAM-only fallback failed: {memory_error}"
                        )),
                    )
                }
            }
        }
    }
}

fn adaptive_poll_interval(idle_elapsed: Duration) -> Duration {
    if idle_elapsed < Duration::from_secs(2) {
        Duration::from_millis(50)
    } else if idle_elapsed < Duration::from_secs(15) {
        Duration::from_millis(200)
    } else {
        Duration::from_millis(500)
    }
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
        decode_fallback(
            &row.raw_text,
            effective_mode,
            row.input_source_id.as_deref(),
        )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn record(source: &str, raw_text: &str, decoded_text: &str) -> DraftRecord {
        DraftRecord {
            id: 7,
            context: AppContext {
                app_name: "Editor".to_string(),
                bundle_id: Some("org.example.Editor".to_string()),
                window_title: Some("Draft".to_string()),
            },
            source: source.to_string(),
            raw_text: raw_text.to_string(),
            decoded_text: decoded_text.to_string(),
            input_source_id: None,
            byte_len: raw_text.len(),
            created_at_ms: 10,
            updated_at_ms: 20,
        }
    }

    #[test]
    fn record_to_dto_preserves_ax_decoded_text_and_metadata() {
        let dto = record_to_dto(
            record("ax", "raw", "decoded"),
            DecodeMode::Auto,
            FallbackDecoderPreference::Auto,
        );
        assert_eq!(dto.id, 7);
        assert_eq!(dto.app_name, "Editor");
        assert_eq!(dto.bundle_id.as_deref(), Some("org.example.Editor"));
        assert_eq!(dto.window_title.as_deref(), Some("Draft"));
        assert_eq!(dto.text, "decoded");
        assert_eq!(dto.raw_text, "raw");
        assert_eq!(dto.updated_at_ms, 20);
    }

    #[test]
    fn record_to_dto_redecodes_fallback_using_requested_mode() {
        let dto = record_to_dto(
            record("fallback", "xin chao", "ignored"),
            DecodeMode::Raw,
            FallbackDecoderPreference::Telex,
        );
        assert_eq!(dto.text, "xin chao");
        assert_eq!(dto.raw_text, "xin chao");
    }

    #[test]
    fn adaptive_polling_uses_active_warm_and_idle_intervals() {
        assert_eq!(
            adaptive_poll_interval(Duration::ZERO),
            Duration::from_millis(50)
        );
        assert_eq!(
            adaptive_poll_interval(Duration::from_secs(2)),
            Duration::from_millis(200)
        );
        assert_eq!(
            adaptive_poll_interval(Duration::from_secs(15)),
            Duration::from_millis(500)
        );
    }

    #[test]
    fn storage_open_failure_uses_ephemeral_memory_store() {
        let retention = draftback_core::RetentionConfig::default();
        let (store, error) = open_store_with_fallback(retention, || {
            Err(StorageError::Keychain(
                "Secret Service unavailable".to_string(),
            ))
        });
        let mut store = store.expect("memory fallback should be available");
        assert!(
            error
                .as_deref()
                .is_some_and(|message| message.contains("RAM only"))
        );

        let id = store
            .save_draft(NewDraft {
                context: AppContext {
                    app_name: "Editor".to_string(),
                    bundle_id: Some("org.example.Editor".to_string()),
                    window_title: Some("Untitled".to_string()),
                },
                source: "ax".to_string(),
                raw_text: "memory-only draft".to_string(),
                decoded_text: "memory-only draft".to_string(),
                input_source_id: None,
                timestamp_ms: current_timestamp_ms(),
            })
            .expect("save in fallback store");

        assert_eq!(store.recent(10).expect("list drafts").len(), 1);
        assert_eq!(
            store
                .search("memory-only", 10)
                .expect("search drafts")
                .len(),
            1
        );
        assert_eq!(store.stats().expect("store stats").draft_count, 1);
        assert_eq!(store.stats().expect("store stats").db_file_bytes, 0);
        assert_eq!(store.delete_by_id(id).expect("delete draft"), 1);
        store
            .save_draft(NewDraft {
                context: AppContext {
                    app_name: "Editor".to_string(),
                    bundle_id: Some("org.example.Editor".to_string()),
                    window_title: Some("Another untitled".to_string()),
                },
                source: "fallback".to_string(),
                raw_text: "another memory-only draft".to_string(),
                decoded_text: "another memory-only draft".to_string(),
                input_source_id: None,
                timestamp_ms: current_timestamp_ms(),
            })
            .expect("save second fallback draft");
        assert_eq!(store.clear_all().expect("clear drafts"), 1);
        assert_eq!(
            store
                .prune(current_timestamp_ms())
                .expect("prune drafts")
                .expired_deleted,
            0
        );
    }

    #[test]
    fn onboarding_state_keeps_existing_json_shape() {
        let state = OnboardingDiskState {
            completed: true,
            step: 2,
        };
        let json = serde_json::to_value(state).expect("serialize onboarding");
        assert_eq!(json, serde_json::json!({"completed": true, "step": 2}));
    }

    #[test]
    fn ui_open_command_prefers_sibling_binary() {
        let current_exe = Path::new("/opt/draftback/draftback-daemon");
        let sibling = Path::new("/opt/draftback/draftback-ui");
        let in_path = Path::new("/usr/bin/draftback-ui");

        let command = ui_open_command(current_exe, Some(OsStr::new("/usr/bin")), |candidate| {
            candidate == sibling || candidate == in_path
        })
        .expect("sibling UI binary should be found");

        assert_eq!(command.program, sibling);
    }

    #[test]
    fn ui_open_command_falls_back_to_path() {
        let current_exe = Path::new("/opt/draftback/draftback-daemon");
        let expected = Path::new("/usr/local/bin/draftback-ui");

        let command = ui_open_command(
            current_exe,
            Some(OsStr::new("/usr/bin:/usr/local/bin")),
            |candidate| candidate == expected,
        )
        .expect("UI binary in PATH should be found");

        assert_eq!(command.program, expected);
    }

    #[test]
    fn ui_open_command_returns_none_when_binary_is_missing() {
        let command = ui_open_command(
            Path::new("/opt/draftback/draftback-daemon"),
            Some(OsStr::new("/usr/bin")),
            |_| false,
        );

        assert!(command.is_none());
    }

    #[test]
    fn ui_open_command_opens_drafts_tab() {
        let command = ui_open_command(Path::new("/opt/draftback/draftback-daemon"), None, |_| true)
            .expect("sibling UI binary should be found");

        assert_eq!(command.args, ["--tab", "drafts"]);
    }
}
