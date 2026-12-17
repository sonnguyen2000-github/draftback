//! C-ABI FFI bridge exposing `draftback-core` and `draftback-macos` to native UI shells (SwiftUI).

use std::ffi::{CStr, CString, c_char};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use draftback_core::{
    DecodeMode, DraftRecord, DraftStore, FallbackDecoderPreference, PruneStats, StorageSettings,
    decode_fallback, default_settings_path, load_settings, save_settings,
};
use serde::Serialize;

#[cfg(target_os = "macos")]
use std::time::Instant;

#[cfg(target_os = "macos")]
use draftback_core::{
    AppContext, CaptureError, CaptureEvent, DEFAULT_MAX_SNAPSHOT_BYTES, DraftDebouncer, KeyInput,
    KeystrokeBuffer, NewDraft, PlatformCapture, PrivacyConfig, rescue_fast_submit_keys,
};
#[cfg(target_os = "macos")]
use draftback_macos::CaptureStep;

#[derive(Debug, Clone, Serialize)]
struct StatusDto {
    accessibility: bool,
    input_monitoring: bool,
    store_ready: bool,
    store_error: Option<String>,
    paused: bool,
    shortcut: String,
}

#[derive(Debug, Clone, Serialize)]
struct DraftItemDto {
    id: i64,
    app_name: String,
    bundle_id: Option<String>,
    window_title: Option<String>,
    source: String,
    text: String,
    raw_text: String,
    input_source_id: Option<String>,
    updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
struct StorageStatsDto {
    draft_count: usize,
    total_text_bytes: usize,
    db_file_bytes: u64,
    settings: StorageSettings,
}

pub struct DraftbackEngine {
    store: Arc<Mutex<Option<DraftStore>>>,
    store_error: Option<String>,
    paused: Arc<AtomicBool>,
    ignore_option_shortcuts: Arc<AtomicBool>,
    current_input_source: Arc<Mutex<Option<String>>>,
    fallback_decoder: Arc<Mutex<FallbackDecoderPreference>>,
    settings: Mutex<StorageSettings>,
    revision: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for DraftbackEngine {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn parse_decode_mode(mode: &str) -> DecodeMode {
    DecodeMode::parse(mode)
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

fn to_c_string(s: String) -> *mut c_char {
    CString::new(s)
        .unwrap_or_else(|_| CString::new("{}").expect("static valid CString"))
        .into_raw()
}

fn to_json_c_string<T: Serialize>(value: &T) -> *mut c_char {
    let json = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    to_c_string(json)
}

fn cstr_to_str<'a>(ptr: *const c_char) -> &'a str {
    if ptr.is_null() {
        return "";
    }
    unsafe { CStr::from_ptr(ptr) }.to_str().unwrap_or("")
}

#[cfg(target_os = "macos")]
fn wait_for_next_poll(
    tap: Option<&draftback_macos::KeystrokeTapHandle>,
    idle_ms: u64,
    active: bool,
) -> Vec<draftback_macos::HardwareKeyEvent> {
    let max_wait = Duration::from_millis(if active {
        50
    } else if idle_ms < 3_000 {
        200
    } else {
        500
    });
    let min_coalesce = Duration::from_millis(35);

    let Some(tap) = tap else {
        std::thread::sleep(max_wait);
        return Vec::new();
    };

    let start = Instant::now();
    let mut keys = tap.recv_batch_timeout(max_wait);
    if keys.is_empty() || keys.iter().any(|ev| ev.key == KeyInput::Enter) {
        return keys;
    }

    while start.elapsed() < min_coalesce {
        let remaining = min_coalesce.saturating_sub(start.elapsed());
        let more = tap.recv_batch_timeout(remaining);
        if more.is_empty() {
            break;
        }
        let has_enter = more.iter().any(|ev| ev.key == KeyInput::Enter);
        keys.extend(more);
        if has_enter {
            break;
        }
    }
    keys
}

#[cfg(target_os = "macos")]
fn persist_event(
    store: &Arc<Mutex<Option<DraftStore>>>,
    revision: &Arc<AtomicU64>,
    current_input_source: &Arc<Mutex<Option<String>>>,
    fallback_decoder: &Arc<Mutex<FallbackDecoderPreference>>,
    source: &str,
    event: &CaptureEvent,
) {
    let CaptureEvent::TextSnapshot {
        context,
        text,
        timestamp_ms,
    } = event
    else {
        return;
    };

    let (decoded_text, input_source_id) = if source == "fallback" {
        let input_src = current_input_source
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let pref = fallback_decoder
            .lock()
            .map(|g| *g)
            .unwrap_or_default();
        let decoded = decode_fallback(text, pref.to_decode_mode(), input_src.as_deref());
        (decoded, input_src)
    } else {
        (text.clone(), None)
    };

    if let Ok(mut guard) = store.lock()
        && let Some(s) = guard.as_mut()
        && s.save_draft(NewDraft {
            context: context.clone(),
            source: source.to_string(),
            raw_text: text.clone(),
            decoded_text,
            input_source_id,
            timestamp_ms: *timestamp_ms,
        })
        .is_ok()
    {
        revision.fetch_add(1, Ordering::Release);
    }
}

#[cfg(target_os = "macos")]
fn spawn_capture_loop(
    store: Arc<Mutex<Option<DraftStore>>>,
    paused: Arc<AtomicBool>,
    ignore_option_shortcuts: Arc<AtomicBool>,
    current_input_source: Arc<Mutex<Option<String>>>,
    fallback_decoder: Arc<Mutex<FallbackDecoderPreference>>,
    revision: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("draftback-ffi-capture".to_string())
        .spawn(move || {
            let persist = |source: &str, event: &CaptureEvent| {
                persist_event(
                    &store,
                    &revision,
                    &current_input_source,
                    &fallback_decoder,
                    source,
                    event,
                );
            };
            let capture = draftback_macos::MacOsCapture::new();
            let privacy = PrivacyConfig::default();
            let mut debouncer = DraftDebouncer::new(600);
            let mut keystroke_buffer = KeystrokeBuffer::new(600, DEFAULT_MAX_SNAPSHOT_BYTES);
            let tap_handle = capture.start_keystroke_tap(false).ok();
            let self_pid = std::process::id() as i32;
            let mut last_prune_ms = current_timestamp_ms();
            let mut pending_keys: Vec<draftback_macos::HardwareKeyEvent> = Vec::new();
            let mut last_fallback_ctx: Option<AppContext> = None;
            let mut last_activity_ms: u64 = 0;

            while !stop_flag.load(Ordering::Acquire) {
                let now_ms = current_timestamp_ms();
                if let Some(tap) = tap_handle.as_ref() {
                    tap.set_ignore_option_shortcuts(
                        ignore_option_shortcuts.load(Ordering::Acquire),
                    );
                    pending_keys.extend(tap.try_recv_all());
                }

                if paused.load(Ordering::Acquire) {
                    if let Some(flushed) = debouncer.flush_now(now_ms) {
                        persist("ax", &flushed);
                    }
                    if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                        persist("fallback", &flushed);
                    }
                    last_fallback_ctx = None;
                    pending_keys.clear();
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }

                match capture.poll_once(&privacy, self_pid) {
                    Ok(CaptureStep::SelfApp) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist("ax", &flushed);
                        }
                        if let Some(prev_ctx) = last_fallback_ctx.take() {
                            for ev in pending_keys.drain(..) {
                                if let Some(flushed) = keystroke_buffer.push_key(
                                    prev_ctx.clone(),
                                    ev.key,
                                    ev.timestamp_ms,
                                ) {
                                    persist("fallback", &flushed);
                                }
                            }
                        } else {
                            pending_keys.clear();
                        }
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist("fallback", &flushed);
                        }
                        std::thread::sleep(Duration::from_millis(150));
                        continue;
                    }
                    Ok(CaptureStep::Blocked) => {
                        last_fallback_ctx = None;
                        pending_keys.clear();
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist("ax", &flushed);
                        }
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist("fallback", &flushed);
                        }
                    }
                    Ok(CaptureStep::None) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist("ax", &flushed);
                        }
                        if let Some(prev_ctx) = last_fallback_ctx.take() {
                            for ev in pending_keys.drain(..) {
                                if let Some(flushed) = keystroke_buffer.push_key(
                                    prev_ctx.clone(),
                                    ev.key,
                                    ev.timestamp_ms,
                                ) {
                                    persist("fallback", &flushed);
                                }
                            }
                        } else {
                            pending_keys.clear();
                        }
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist("fallback", &flushed);
                        }
                    }
                    Ok(CaptureStep::Snapshot(CaptureEvent::TextSnapshot { context, text, .. })) => {
                        if let Some(prev_ctx) = last_fallback_ctx.take() {
                            for ev in pending_keys.drain(..) {
                                if let Some(flushed) = keystroke_buffer.push_key(
                                    prev_ctx.clone(),
                                    ev.key,
                                    ev.timestamp_ms,
                                ) {
                                    persist("fallback", &flushed);
                                }
                            }
                            if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                                persist("fallback", &flushed);
                            }
                        } else if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist("fallback", &flushed);
                        }

                        let ax_flushed = debouncer.observe(context.clone(), text.clone(), now_ms);
                        if let Some(flushed) = ax_flushed {
                            persist("ax", &flushed);
                            last_activity_ms = now_ms;
                            pending_keys.clear();
                        } else if debouncer.is_dirty() {
                            last_activity_ms = now_ms;
                            pending_keys.clear();
                        } else if !pending_keys.is_empty() {
                            let keys: Vec<KeyInput> =
                                pending_keys.drain(..).map(|e| e.key).collect();
                            if let Some(rescued) = rescue_fast_submit_keys(context, &keys, now_ms) {
                                if let CaptureEvent::TextSnapshot {
                                    text: ref rescued_text,
                                    ..
                                } = rescued
                                    && rescued_text.trim() != text.trim()
                                {
                                    persist("fallback", &rescued);
                                }
                                last_activity_ms = now_ms;
                            }
                        }
                    }
                    Ok(CaptureStep::Snapshot(_)) => {}
                    Ok(CaptureStep::FallbackContext(ctx)) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist("ax", &flushed);
                        }
                        if let Some(flushed) = keystroke_buffer.flush_if_app_changed(&ctx, now_ms) {
                            persist("fallback", &flushed);
                        }
                        last_fallback_ctx = Some(ctx.clone());
                        if !pending_keys.is_empty() {
                            last_activity_ms = now_ms;
                        }
                        for ev in pending_keys.drain(..) {
                            if let Some(flushed) =
                                keystroke_buffer.push_key(ctx.clone(), ev.key, ev.timestamp_ms)
                            {
                                persist("fallback", &flushed);
                            }
                        }
                    }
                    Err(CaptureError::PermissionDenied) => {
                        pending_keys.clear();
                        std::thread::sleep(Duration::from_millis(500));
                        continue;
                    }
                    Err(_) => {}
                }

                let flush_now_ms = current_timestamp_ms();
                if let Some(flushed) = debouncer.flush_due(flush_now_ms) {
                    persist("ax", &flushed);
                }
                if let Some(flushed) = keystroke_buffer.flush_due(flush_now_ms) {
                    persist("fallback", &flushed);
                }

                if flush_now_ms.saturating_sub(last_prune_ms) >= 60_000 {
                    if let Ok(mut guard) = store.lock()
                        && let Some(s) = guard.as_mut()
                    {
                        let _ = s.prune(flush_now_ms);
                    }
                    last_prune_ms = flush_now_ms;
                }

                let idle_ms = flush_now_ms.saturating_sub(last_activity_ms);
                let active = debouncer.is_dirty() || idle_ms < 1000;
                pending_keys = wait_for_next_poll(tap_handle.as_ref(), idle_ms, active);
            }
        })
        .ok()
}

fn build_storage_stats_dto(engine: &DraftbackEngine) -> StorageStatsDto {
    let settings = engine.settings.lock().map(|g| *g).unwrap_or_default();
    let db_stats = engine
        .store
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().and_then(|s| s.stats().ok()))
        .unwrap_or_default();

    StorageStatsDto {
        draft_count: db_stats.draft_count,
        total_text_bytes: db_stats.total_text_bytes,
        db_file_bytes: db_stats.db_file_bytes,
        settings,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_engine_new() -> *mut DraftbackEngine {
    let initial_settings = default_settings_path()
        .map(|p| load_settings(&p))
        .unwrap_or_default();

    let (store_opt, store_error) =
        match DraftStore::open_default(initial_settings.to_retention_config()) {
            Ok(mut s) => {
                let _ = s.set_sqlite_cache_kb(initial_settings.sqlite_cache_kb());
                let _ = s.prune(current_timestamp_ms());
                (Some(s), None)
            }
            Err(err) => (None, Some(err.to_string())),
        };

    let store = Arc::new(Mutex::new(store_opt));
    let paused = Arc::new(AtomicBool::new(false));
    let ignore_option_shortcuts =
        Arc::new(AtomicBool::new(initial_settings.ignore_option_shortcuts));
    let current_input_source = Arc::new(Mutex::new(None));
    let fallback_decoder = Arc::new(Mutex::new(initial_settings.fallback_decoder));
    let revision = Arc::new(AtomicU64::new(1));
    let stop_flag = Arc::new(AtomicBool::new(false));

    #[cfg(target_os = "macos")]
    let worker = spawn_capture_loop(
        Arc::clone(&store),
        Arc::clone(&paused),
        Arc::clone(&ignore_option_shortcuts),
        Arc::clone(&current_input_source),
        Arc::clone(&fallback_decoder),
        Arc::clone(&revision),
        Arc::clone(&stop_flag),
    );
    #[cfg(not(target_os = "macos"))]
    let worker = None;

    Box::into_raw(Box::new(DraftbackEngine {
        store,
        store_error,
        paused,
        ignore_option_shortcuts,
        current_input_source,
        fallback_decoder,
        settings: Mutex::new(initial_settings),
        revision,
        stop_flag,
        worker,
    }))
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_engine_free(engine: *mut DraftbackEngine) {
    if !engine.is_null() {
        unsafe {
            drop(Box::from_raw(engine));
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            drop(CString::from_raw(ptr));
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_poll_revision(engine: *const DraftbackEngine) -> u64 {
    if engine.is_null() {
        return 0;
    }
    let eng = unsafe { &*engine };
    eng.revision.load(Ordering::Acquire)
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_get_status_json(engine: *const DraftbackEngine) -> *mut c_char {
    if engine.is_null() {
        return ptr::null_mut();
    }
    let eng = unsafe { &*engine };
    let store_ready = eng
        .store
        .lock()
        .map(|g| g.is_some())
        .unwrap_or(false);
    let paused = eng.paused.load(Ordering::Acquire);

    #[cfg(target_os = "macos")]
    let (accessibility, input_monitoring) = {
        let status = draftback_macos::MacOsCapture::new().permission_status();
        (status.accessibility, status.input_monitoring)
    };
    #[cfg(not(target_os = "macos"))]
    let (accessibility, input_monitoring) = (false, false);

    to_json_c_string(&StatusDto {
        accessibility,
        input_monitoring,
        store_ready,
        store_error: eng.store_error.clone(),
        paused,
        shortcut: if cfg!(target_os = "macos") {
            "Cmd+Shift+D".to_string()
        } else {
            "Ctrl+Shift+D".to_string()
        },
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_search_drafts_json(
    engine: *const DraftbackEngine,
    query: *const c_char,
    mode: *const c_char,
    limit: usize,
) -> *mut c_char {
    if engine.is_null() {
        return to_c_string("[]".to_string());
    }
    let eng = unsafe { &*engine };
    let q = cstr_to_str(query);
    let decode_mode = parse_decode_mode(cstr_to_str(mode));
    let max_items = limit.clamp(1, 200);

    let rows = match eng.store.lock() {
        Ok(guard) => match guard.as_ref() {
            Some(store) => {
                let res = if q.trim().is_empty() {
                    store.recent(max_items)
                } else {
                    store.search(q, max_items)
                };
                res.unwrap_or_default()
            }
            None => Vec::new(),
        },
        Err(_) => Vec::new(),
    };

    let default_pref = eng
        .fallback_decoder
        .lock()
        .map(|g| *g)
        .unwrap_or_default();
    let items: Vec<DraftItemDto> = rows
        .into_iter()
        .map(|row| record_to_dto(row, decode_mode, default_pref))
        .collect();
    to_json_c_string(&items)
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_get_storage_stats_json(engine: *const DraftbackEngine) -> *mut c_char {
    if engine.is_null() {
        return ptr::null_mut();
    }
    let eng = unsafe { &*engine };
    to_json_c_string(&build_storage_stats_dto(eng))
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_trim_memory(engine: *const DraftbackEngine) {
    if engine.is_null() {
        return;
    }
    let eng = unsafe { &*engine };
    if let Ok(guard) = eng.store.lock()
        && let Some(s) = guard.as_ref()
    {
        s.trim_memory();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_update_settings_json(
    engine: *const DraftbackEngine,
    settings_json: *const c_char,
) -> *mut c_char {
    if engine.is_null() {
        return ptr::null_mut();
    }
    let eng = unsafe { &*engine };
    let parsed: StorageSettings =
        serde_json::from_str(cstr_to_str(settings_json)).unwrap_or_default();
    let clean = parsed.sanitized();

    if let Ok(path) = default_settings_path() {
        let _ = save_settings(&path, &clean);
    }
    if let Ok(mut guard) = eng.settings.lock() {
        *guard = clean;
    }
    if let Ok(mut guard) = eng.fallback_decoder.lock() {
        *guard = clean.fallback_decoder;
    }
    eng.ignore_option_shortcuts
        .store(clean.ignore_option_shortcuts, Ordering::Release);

    if let Ok(mut store_guard) = eng.store.lock()
        && let Some(store) = store_guard.as_mut()
    {
        store.set_retention(clean.to_retention_config());
        let _ = store.set_sqlite_cache_kb(clean.sqlite_cache_kb());
        let _ = store.prune(current_timestamp_ms());
    }

    eng.revision.fetch_add(1, Ordering::Release);
    to_json_c_string(&build_storage_stats_dto(eng))
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_toggle_pause(engine: *const DraftbackEngine) -> bool {
    if engine.is_null() {
        return false;
    }
    let eng = unsafe { &*engine };
    let next = !eng.paused.load(Ordering::Acquire);
    eng.paused.store(next, Ordering::Release);
    eng.revision.fetch_add(1, Ordering::Release);
    next
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_prune_now_json(engine: *const DraftbackEngine) -> *mut c_char {
    if engine.is_null() {
        return to_json_c_string(&PruneStats::default());
    }
    let eng = unsafe { &*engine };
    let stats = eng
        .store
        .lock()
        .ok()
        .and_then(|mut guard| {
            guard
                .as_mut()
                .and_then(|s| s.prune(current_timestamp_ms()).ok())
        })
        .unwrap_or_default();
    eng.revision.fetch_add(1, Ordering::Release);
    to_json_c_string(&stats)
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_clear_all(engine: *const DraftbackEngine) -> usize {
    if engine.is_null() {
        return 0;
    }
    let eng = unsafe { &*engine };
    let deleted = eng
        .store
        .lock()
        .ok()
        .and_then(|mut guard| guard.as_mut().and_then(|s| s.clear_all().ok()))
        .unwrap_or(0);
    eng.revision.fetch_add(1, Ordering::Release);
    deleted
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_request_accessibility() -> bool {
    #[cfg(target_os = "macos")]
    {
        draftback_macos::MacOsCapture::new().request_accessibility_permission()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn draftback_set_input_source(
    engine: *const DraftbackEngine,
    input_source_id: *const c_char,
) {
    if engine.is_null() {
        return;
    }
    let eng = unsafe { &*engine };
    let val = if input_source_id.is_null() {
        None
    } else {
        let s = cstr_to_str(input_source_id).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    };
    if let Ok(mut guard) = eng.current_input_source.lock() {
        *guard = val;
    }
}
