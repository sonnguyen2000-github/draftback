//! Core domain types, privacy filtering, and platform capture traits for `draftback`.

pub mod storage;
pub mod vietnamese;

use std::fmt;

pub use storage::{
    DraftRecord, DraftStore, FallbackDecoderPreference, NewDraft, PruneStats, RetentionConfig,
    StorageError, StorageSettings, StorageStats, ThemePreference, default_data_dir,
    default_db_path, default_settings_path, delete_default_keychain_key, load_settings,
    save_settings,
};
pub use vietnamese::{
    DecodeMode, KeyInput, KeystrokeBuffer, decode_fallback, decode_japanese_romaji,
    decode_korean_2set, decode_vietnamese, rescue_fast_submit_keys,
    resolve_decode_mode_for_input_source,
};

/// Default maximum byte length stored for a single `AXValue` snapshot.
pub const DEFAULT_MAX_SNAPSHOT_BYTES: usize = 64 * 1024;

/// Metadata describing the application and window where input occurred.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppContext {
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub window_title: Option<String>,
}

/// OS permission status reported by a platform capture backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionStatus {
    pub accessibility: bool,
    pub input_monitoring: bool,
}

/// Errors returned by a platform capture backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    PermissionDenied,
    Platform(String),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PermissionDenied => write!(f, "required OS capture permission denied"),
            Self::Platform(msg) => write!(f, "platform capture error: {msg}"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// Captured input event from a platform adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEvent {
    /// Full text snapshot read from the focused input control.
    TextSnapshot {
        context: AppContext,
        text: String,
        timestamp_ms: u64,
    },
    /// Raw hardware keystroke used as a fallback when snapshots are unavailable.
    RawKeystroke {
        context: AppContext,
        key: String,
        timestamp_ms: u64,
    },
}

/// Privacy rules controlling which applications and fields may be recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivacyConfig {
    pub denylist_bundle_ids: Vec<String>,
    pub ignore_secure_fields: bool,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            denylist_bundle_ids: vec![
                // macOS
                "com.1password.1password".to_string(),
                "com.bitwarden.desktop".to_string(),
                "com.apple.keychainaccess".to_string(),
                // Windows
                "1password.exe".to_string(),
                "bitwarden.exe".to_string(),
                "keepass.exe".to_string(),
                "keepassxc.exe".to_string(),
                "credentialuibroker.exe".to_string(),
                "lockapp.exe".to_string(),
                // Linux
                "org.keepassxc.KeePassXC".to_string(),
                "bitwarden".to_string(),
                "1password".to_string(),
                "org.gnome.seahorse.Application".to_string(),
                "keepass".to_string(),
                "keepassxc".to_string(),
            ],
            ignore_secure_fields: true,
        }
    }
}

impl PrivacyConfig {
    /// Returns `true` if capturing is permitted for the given bundle ID / executable name and field type.
    pub fn is_allowed(&self, bundle_id: Option<&str>, is_secure_field: bool) -> bool {
        if self.ignore_secure_fields && is_secure_field {
            return false;
        }
        if let Some(id) = bundle_id
            && self
                .denylist_bundle_ids
                .iter()
                .any(|denied| denied.eq_ignore_ascii_case(id))
        {
            return false;
        }
        true
    }
}

/// Platform-specific capture backend interface.
pub trait PlatformCapture {
    /// Returns the backend identifier name.
    fn name(&self) -> &'static str;

    /// Returns detailed OS permission status for this backend.
    fn permission_status(&self) -> PermissionStatus;

    /// Returns `true` if required OS permissions are granted.
    fn check_permissions(&self) -> bool {
        self.permission_status().accessibility
    }

    /// Captures a single text snapshot from the currently focused input control.
    fn capture_snapshot(
        &self,
        privacy: &PrivacyConfig,
    ) -> Result<Option<CaptureEvent>, CaptureError>;
}

/// Debounces text snapshots using baseline-on-focus and flushes on idle or context change.
#[derive(Debug, Clone)]
pub struct DraftDebouncer {
    debounce_ms: u64,
    max_snapshot_bytes: usize,
    pending: Option<PendingDraft>,
}

#[derive(Debug, Clone)]
struct PendingDraft {
    context: AppContext,
    last_observed: String,
    stored_text: String,
    last_change_ms: u64,
    dirty: bool,
}

impl DraftDebouncer {
    /// Creates a new debouncer with the given idle threshold and default 64 KiB cap.
    pub fn new(debounce_ms: u64) -> Self {
        Self::with_max_bytes(debounce_ms, DEFAULT_MAX_SNAPSHOT_BYTES)
    }

    /// Creates a new debouncer with custom idle threshold and maximum snapshot size.
    pub fn with_max_bytes(debounce_ms: u64, max_snapshot_bytes: usize) -> Self {
        Self {
            debounce_ms,
            max_snapshot_bytes,
            pending: None,
        }
    }

    /// Observes the latest snapshot state and returns an immediately flushed
    /// event if the active `AppContext` changed while a previous draft was dirty.
    ///
    /// On first focus in a context, `text` is recorded as an unchanged baseline
    /// (`dirty = false`) so viewing a file without editing never emits a draft.
    pub fn observe(
        &mut self,
        context: AppContext,
        text: String,
        now_ms: u64,
    ) -> Option<CaptureEvent> {
        let mut flushed = None;

        if let Some(prev) = self.pending.as_mut()
            && prev.context != context
        {
            let same_app = prev.context.app_name == context.app_name
                && prev.context.bundle_id == context.bundle_id;
            let same_doc_edit = prev.dirty
                && !text.trim().is_empty()
                && (text.starts_with(&prev.last_observed) || prev.last_observed.starts_with(&text));

            if same_app && same_doc_edit {
                prev.context.window_title = context.window_title.clone();
            } else {
                flushed = self.flush_now(now_ms);
                self.pending = None;
            }
        }

        match self.pending.as_mut() {
            Some(current) => {
                if current.last_observed != text {
                    if text.trim().is_empty() {
                        if current.dirty && !current.stored_text.trim().is_empty() {
                            flushed = Some(CaptureEvent::TextSnapshot {
                                context: current.context.clone(),
                                text: std::mem::take(&mut current.stored_text),
                                timestamp_ms: now_ms,
                            });
                        } else {
                            current.stored_text.clear();
                        }
                        current.dirty = false;
                        current.last_observed = text;
                        current.last_change_ms = now_ms;
                    } else {
                        let stored = if text.len() <= self.max_snapshot_bytes {
                            text.clone()
                        } else {
                            extract_edit_window(
                                &current.last_observed,
                                &text,
                                self.max_snapshot_bytes,
                            )
                        };
                        current.dirty = !stored.trim().is_empty();
                        current.stored_text = stored;
                        current.last_observed = text;
                        current.last_change_ms = now_ms;
                    }
                }
            }
            None => {
                self.pending = Some(PendingDraft {
                    context,
                    last_observed: text,
                    stored_text: String::new(),
                    last_change_ms: now_ms,
                    dirty: false,
                });
            }
        }

        flushed
    }

    /// Returns `true` if a non-empty dirty draft is currently waiting to be flushed.
    pub fn is_dirty(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|draft| draft.dirty && !draft.stored_text.trim().is_empty())
    }

    /// Flushes the pending draft if `debounce_ms` has elapsed since its last change.
    pub fn flush_due(&mut self, now_ms: u64) -> Option<CaptureEvent> {
        let should_flush = self.pending.as_ref().is_some_and(|draft| {
            draft.dirty
                && !draft.stored_text.trim().is_empty()
                && now_ms.saturating_sub(draft.last_change_ms) >= self.debounce_ms
        });
        if should_flush {
            self.flush_now(now_ms)
        } else {
            None
        }
    }

    /// Immediately flushes any dirty, non-empty pending draft.
    pub fn flush_now(&mut self, now_ms: u64) -> Option<CaptureEvent> {
        let draft = self.pending.as_mut()?;
        if !draft.dirty || draft.stored_text.trim().is_empty() {
            return None;
        }
        draft.dirty = false;
        Some(CaptureEvent::TextSnapshot {
            context: draft.context.clone(),
            text: draft.stored_text.clone(),
            timestamp_ms: now_ms,
        })
    }
}

fn extract_edit_window(prev: &str, next: &str, max_bytes: usize) -> String {
    if max_bytes == 0 || next.is_empty() {
        return String::new();
    }
    if next.len() <= max_bytes {
        return next.to_string();
    }

    let diff_idx = prev
        .bytes()
        .zip(next.bytes())
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| prev.len().min(next.len()));

    let half = max_bytes / 2;
    let mut start = diff_idx.saturating_sub(half);
    let mut end = (start + max_bytes).min(next.len());
    if end == next.len() {
        start = end.saturating_sub(max_bytes);
    }

    while start < end && !next.is_char_boundary(start) {
        start += 1;
    }
    while end > start && !next.is_char_boundary(end) {
        end -= 1;
    }

    next[start..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::{AppContext, CaptureEvent, DraftDebouncer, PrivacyConfig};

    fn ctx(app: &str, title: Option<&str>) -> AppContext {
        AppContext {
            app_name: app.to_string(),
            bundle_id: Some(format!("com.example.{app}")),
            window_title: title.map(str::to_string),
        }
    }

    #[test]
    fn blocks_secure_fields_by_default() {
        let config = PrivacyConfig::default();
        assert!(!config.is_allowed(Some("com.apple.Notes"), true));
    }

    #[test]
    fn blocks_denylisted_bundle_ids() {
        let config = PrivacyConfig::default();
        assert!(!config.is_allowed(Some("com.1password.1password"), false));
        assert!(!config.is_allowed(Some("com.bitwarden.desktop"), false));
        assert!(!config.is_allowed(Some("com.apple.keychainaccess"), false));
        assert!(!config.is_allowed(Some("org.keepassxc.KeePassXC"), false));
        assert!(!config.is_allowed(Some("org.gnome.seahorse.Application"), false));
        assert!(!config.is_allowed(Some("bitwarden"), false));
    }

    #[test]
    fn allows_normal_apps_and_non_secure_fields() {
        let config = PrivacyConfig::default();
        assert!(config.is_allowed(Some("com.apple.Notes"), false));
        assert!(config.is_allowed(None, false));
    }

    #[test]
    fn debouncer_does_not_emit_unchanged_baseline_on_focus() {
        let mut debouncer = DraftDebouncer::new(1200);
        let editor = ctx("VS Code", Some("main.rs"));

        assert!(
            debouncer
                .observe(
                    editor.clone(),
                    "fn main() { /* 5000 lines */ }".to_string(),
                    1000
                )
                .is_none()
        );
        assert!(debouncer.flush_due(5000).is_none());
        assert!(debouncer.flush_now(5000).is_none());
    }

    #[test]
    fn debouncer_waits_for_threshold_and_emits_once_after_edit() {
        let mut debouncer = DraftDebouncer::new(1200);
        let notes = ctx("Notes", Some("Draft"));

        assert!(
            debouncer
                .observe(notes.clone(), String::new(), 900)
                .is_none()
        );
        assert!(
            debouncer
                .observe(notes.clone(), "hello".to_string(), 1000)
                .is_none()
        );
        assert!(debouncer.flush_due(2199).is_none());

        let event = debouncer.flush_due(2200);
        assert_eq!(
            event,
            Some(CaptureEvent::TextSnapshot {
                context: notes.clone(),
                text: "hello".to_string(),
                timestamp_ms: 2200,
            })
        );

        assert!(debouncer.flush_due(3000).is_none());
        assert!(
            debouncer
                .observe(notes, "hello".to_string(), 3100)
                .is_none()
        );
        assert!(debouncer.flush_due(5000).is_none());
    }

    #[test]
    fn debouncer_flushes_previous_draft_on_context_change() {
        let mut debouncer = DraftDebouncer::new(1200);
        let notes = ctx("Notes", Some("Note 1"));
        let slack = ctx("Slack", Some("#general"));

        assert!(
            debouncer
                .observe(notes.clone(), String::new(), 900)
                .is_none()
        );
        assert!(
            debouncer
                .observe(notes.clone(), "unsaved note".to_string(), 1000)
                .is_none()
        );

        let flushed = debouncer.observe(slack.clone(), "existing chat".to_string(), 1400);
        assert_eq!(
            flushed,
            Some(CaptureEvent::TextSnapshot {
                context: notes,
                text: "unsaved note".to_string(),
                timestamp_ms: 1400,
            })
        );

        // Slack only received its initial baseline, so it must not flush without an edit.
        assert!(debouncer.flush_due(3000).is_none());

        assert!(
            debouncer
                .observe(slack.clone(), "existing chat hi".to_string(), 3100)
                .is_none()
        );
        assert_eq!(
            debouncer.flush_due(4300),
            Some(CaptureEvent::TextSnapshot {
                context: slack,
                text: "existing chat hi".to_string(),
                timestamp_ms: 4300,
            })
        );
    }

    #[test]
    fn debouncer_caps_oversized_snapshot_around_edit() {
        let mut debouncer = DraftDebouncer::with_max_bytes(1000, 16);
        let editor = ctx("VS Code", Some("big.rs"));
        let baseline = "a".repeat(100);
        let mut edited = "a".repeat(50);
        edited.push_str("EDIT");
        edited.push_str(&"a".repeat(46));

        assert!(debouncer.observe(editor.clone(), baseline, 1000).is_none());
        assert!(debouncer.observe(editor, edited, 1100).is_none());

        let flushed = debouncer
            .flush_due(2100)
            .expect("edited oversized draft should flush");
        match flushed {
            CaptureEvent::TextSnapshot { text, .. } => {
                assert!(text.len() <= 16);
                assert!(text.contains("EDIT"));
            }
            CaptureEvent::RawKeystroke { .. } => panic!("expected TextSnapshot"),
        }
    }

    #[test]
    fn debouncer_ignores_empty_text() {
        let mut debouncer = DraftDebouncer::new(1200);
        let notes = ctx("Notes", None);

        assert!(
            debouncer
                .observe(notes.clone(), "abc".to_string(), 900)
                .is_none()
        );
        assert!(
            debouncer
                .observe(notes.clone(), String::new(), 1000)
                .is_none()
        );
        assert!(debouncer.flush_due(3000).is_none());
        assert!(debouncer.flush_now(3000).is_none());

        assert!(
            debouncer
                .observe(notes, "   \n\t ".to_string(), 3100)
                .is_none()
        );
        assert!(debouncer.flush_due(5000).is_none());
    }

    #[test]
    fn debouncer_flushes_dirty_draft_when_field_clears_on_submit() {
        let mut debouncer = DraftDebouncer::new(1200);
        let chat = ctx("Slack", Some("#general"));

        assert!(
            debouncer
                .observe(chat.clone(), String::new(), 900)
                .is_none()
        );
        assert!(
            debouncer
                .observe(chat.clone(), "hello world".to_string(), 1000)
                .is_none()
        );
        assert!(debouncer.is_dirty());

        let flushed = debouncer.observe(chat, String::new(), 1100);
        assert_eq!(
            flushed,
            Some(CaptureEvent::TextSnapshot {
                context: ctx("Slack", Some("#general")),
                text: "hello world".to_string(),
                timestamp_ms: 1100,
            })
        );
        assert!(!debouncer.is_dirty());
        assert!(debouncer.flush_due(5000).is_none());
    }

    #[test]
    fn debouncer_flushes_dirty_draft_when_window_title_changes_and_field_clears() {
        let mut debouncer = DraftDebouncer::new(1200);
        let before = ctx("Chrome", Some("New Tab"));
        let after = ctx("Chrome", Some("Google Search"));

        assert!(
            debouncer
                .observe(before.clone(), String::new(), 900)
                .is_none()
        );
        assert!(
            debouncer
                .observe(before.clone(), "search query".to_string(), 1000)
                .is_none()
        );

        let flushed = debouncer.observe(after, String::new(), 1150);
        assert_eq!(
            flushed,
            Some(CaptureEvent::TextSnapshot {
                context: before,
                text: "search query".to_string(),
                timestamp_ms: 1150,
            })
        );
        assert!(!debouncer.is_dirty());
    }

    #[test]
    fn privacy_config_blocks_windows_denylist_case_insensitively() {
        let privacy = PrivacyConfig::default();
        assert!(!privacy.is_allowed(Some("1Password.exe"), false));
        assert!(!privacy.is_allowed(Some("KeePassXC.exe"), false));
        assert!(!privacy.is_allowed(Some("CredentialUIBroker.exe"), false));
        assert!(!privacy.is_allowed(Some("Bitwarden.EXE"), false));
        assert!(!privacy.is_allowed(Some("LockApp.exe"), false));
        assert!(privacy.is_allowed(Some("notepad.exe"), false));
        assert!(!privacy.is_allowed(Some("notepad.exe"), true));
    }
}
