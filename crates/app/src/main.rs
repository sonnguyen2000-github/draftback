#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use draftback_core::{
    DecodeMode, DraftRecord, DraftStore, PruneStats, StorageSettings, decode_vietnamese,
    default_settings_path, load_settings, save_settings,
};
use serde::Serialize;
use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItem, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, State, Wry};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

const TRAY_ID: &str = "draftback-tray";

#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use draftback_core::{
    AppContext, CaptureError, CaptureEvent, DEFAULT_MAX_SNAPSHOT_BYTES, DraftDebouncer, KeyInput,
    KeystrokeBuffer, NewDraft, PlatformCapture, PrivacyConfig, rescue_fast_submit_keys,
};
#[cfg(target_os = "macos")]
use draftback_macos::CaptureStep;

#[derive(Debug, Clone, Serialize)]
struct AppStatusDto {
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
    updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
struct StorageStatsDto {
    draft_count: usize,
    total_text_bytes: usize,
    db_file_bytes: u64,
    icon_cache_entries: usize,
    icon_cache_bytes: usize,
    settings: StorageSettings,
}

#[derive(Debug, Clone, Serialize)]
struct AboutInfoDto {
    name: String,
    version: String,
    year: u16,
    developer: String,
    license: String,
    repo_url: String,
    os_info: String,
}

#[derive(Debug, Clone)]
struct BoundedIconCache {
    entries: HashMap<String, Option<String>>,
    order: VecDeque<String>,
    total_bytes: usize,
    max_bytes: usize,
    max_entries: usize,
}

impl BoundedIconCache {
    fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            total_bytes: 0,
            max_bytes,
            max_entries: max_entries.max(1),
        }
    }

    fn get(&self, key: &str) -> Option<&Option<String>> {
        self.entries.get(key)
    }

    fn insert(&mut self, key: String, value: Option<String>) {
        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self
                .total_bytes
                .saturating_sub(old.as_ref().map_or(0, String::len));
            self.order.retain(|k| k != &key);
        }
        let added = value.as_ref().map_or(0, String::len);
        self.total_bytes = self.total_bytes.saturating_add(added);
        self.entries.insert(key.clone(), value);
        self.order.push_back(key);
        self.evict_excess();
    }

    fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;
        self.evict_excess();
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
    }

    fn stats(&self) -> (usize, usize) {
        (self.entries.len(), self.total_bytes)
    }

    fn evict_excess(&mut self) {
        while (self.total_bytes > self.max_bytes || self.entries.len() > self.max_entries)
            && !self.order.is_empty()
        {
            if let Some(oldest_key) = self.order.pop_front()
                && let Some(removed) = self.entries.remove(&oldest_key)
            {
                self.total_bytes = self
                    .total_bytes
                    .saturating_sub(removed.as_ref().map_or(0, String::len));
            }
        }
    }
}

struct AppState {
    store: Arc<Mutex<Option<DraftStore>>>,
    store_error: Option<String>,
    paused: Arc<AtomicBool>,
    ignore_option_shortcuts: Arc<AtomicBool>,
    icon_cache: Mutex<BoundedIconCache>,
    settings: Mutex<StorageSettings>,
    pause_menu_item: Mutex<Option<MenuItem<Wry>>>,
}

fn tray_pause_label(paused: bool) -> &'static str {
    if paused {
        "🟡 Paused — Resume Capture"
    } else {
        "🟢 Active — Pause Capture"
    }
}

fn tray_tooltip(paused: bool) -> &'static str {
    if paused {
        "draftback — Paused"
    } else {
        "draftback — Active"
    }
}

const TRAY_ACTIVE_PNG: &[u8] = include_bytes!("../icons/tray-active.png");
const TRAY_PAUSED_PNG: &[u8] = include_bytes!("../icons/tray-paused.png");

fn build_tray_icon(paused: bool) -> Image<'static> {
    let bytes = if paused {
        TRAY_PAUSED_PNG
    } else {
        TRAY_ACTIVE_PNG
    };
    Image::from_bytes(bytes).expect("embedded tray PNG should be valid")
}

fn sync_tray_status(app: &tauri::AppHandle, paused: bool) {
    let state = app.state::<AppState>();
    if let Ok(guard) = state.pause_menu_item.lock()
        && let Some(item) = guard.as_ref()
    {
        let _ = item.set_text(tray_pause_label(paused));
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_icon_templated(Some(build_tray_icon(paused)));
        let _ = tray.set_tooltip(Some(tray_tooltip(paused)));
    }
}

fn default_shortcut_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Cmd+Shift+D"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Ctrl+Shift+D"
    }
}

fn parse_decode_mode(mode: &str) -> DecodeMode {
    match mode.trim().to_ascii_lowercase().as_str() {
        "raw" => DecodeMode::Raw,
        "vni" => DecodeMode::Vni,
        _ => DecodeMode::Telex,
    }
}

fn record_to_dto(row: DraftRecord, mode: DecodeMode) -> DraftItemDto {
    let text = if row.source == "fallback" {
        decode_vietnamese(&row.raw_text, mode)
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
        updated_at_ms: row.updated_at_ms,
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn resolve_icon_data_url(
    cache: &Mutex<BoundedIconCache>,
    bundle_id: Option<&str>,
) -> Option<String> {
    let id = bundle_id?;
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(id)
    {
        return cached.clone();
    }

    #[cfg(target_os = "macos")]
    let computed = draftback_macos::app_icon_png_bytes(id)
        .map(|png| format!("data:image/png;base64,{}", encode_base64(&png)));
    #[cfg(not(target_os = "macos"))]
    let computed: Option<String> = None;

    if let Ok(mut guard) = cache.lock() {
        guard.insert(id.to_string(), computed.clone());
    }
    computed
}

#[tauri::command]
fn get_status(state: State<'_, AppState>) -> AppStatusDto {
    let store_ready = state
        .store
        .lock()
        .map(|guard| guard.is_some())
        .unwrap_or(false);
    let paused = state.paused.load(Ordering::Acquire);

    #[cfg(target_os = "macos")]
    let (accessibility, input_monitoring) = {
        let cap = draftback_macos::MacOsCapture::new();
        let status = cap.permission_status();
        (status.accessibility, status.input_monitoring)
    };
    #[cfg(not(target_os = "macos"))]
    let (accessibility, input_monitoring) = (false, false);

    AppStatusDto {
        accessibility,
        input_monitoring,
        store_ready,
        store_error: state.store_error.clone(),
        paused,
        shortcut: default_shortcut_label().to_string(),
    }
}

#[tauri::command]
fn request_accessibility_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        draftback_macos::MacOsCapture::new().request_accessibility_permission()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[tauri::command]
fn search_drafts(
    state: State<'_, AppState>,
    query: String,
    mode: String,
    limit: Option<usize>,
) -> Result<Vec<DraftItemDto>, String> {
    let decode_mode = parse_decode_mode(&mode);
    let max_items = limit.unwrap_or(50).clamp(1, 200);

    let rows = {
        let guard = state
            .store
            .lock()
            .map_err(|_| "draft store lock poisoned".to_string())?;
        let Some(store) = guard.as_ref() else {
            return Ok(Vec::new());
        };

        if query.trim().is_empty() {
            store.recent(max_items)
        } else {
            store.search(&query, max_items)
        }
        .map_err(|err| err.to_string())?
    };

    Ok(rows
        .into_iter()
        .map(|row| record_to_dto(row, decode_mode))
        .collect())
}

#[tauri::command]
fn get_app_icon(state: State<'_, AppState>, bundle_id: String) -> Option<String> {
    resolve_icon_data_url(&state.icon_cache, Some(&bundle_id))
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> StorageSettings {
    state.settings.lock().map(|g| *g).unwrap_or_default()
}

fn build_storage_stats_dto(state: &AppState) -> Result<StorageStatsDto, String> {
    let settings = state.settings.lock().map(|g| *g).unwrap_or_default();
    let (icon_cache_entries, icon_cache_bytes) =
        state.icon_cache.lock().map(|g| g.stats()).unwrap_or((0, 0));

    let db_stats = {
        let guard = state
            .store
            .lock()
            .map_err(|_| "draft store lock poisoned".to_string())?;
        if let Some(store) = guard.as_ref() {
            store.stats().map_err(|e| e.to_string())?
        } else {
            Default::default()
        }
    };

    Ok(StorageStatsDto {
        draft_count: db_stats.draft_count,
        total_text_bytes: db_stats.total_text_bytes,
        db_file_bytes: db_stats.db_file_bytes,
        icon_cache_entries,
        icon_cache_bytes,
        settings,
    })
}

#[tauri::command]
fn get_storage_stats(state: State<'_, AppState>) -> Result<StorageStatsDto, String> {
    build_storage_stats_dto(&state)
}

#[cfg(target_os = "macos")]
const APP_ICON_PNG: &[u8] = include_bytes!("../icons/128x128@2x.png");

#[cfg(target_os = "macos")]
fn apply_dock_policy(app: &tauri::AppHandle, show_dock_icon: bool) {
    let policy = if show_dock_icon {
        tauri::ActivationPolicy::Regular
    } else {
        tauri::ActivationPolicy::Accessory
    };
    let _ = app.set_activation_policy(policy);
    if show_dock_icon {
        draftback_macos::set_app_dock_icon(APP_ICON_PNG);
    }
}

#[tauri::command]
fn update_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    settings: StorageSettings,
) -> Result<StorageStatsDto, String> {
    let clean = settings.sanitized();
    let settings_path = default_settings_path().map_err(|e| e.to_string())?;
    save_settings(&settings_path, &clean).map_err(|e| e.to_string())?;

    if let Ok(mut guard) = state.settings.lock() {
        *guard = clean;
    }
    #[cfg(target_os = "macos")]
    apply_dock_policy(&app, clean.show_dock_icon);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
    state
        .ignore_option_shortcuts
        .store(clean.ignore_option_shortcuts, Ordering::Release);
    if let Ok(mut cache) = state.icon_cache.lock() {
        cache.set_max_bytes(clean.icon_cache_max_bytes());
    }
    {
        let mut store_guard = state
            .store
            .lock()
            .map_err(|_| "draft store lock poisoned".to_string())?;
        if let Some(store) = store_guard.as_mut() {
            store.set_retention(clean.to_retention_config());
            store
                .set_sqlite_cache_kb(clean.sqlite_cache_kb())
                .map_err(|e| e.to_string())?;
            store
                .prune(current_timestamp_ms())
                .map_err(|e| e.to_string())?;
        }
    }

    build_storage_stats_dto(&state)
}

#[tauri::command]
fn prune_now(state: State<'_, AppState>) -> Result<PruneStats, String> {
    let mut store_guard = state
        .store
        .lock()
        .map_err(|_| "draft store lock poisoned".to_string())?;
    let Some(store) = store_guard.as_mut() else {
        return Ok(PruneStats::default());
    };
    store
        .prune(current_timestamp_ms())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_all_drafts(state: State<'_, AppState>) -> Result<usize, String> {
    if let Ok(mut cache) = state.icon_cache.lock() {
        cache.clear();
    }
    let mut store_guard = state
        .store
        .lock()
        .map_err(|_| "draft store lock poisoned".to_string())?;
    let Some(store) = store_guard.as_mut() else {
        return Ok(0);
    };
    store.clear_all().map_err(|e| e.to_string())
}

#[tauri::command]
fn toggle_pause(app: tauri::AppHandle, state: State<'_, AppState>) -> bool {
    let prev = state.paused.load(Ordering::Acquire);
    let next = !prev;
    state.paused.store(next, Ordering::Release);
    sync_tray_status(&app, next);
    next
}

#[tauri::command]
fn copy_to_clipboard(text: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let mut child = Command::new("pbcopy")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to launch pbcopy: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("failed to write to pbcopy: {e}"))?;
        }
        let status = child
            .wait()
            .map_err(|e| format!("pbcopy wait failed: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("pbcopy exited with {status}"))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = text;
        Err("clipboard copy is only implemented on macOS".to_string())
    }
}

#[tauri::command]
fn hide_window(window: tauri::Window) {
    let _ = window.close();
}

#[tauri::command]
fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}

const REPO_URL: &str = "https://github.com/sonnguyen2000-github/draftback";

fn is_allowed_external_url(url: &str) -> bool {
    url == REPO_URL
        || url
            .strip_prefix(REPO_URL)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[tauri::command]
fn get_about_info() -> AboutInfoDto {
    AboutInfoDto {
        name: "draftback".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        year: 2026,
        developer: "sonnh (@sonnguyen2000-github)".to_string(),
        license: "MIT".to_string(),
        repo_url: REPO_URL.to_string(),
        os_info: format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
    }
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    if !is_allowed_external_url(&url) {
        return Err("unsupported external URL".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|e| format!("failed to open URL: {e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("opening external URLs is only implemented on macOS".to_string())
    }
}

fn open_main_window(app: &tauri::AppHandle, tab: &str) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_focus();
        if tab != "drafts" {
            let _ = app.emit("draftback://open-tab", tab);
        }
        return;
    }

    let url = if tab == "drafts" {
        "index.html".to_string()
    } else {
        format!("index.html?tab={tab}")
    };

    if let Ok(win) =
        tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App(url.into()))
            .title("draftback")
            .inner_size(740.0, 520.0)
            .center()
            .always_on_top(true)
            .resizable(true)
            .focused(true)
            .build()
    {
        let _ = win.set_focus();
    }
}

fn toggle_main_window(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.close();
        return;
    }
    open_main_window(app, "drafts");
}

#[cfg(target_os = "macos")]
fn wait_for_next_poll(
    tap: Option<&draftback_macos::KeystrokeTapHandle>,
    active: bool,
) -> Vec<draftback_macos::HardwareKeyEvent> {
    let max_wait = Duration::from_millis(if active { 40 } else { 150 });
    let min_coalesce = Duration::from_millis(35);

    let Some(tap) = tap else {
        std::thread::sleep(max_wait);
        return Vec::new();
    };

    let start = Instant::now();
    let mut keys = tap.recv_batch_timeout(max_wait);
    if keys.is_empty() {
        return keys;
    }
    if keys.iter().any(|ev| ev.key == KeyInput::Enter) {
        return keys;
    }

    // Coalesce burst typing briefly (~35ms) without delaying Enter submits.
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
fn spawn_capture_loop(
    store: Arc<Mutex<Option<DraftStore>>>,
    paused: Arc<AtomicBool>,
    ignore_option_shortcuts: Arc<AtomicBool>,
    app_handle: tauri::AppHandle,
) {
    std::thread::Builder::new()
        .name("draftback-capture-daemon".to_string())
        .spawn(move || {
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

            loop {
                let now_ms = current_timestamp_ms();
                if let Some(tap) = tap_handle.as_ref() {
                    tap.set_ignore_option_shortcuts(
                        ignore_option_shortcuts.load(Ordering::Acquire),
                    );
                    pending_keys.extend(tap.try_recv_all());
                }

                if paused.load(Ordering::Acquire) {
                    if let Some(flushed) = debouncer.flush_now(now_ms) {
                        persist_event(&store, &app_handle, "ax", &flushed);
                    }
                    if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                        persist_event(&store, &app_handle, "fallback", &flushed);
                    }
                    last_fallback_ctx = None;
                    pending_keys.clear();
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }

                match capture.poll_once(&privacy, self_pid) {
                    Ok(CaptureStep::SelfApp) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist_event(&store, &app_handle, "ax", &flushed);
                        }
                        if let Some(prev_ctx) = last_fallback_ctx.take() {
                            for ev in pending_keys.drain(..) {
                                if let Some(flushed) = keystroke_buffer.push_key(
                                    prev_ctx.clone(),
                                    ev.key,
                                    ev.timestamp_ms,
                                ) {
                                    persist_event(&store, &app_handle, "fallback", &flushed);
                                }
                            }
                        } else {
                            pending_keys.clear();
                        }
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist_event(&store, &app_handle, "fallback", &flushed);
                        }
                        std::thread::sleep(Duration::from_millis(150));
                        continue;
                    }
                    Ok(CaptureStep::Blocked) => {
                        // Privacy invariant: discard any buffered/queued fallback keys immediately.
                        last_fallback_ctx = None;
                        pending_keys.clear();
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist_event(&store, &app_handle, "ax", &flushed);
                        }
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist_event(&store, &app_handle, "fallback", &flushed);
                        }
                    }
                    Ok(CaptureStep::None) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist_event(&store, &app_handle, "ax", &flushed);
                        }
                        if let Some(prev_ctx) = last_fallback_ctx.take() {
                            for ev in pending_keys.drain(..) {
                                if let Some(flushed) = keystroke_buffer.push_key(
                                    prev_ctx.clone(),
                                    ev.key,
                                    ev.timestamp_ms,
                                ) {
                                    persist_event(&store, &app_handle, "fallback", &flushed);
                                }
                            }
                        } else {
                            pending_keys.clear();
                        }
                        if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist_event(&store, &app_handle, "fallback", &flushed);
                        }
                    }
                    Ok(CaptureStep::Snapshot(CaptureEvent::TextSnapshot {
                        context, text, ..
                    })) => {
                        if let Some(prev_ctx) = last_fallback_ctx.take() {
                            for ev in pending_keys.drain(..) {
                                if let Some(flushed) = keystroke_buffer.push_key(
                                    prev_ctx.clone(),
                                    ev.key,
                                    ev.timestamp_ms,
                                ) {
                                    persist_event(&store, &app_handle, "fallback", &flushed);
                                }
                            }
                            if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                                persist_event(&store, &app_handle, "fallback", &flushed);
                            }
                        } else if let Some(flushed) = keystroke_buffer.flush_now(now_ms) {
                            persist_event(&store, &app_handle, "fallback", &flushed);
                        }

                        let ax_flushed = debouncer.observe(context.clone(), text.clone(), now_ms);
                        if let Some(flushed) = ax_flushed {
                            persist_event(&store, &app_handle, "ax", &flushed);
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
                                    persist_event(&store, &app_handle, "fallback", &rescued);
                                }
                                last_activity_ms = now_ms;
                            }
                        }
                    }
                    Ok(CaptureStep::Snapshot(_)) => {}
                    Ok(CaptureStep::FallbackContext(ctx)) => {
                        if let Some(flushed) = debouncer.flush_now(now_ms) {
                            persist_event(&store, &app_handle, "ax", &flushed);
                        }
                        if let Some(flushed) = keystroke_buffer.flush_if_app_changed(&ctx, now_ms) {
                            persist_event(&store, &app_handle, "fallback", &flushed);
                        }
                        last_fallback_ctx = Some(ctx.clone());
                        if !pending_keys.is_empty() {
                            last_activity_ms = now_ms;
                        }
                        for ev in pending_keys.drain(..) {
                            if let Some(flushed) =
                                keystroke_buffer.push_key(ctx.clone(), ev.key, ev.timestamp_ms)
                            {
                                persist_event(&store, &app_handle, "fallback", &flushed);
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
                    persist_event(&store, &app_handle, "ax", &flushed);
                }
                if let Some(flushed) = keystroke_buffer.flush_due(flush_now_ms) {
                    persist_event(&store, &app_handle, "fallback", &flushed);
                }

                if flush_now_ms.saturating_sub(last_prune_ms) >= 60_000 {
                    if let Ok(mut guard) = store.lock()
                        && let Some(s) = guard.as_mut()
                    {
                        let _ = s.prune(flush_now_ms);
                    }
                    last_prune_ms = flush_now_ms;
                }

                let active =
                    debouncer.is_dirty() || flush_now_ms.saturating_sub(last_activity_ms) < 1000;
                pending_keys = wait_for_next_poll(tap_handle.as_ref(), active);
            }
        })
        .expect("failed to spawn capture daemon thread");
}

#[cfg(target_os = "macos")]
fn persist_event(
    store: &Arc<Mutex<Option<DraftStore>>>,
    app_handle: &tauri::AppHandle,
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

    let decoded_text = if source == "fallback" {
        decode_vietnamese(text, DecodeMode::Telex)
    } else {
        text.clone()
    };

    if let Ok(mut guard) = store.lock()
        && let Some(s) = guard.as_mut()
    {
        let _ = s.save_draft(NewDraft {
            context: context.clone(),
            source: source.to_string(),
            raw_text: text.clone(),
            decoded_text,
            input_source_id: None,
            timestamp_ms: *timestamp_ms,
        });
        if app_handle.get_webview_window("main").is_some() {
            let _ = app_handle.emit("draftback://draft-saved", ());
        }
    }
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn main() {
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
    let bg_store = Arc::clone(&store);
    let bg_paused = Arc::clone(&paused);
    let bg_ignore_option = Arc::clone(&ignore_option_shortcuts);

    #[cfg(target_os = "macos")]
    let shortcut = Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::KeyD);
    #[cfg(not(target_os = "macos"))]
    let shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyD);

    tauri::Builder::default()
        .manage(AppState {
            store,
            store_error,
            paused,
            ignore_option_shortcuts,
            icon_cache: Mutex::new(BoundedIconCache::new(
                initial_settings.icon_cache_max_bytes(),
                128,
            )),
            settings: Mutex::new(initial_settings),
            pause_menu_item: Mutex::new(None),
        })
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        toggle_main_window(app);
                    }
                })
                .build(),
        )
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            {
                draftback_macos::set_app_dock_icon(APP_ICON_PNG);
                apply_dock_policy(app.handle(), initial_settings.show_dock_icon);
            }

            let _ = app.global_shortcut().register(shortcut);

            let open_item =
                MenuItemBuilder::with_id("open", "Open Quick Search (Cmd+Shift+D)").build(app)?;
            let pause_item =
                MenuItemBuilder::with_id("toggle_pause", tray_pause_label(false)).build(app)?;
            let settings_item = MenuItemBuilder::with_id("settings", "Settings").build(app)?;
            let about_item = MenuItemBuilder::with_id("about", "About draftback").build(app)?;
            let quit_item = MenuItemBuilder::with_id("quit", "Quit draftback").build(app)?;
            if let Ok(mut guard) = app.state::<AppState>().pause_menu_item.lock() {
                *guard = Some(pause_item.clone());
            }
            let menu = MenuBuilder::new(app)
                .items(&[
                    &open_item,
                    &pause_item,
                    &settings_item,
                    &about_item,
                    &quit_item,
                ])
                .build()?;

            let _tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon_templated(build_tray_icon(false))
                .tooltip(tray_tooltip(false))
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => toggle_main_window(app),
                    "settings" => open_main_window(app, "settings"),
                    "about" => open_main_window(app, "about"),
                    "toggle_pause" => {
                        let state = app.state::<AppState>();
                        let next = !state.paused.load(Ordering::Acquire);
                        state.paused.store(next, Ordering::Release);
                        sync_tray_status(app, next);
                        let _ = app.emit("draftback://status-changed", ());
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_main_window(tray.app_handle());
                    }
                })
                .build(app)?;

            #[cfg(target_os = "macos")]
            spawn_capture_loop(bg_store, bg_paused, bg_ignore_option, app.handle().clone());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_about_info,
            open_external_url,
            request_accessibility_permission,
            search_drafts,
            get_app_icon,
            get_settings,
            update_settings,
            get_storage_stats,
            prune_now,
            clear_all_drafts,
            toggle_pause,
            copy_to_clipboard,
            hide_window,
            quit_app
        ])
        .build(tauri::generate_context!())
        .expect("error while building draftback application")
        .run(|app_handle, event| {
            #[cfg(not(target_os = "macos"))]
            let _ = app_handle;
            match event {
                tauri::RunEvent::ExitRequested { api, code, .. } if code.is_none() => {
                    api.prevent_exit();
                }
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Reopen { .. } => {
                    open_main_window(app_handle, "drafts");
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod tests {
    use super::{
        BoundedIconCache, build_tray_icon, encode_base64, is_allowed_external_url,
        parse_decode_mode, record_to_dto, tray_pause_label, tray_tooltip,
    };
    use draftback_core::{AppContext, DecodeMode, DraftRecord};

    #[test]
    fn validates_allowed_external_urls() {
        assert!(is_allowed_external_url(
            "https://github.com/sonnguyen2000-github/draftback"
        ));
        assert!(is_allowed_external_url(
            "https://github.com/sonnguyen2000-github/draftback/issues/new?title=bug"
        ));
        assert!(!is_allowed_external_url(
            "https://github.com/sonnguyen2000-github/draftback.evil.com"
        ));
        assert!(!is_allowed_external_url("file:///etc/passwd"));
    }

    #[test]
    fn tray_labels_reflect_active_and_paused_states() {
        assert!(tray_pause_label(false).contains("Active"));
        assert!(tray_pause_label(true).contains("Paused"));
        assert_ne!(tray_tooltip(false), tray_tooltip(true));
    }

    #[test]
    fn tray_template_icons_are_monochrome_and_distinct() {
        let active = build_tray_icon(false);
        let paused = build_tray_icon(true);
        assert_eq!((active.width(), active.height()), (44, 44));
        assert_eq!((paused.width(), paused.height()), (44, 44));
        assert_ne!(active.rgba(), paused.rgba());

        let mut active_visible = 0usize;
        for px in active.rgba().chunks_exact(4) {
            if px[3] > 0 {
                active_visible += 1;
                assert_eq!(px[0], 0);
                assert_eq!(px[1], 0);
                assert_eq!(px[2], 0);
            }
        }
        assert!(active_visible > 50);

        let mut paused_visible = 0usize;
        for px in paused.rgba().chunks_exact(4) {
            if px[3] > 0 {
                paused_visible += 1;
                assert_eq!(px[0], 0);
                assert_eq!(px[1], 0);
                assert_eq!(px[2], 0);
            }
        }
        assert!(paused_visible > 50);
    }

    #[test]
    fn bounded_icon_cache_evicts_when_over_budget() {
        let mut cache = BoundedIconCache::new(10, 4);
        cache.insert("a".to_string(), Some("12345".to_string()));
        cache.insert("b".to_string(), Some("67890".to_string()));
        assert_eq!(cache.stats(), (2, 10));

        cache.insert("c".to_string(), Some("xy".to_string()));
        assert!(cache.get("a").is_none());
        assert!(cache.get("b").is_some());
        assert!(cache.get("c").is_some());
        assert_eq!(cache.stats(), (2, 7));

        cache.set_max_bytes(4);
        assert!(cache.get("b").is_none());
        assert!(cache.get("c").is_some());
        assert_eq!(cache.stats(), (1, 2));
    }

    #[test]
    fn encodes_base64() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn parses_decode_modes_with_telex_default() {
        assert_eq!(parse_decode_mode("raw"), DecodeMode::Raw);
        assert_eq!(parse_decode_mode("VNI"), DecodeMode::Vni);
        assert_eq!(parse_decode_mode("telex"), DecodeMode::Telex);
        assert_eq!(parse_decode_mode("unknown"), DecodeMode::Telex);
    }

    #[test]
    fn redecodes_fallback_records_for_selected_mode() {
        let row = DraftRecord {
            id: 7,
            context: AppContext {
                app_name: "Sublime Text".to_string(),
                bundle_id: Some("com.sublimetext.4".to_string()),
                window_title: Some("scratch".to_string()),
            },
            source: "fallback".to_string(),
            raw_text: "xin chaof".to_string(),
            decoded_text: "xin chào".to_string(),
            input_source_id: None,
            byte_len: 9,
            created_at_ms: 100,
            updated_at_ms: 200,
        };

        let raw_dto = record_to_dto(row.clone(), DecodeMode::Raw);
        assert_eq!(raw_dto.text, "xin chaof");

        let telex_dto = record_to_dto(row, DecodeMode::Telex);
        assert_eq!(telex_dto.text, "xin chào");
    }
}
