//! Encrypted local draft storage using SQLite + FTS5 + SQLCipher + OS Keychain.

use std::fmt;
use std::fs;
#[cfg(any(target_os = "linux", test))]
use std::io::Write;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
#[cfg(all(unix, any(target_os = "linux", test)))]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
#[cfg(any(target_os = "linux", test))]
use std::sync::atomic::{AtomicU64, Ordering};

use crate::AppContext;

const KEYCHAIN_SERVICE: &str = "com.draftback.daemon";
const KEYCHAIN_ACCOUNT: &str = "db-encryption-key";

/// Errors returned by `DraftStore` and keychain key management.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageError {
    Sqlite(String),
    Keychain(String),
    Io(String),
    InvalidKey,
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(msg) => write!(f, "sqlite error: {msg}"),
            Self::Keychain(msg) => write!(f, "keychain error: {msg}"),
            Self::Io(msg) => write!(f, "io error: {msg}"),
            Self::InvalidKey => write!(f, "invalid encryption key (expected 64 hex chars)"),
        }
    }
}

impl std::error::Error for StorageError {}

impl From<rusqlite::Error> for StorageError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err.to_string())
    }
}

/// Retention and session-merge policy for `DraftStore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetentionConfig {
    pub ttl_ms: u64,
    pub max_total_bytes: usize,
    pub session_merge_window_ms: u64,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            ttl_ms: 48 * 60 * 60 * 1000,
            max_total_bytes: 50 * 1024 * 1024,
            session_merge_window_ms: 5 * 60 * 1000,
        }
    }
}

/// Input payload for saving or merging a captured draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDraft {
    pub context: AppContext,
    pub source: String,
    pub raw_text: String,
    pub decoded_text: String,
    pub input_source_id: Option<String>,
    pub timestamp_ms: u64,
}

/// Persisted draft record returned by `recent` and `search`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRecord {
    pub id: i64,
    pub context: AppContext,
    pub source: String,
    pub raw_text: String,
    pub decoded_text: String,
    pub input_source_id: Option<String>,
    pub byte_len: usize,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Summary of rows deleted during a `prune` pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PruneStats {
    pub expired_deleted: usize,
    pub cap_deleted: usize,
}

fn default_true() -> bool {
    true
}

/// UI color theme preference persisted in `settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Dark,
    Light,
}

/// Default fallback language/input-method decoder preference persisted in `settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FallbackDecoderPreference {
    #[default]
    Auto,
    Raw,
    Telex,
    Vni,
    Korean,
    Japanese,
}

impl FallbackDecoderPreference {
    pub fn to_decode_mode(self) -> crate::DecodeMode {
        match self {
            Self::Auto => crate::DecodeMode::Auto,
            Self::Raw => crate::DecodeMode::Raw,
            Self::Telex => crate::DecodeMode::Telex,
            Self::Vni => crate::DecodeMode::Vni,
            Self::Korean => crate::DecodeMode::Korean2Set,
            Self::Japanese => crate::DecodeMode::JapaneseRomaji,
        }
    }
}

/// User-configurable storage, retention, and RAM/cache limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageSettings {
    pub ttl_hours: u64,
    pub max_disk_mb: usize,
    pub max_ram_cache_mb: usize,
    #[serde(default = "default_true")]
    pub ignore_option_shortcuts: bool,
    #[serde(default)]
    pub show_advanced: bool,
    #[serde(default)]
    pub show_dock_icon: bool,
    #[serde(default)]
    pub open_at_login: bool,
    #[serde(default)]
    pub run_elevated: bool,
    #[serde(default)]
    pub auto_update: bool,
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default)]
    pub fallback_decoder: FallbackDecoderPreference,
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self {
            ttl_hours: 48,
            max_disk_mb: 50,
            max_ram_cache_mb: 16,
            ignore_option_shortcuts: true,
            show_advanced: false,
            show_dock_icon: false,
            open_at_login: false,
            run_elevated: false,
            auto_update: false,
            theme: ThemePreference::System,
            fallback_decoder: FallbackDecoderPreference::Auto,
        }
    }
}

impl StorageSettings {
    /// Clamps all fields to safe operating bounds.
    pub fn sanitized(self) -> Self {
        Self {
            ttl_hours: self.ttl_hours.clamp(1, 720),
            max_disk_mb: self.max_disk_mb.clamp(1, 1024),
            max_ram_cache_mb: self.max_ram_cache_mb.clamp(2, 256),
            ignore_option_shortcuts: self.ignore_option_shortcuts,
            show_advanced: self.show_advanced,
            show_dock_icon: self.show_dock_icon,
            open_at_login: self.open_at_login,
            run_elevated: self.run_elevated,
            auto_update: self.auto_update,
            theme: self.theme,
            fallback_decoder: self.fallback_decoder,
        }
    }

    /// Converts into `RetentionConfig`.
    pub fn to_retention_config(self) -> RetentionConfig {
        let s = self.sanitized();
        RetentionConfig {
            ttl_ms: s.ttl_hours.saturating_mul(60 * 60 * 1000),
            max_total_bytes: s.max_disk_mb.saturating_mul(1024 * 1024),
            session_merge_window_ms: RetentionConfig::default().session_merge_window_ms,
        }
    }

    /// Returns the SQLite page cache budget in KiB (half of `max_ram_cache_mb`).
    pub fn sqlite_cache_kb(self) -> usize {
        let s = self.sanitized();
        (s.max_ram_cache_mb * 1024 / 2).max(1024)
    }

    /// Returns the in-memory icon cache byte budget (quarter of `max_ram_cache_mb`).
    pub fn icon_cache_max_bytes(self) -> usize {
        let s = self.sanitized();
        (s.max_ram_cache_mb * 1024 * 1024 / 4).max(512 * 1024)
    }
}

/// Live storage usage summary for `DraftStore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct StorageStats {
    pub draft_count: usize,
    pub total_text_bytes: usize,
    pub db_file_bytes: u64,
}

/// Encrypted SQLite + FTS5 draft store.
pub struct DraftStore {
    conn: Connection,
    retention: RetentionConfig,
    db_path: Option<PathBuf>,
}

impl DraftStore {
    /// Opens (or creates) an encrypted database at `path` using the 64-hex-char `hex_key`.
    pub fn open(
        path: impl AsRef<Path>,
        hex_key: &str,
        retention: RetentionConfig,
    ) -> Result<Self, StorageError> {
        let path_buf = path.as_ref().to_path_buf();
        let conn = Connection::open(&path_buf)?;
        Self::init_connection(conn, hex_key, retention, Some(path_buf))
    }

    /// Opens an encrypted in-memory database (primarily for tests).
    /// Also used for RAM-only fallback when persistent storage is unavailable.
    pub fn open_in_memory(hex_key: &str, retention: RetentionConfig) -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn, hex_key, retention, None)
    }

    /// Opens an encrypted in-memory database with a process-local ephemeral key.
    ///
    /// The generated key is never written to the keychain or filesystem.
    pub fn open_in_memory_default(retention: RetentionConfig) -> Result<Self, StorageError> {
        Self::open_in_memory(&generate_hex_key(), retention)
    }

    /// Opens the default per-user database using a key stored in the OS Keychain.
    pub fn open_default(retention: RetentionConfig) -> Result<Self, StorageError> {
        let path = default_db_path()?;
        #[cfg(target_os = "linux")]
        let hex_key = {
            let data_dir = default_data_dir()?;
            let file_key_path = data_dir.join("vault.key");
            if file_key_path.exists() {
                read_file_key(&file_key_path)?
            } else {
                match load_keychain_key(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT) {
                    Ok(Some(key)) => key,
                    Ok(None) if path.exists() => return Err(missing_key_preserve_db_error()),
                    Ok(None) => {
                        match load_or_create_keychain_key_with_flag(
                            KEYCHAIN_SERVICE,
                            KEYCHAIN_ACCOUNT,
                        ) {
                            Ok((key, _)) => key,
                            Err(_) => load_or_create_file_key(&data_dir, &path)?,
                        }
                    }
                    Err(_) => load_or_create_file_key(&data_dir, &path)?,
                }
            }
        };
        #[cfg(not(target_os = "linux"))]
        let hex_key = match load_keychain_key(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)? {
            Some(key) => key,
            None if path.exists() => return Err(missing_key_preserve_db_error()),
            None => load_or_create_keychain_key_with_flag(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)?.0,
        };
        // A newly generated key cannot decrypt an orphaned DB encrypted by a deleted key.
        // Preserve that DB rather than deleting user data during keychain recovery.
        Self::open(path, &hex_key, retention)
    }

    fn init_connection(
        conn: Connection,
        hex_key: &str,
        retention: RetentionConfig,
        db_path: Option<PathBuf>,
    ) -> Result<Self, StorageError> {
        if !is_valid_hex_key(hex_key) {
            return Err(StorageError::InvalidKey);
        }

        // PRAGMA key must be the first statement on a SQLCipher connection.
        conn.pragma_update(None, "key", format!("x'{hex_key}'"))?;
        let _: i64 = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;

             CREATE TABLE IF NOT EXISTS drafts (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 app_name TEXT NOT NULL,
                 bundle_id TEXT,
                 window_title TEXT,
                 source TEXT NOT NULL,
                 raw_text TEXT NOT NULL,
                 decoded_text TEXT NOT NULL,
                 input_source_id TEXT,
                 byte_len INTEGER NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );

             CREATE INDEX IF NOT EXISTS idx_drafts_updated_at
                 ON drafts(updated_at_ms DESC, id DESC);
             CREATE INDEX IF NOT EXISTS idx_drafts_context
                 ON drafts(app_name, bundle_id, window_title, source, updated_at_ms DESC);

             CREATE VIRTUAL TABLE IF NOT EXISTS drafts_fts USING fts5(
                 decoded_text,
                 raw_text,
                 app_name,
                 window_title,
                 content='drafts',
                 content_rowid='id',
                 tokenize='unicode61'
             );

             CREATE TRIGGER IF NOT EXISTS drafts_ai AFTER INSERT ON drafts BEGIN
                 INSERT INTO drafts_fts(rowid, decoded_text, raw_text, app_name, window_title)
                 VALUES (new.id, new.decoded_text, new.raw_text, new.app_name, COALESCE(new.window_title, ''));
             END;

             CREATE TRIGGER IF NOT EXISTS drafts_ad AFTER DELETE ON drafts BEGIN
                 INSERT INTO drafts_fts(drafts_fts, rowid, decoded_text, raw_text, app_name, window_title)
                 VALUES ('delete', old.id, old.decoded_text, old.raw_text, old.app_name, COALESCE(old.window_title, ''));
             END;

             CREATE TRIGGER IF NOT EXISTS drafts_au AFTER UPDATE ON drafts BEGIN
                 INSERT INTO drafts_fts(drafts_fts, rowid, decoded_text, raw_text, app_name, window_title)
                 VALUES ('delete', old.id, old.decoded_text, old.raw_text, old.app_name, COALESCE(old.window_title, ''));
                 INSERT INTO drafts_fts(rowid, decoded_text, raw_text, app_name, window_title)
                 VALUES (new.id, new.decoded_text, new.raw_text, new.app_name, COALESCE(new.window_title, ''));
             END;",
        )?;

        let _ = conn.execute("ALTER TABLE drafts ADD COLUMN input_source_id TEXT", []);

        Ok(Self {
            conn,
            retention,
            db_path,
        })
    }

    /// Updates the active retention policy in place.
    pub fn set_retention(&mut self, retention: RetentionConfig) {
        self.retention = retention;
    }

    /// Sets SQLite's in-memory page cache limit in KiB (`PRAGMA cache_size = -<kb>`).
    pub fn set_sqlite_cache_kb(&self, cache_kb: usize) -> Result<(), StorageError> {
        let kb = i64::try_from(cache_kb.max(256)).unwrap_or(i64::MAX);
        self.conn.pragma_update(None, "cache_size", -kb)?;
        Ok(())
    }

    /// Returns current draft count, total stored text bytes, and on-disk DB + WAL size.
    pub fn stats(&self) -> Result<StorageStats, StorageError> {
        let (count_i64, bytes_i64): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(byte_len), 0) FROM drafts",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;

        let db_file_bytes = match self.db_path.as_ref() {
            Some(path) => {
                let main_len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                let mut wal_os = path.as_os_str().to_os_string();
                wal_os.push("-wal");
                let wal_len = fs::metadata(PathBuf::from(wal_os))
                    .map(|m| m.len())
                    .unwrap_or(0);
                main_len.saturating_add(wal_len)
            }
            None => 0,
        };

        Ok(StorageStats {
            draft_count: usize::try_from(count_i64.max(0)).unwrap_or(0),
            total_text_bytes: usize::try_from(bytes_i64.max(0)).unwrap_or(0),
            db_file_bytes,
        })
    }

    /// Deletes all saved drafts and checkpoints the WAL file.
    pub fn clear_all(&mut self) -> Result<usize, StorageError> {
        let deleted = self.conn.execute("DELETE FROM drafts", [])?;
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(deleted)
    }

    /// Deletes a single draft by row ID.
    pub fn delete_by_id(&mut self, id: i64) -> Result<usize, StorageError> {
        let deleted = self
            .conn
            .execute("DELETE FROM drafts WHERE id = ?1", params![id])?;
        Ok(deleted)
    }

    /// Saves a draft, merging into an active session row within `session_merge_window_ms`.
    pub fn save_draft(&mut self, draft: NewDraft) -> Result<i64, StorageError> {
        let cutoff = draft
            .timestamp_ms
            .saturating_sub(self.retention.session_merge_window_ms);
        let cutoff_i64 = i64::try_from(cutoff).unwrap_or(i64::MAX);

        let existing: Option<(i64, String, String, i64)> = if draft.source == "fallback" {
            // Fallback apps (e.g., Sublime Text untitled tabs) often mutate `window_title`
            // on every keystroke, so match active fallback sessions by app + bundle_id + input_source_id.
            self.conn
                .query_row(
                    "SELECT id, raw_text, decoded_text, updated_at_ms
                     FROM drafts
                     WHERE app_name = ?1
                       AND bundle_id IS ?2
                       AND input_source_id IS ?3
                       AND source = 'fallback'
                       AND updated_at_ms >= ?4
                     ORDER BY updated_at_ms DESC, id DESC
                     LIMIT 1",
                    params![
                        draft.context.app_name,
                        draft.context.bundle_id,
                        draft.input_source_id,
                        cutoff_i64
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?
        } else {
            self.conn
                .query_row(
                    "SELECT id, raw_text, decoded_text, updated_at_ms
                     FROM drafts
                     WHERE app_name = ?1
                       AND bundle_id IS ?2
                       AND window_title IS ?3
                       AND source = ?4
                       AND updated_at_ms >= ?5
                     ORDER BY updated_at_ms DESC, id DESC
                     LIMIT 1",
                    params![
                        draft.context.app_name,
                        draft.context.bundle_id,
                        draft.context.window_title,
                        draft.source,
                        cutoff_i64,
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?
        };

        let ts = i64::try_from(draft.timestamp_ms).unwrap_or(i64::MAX);

        if let Some((id, prev_raw, _prev_decoded, prev_updated_ms)) = existing
            && (draft.source != "ax" || is_same_ax_draft_edit(&prev_raw, &draft.raw_text))
        {
            let (new_raw, new_decoded) = if draft.source == "ax" {
                (draft.raw_text, draft.decoded_text)
            } else {
                let prev_ts = u64::try_from(prev_updated_ms.max(0)).unwrap_or(0);
                let gap_ms = draft.timestamp_ms.saturating_sub(prev_ts);
                let merged_raw = merge_fallback_raw(&prev_raw, &draft.raw_text, gap_ms);
                let redecoded = if draft.input_source_id.is_some() {
                    crate::decode_fallback(
                        &merged_raw,
                        crate::DecodeMode::Auto,
                        draft.input_source_id.as_deref(),
                    )
                } else {
                    crate::decode_vietnamese(&merged_raw, crate::DecodeMode::Telex)
                };
                (merged_raw, redecoded)
            };
            let byte_len = i64::try_from(new_raw.len().max(new_decoded.len())).unwrap_or(i64::MAX);

            self.conn.execute(
                "UPDATE drafts
                 SET window_title = ?1, raw_text = ?2, decoded_text = ?3, byte_len = ?4, updated_at_ms = ?5
                 WHERE id = ?6",
                params![
                    draft.context.window_title,
                    new_raw,
                    new_decoded,
                    byte_len,
                    ts,
                    id
                ],
            )?;
            Ok(id)
        } else {
            let leading_bs = draft.raw_text.bytes().take_while(|&b| b == 0x08).count();
            let raw_text = if leading_bs > 0 {
                draft.raw_text[leading_bs..].to_string()
            } else {
                draft.raw_text
            };
            if raw_text.trim().is_empty() {
                return Ok(0);
            }
            let decoded_text = if leading_bs > 0 && draft.source == "fallback" {
                crate::decode_fallback(
                    &raw_text,
                    crate::DecodeMode::Auto,
                    draft.input_source_id.as_deref(),
                )
            } else {
                draft.decoded_text
            };
            let byte_len =
                i64::try_from(raw_text.len().max(decoded_text.len())).unwrap_or(i64::MAX);

            self.conn.execute(
                "INSERT INTO drafts (
                     app_name, bundle_id, window_title, source,
                     raw_text, decoded_text, input_source_id, byte_len, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    draft.context.app_name,
                    draft.context.bundle_id,
                    draft.context.window_title,
                    draft.source,
                    raw_text,
                    decoded_text,
                    draft.input_source_id,
                    byte_len,
                    ts,
                    ts,
                ],
            )?;
            Ok(self.conn.last_insert_rowid())
        }
    }

    /// Deletes expired drafts (older than `ttl_ms`) and trims oldest rows above `max_total_bytes`.
    pub fn prune(&mut self, now_ms: u64) -> Result<PruneStats, StorageError> {
        let ttl_cutoff =
            i64::try_from(now_ms.saturating_sub(self.retention.ttl_ms)).unwrap_or(i64::MAX);
        let expired_deleted = self.conn.execute(
            "DELETE FROM drafts WHERE updated_at_ms < ?1",
            params![ttl_cutoff],
        )?;

        let mut cap_deleted = 0usize;
        let max_bytes = i64::try_from(self.retention.max_total_bytes).unwrap_or(i64::MAX);
        let mut total_bytes: i64 =
            self.conn
                .query_row("SELECT COALESCE(SUM(byte_len), 0) FROM drafts", [], |r| {
                    r.get(0)
                })?;

        while total_bytes > max_bytes {
            let oldest: Option<(i64, i64)> = self
                .conn
                .query_row(
                    "SELECT id, byte_len FROM drafts ORDER BY updated_at_ms ASC, id ASC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((id, row_bytes)) = oldest else {
                break;
            };
            self.conn
                .execute("DELETE FROM drafts WHERE id = ?1", params![id])?;
            total_bytes = total_bytes.saturating_sub(row_bytes);
            cap_deleted += 1;
        }

        if expired_deleted > 0 || cap_deleted > 0 {
            let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        }
        self.trim_memory();

        Ok(PruneStats {
            expired_deleted,
            cap_deleted,
        })
    }

    /// Releases unused SQLite page cache memory and truncates the WAL file.
    pub fn trim_memory(&self) {
        let _ = self.conn.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE);
             PRAGMA shrink_memory;",
        );
    }

    /// Returns the most recently updated drafts, newest first.
    pub fn recent(&self, limit: usize) -> Result<Vec<DraftRecord>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, app_name, bundle_id, window_title, source,
                    raw_text, decoded_text, input_source_id, byte_len, created_at_ms, updated_at_ms
             FROM drafts
             ORDER BY updated_at_ms DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![i64::try_from(limit).unwrap_or(100)], row_to_record)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    /// Searches drafts via FTS5 (`unicode61`) with sanitized prefix matching.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<DraftRecord>, StorageError> {
        let Some(fts_query) = sanitize_fts_query(query) else {
            return self.recent(limit);
        };

        let mut stmt = self.conn.prepare(
            "SELECT d.id, d.app_name, d.bundle_id, d.window_title, d.source,
                    d.raw_text, d.decoded_text, d.input_source_id, d.byte_len, d.created_at_ms, d.updated_at_ms
             FROM drafts_fts f
             JOIN drafts d ON d.id = f.rowid
             WHERE drafts_fts MATCH ?1
             ORDER BY d.updated_at_ms DESC, d.id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![fts_query, i64::try_from(limit).unwrap_or(100)],
            row_to_record,
        )?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }
}

fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<DraftRecord> {
    Ok(DraftRecord {
        id: row.get(0)?,
        context: AppContext {
            app_name: row.get(1)?,
            bundle_id: row.get(2)?,
            window_title: row.get(3)?,
        },
        source: row.get(4)?,
        raw_text: row.get(5)?,
        decoded_text: row.get(6)?,
        input_source_id: row.get(7)?,
        byte_len: usize::try_from(row.get::<_, i64>(8)?.max(0)).unwrap_or(0),
        created_at_ms: u64::try_from(row.get::<_, i64>(9)?.max(0)).unwrap_or(0),
        updated_at_ms: u64::try_from(row.get::<_, i64>(10)?.max(0)).unwrap_or(0),
    })
}

fn is_same_ax_draft_edit(prev: &str, next: &str) -> bool {
    if prev == next {
        return true;
    }
    let prev_chars = prev.chars().count();
    let next_chars = next.chars().count();
    let min_chars = prev_chars.min(next_chars);
    if min_chars == 0 {
        return false;
    }
    let common_prefix = prev
        .chars()
        .zip(next.chars())
        .take_while(|(a, b)| a == b)
        .count();

    common_prefix == min_chars || common_prefix >= 4 || common_prefix * 2 >= min_chars
}

fn merge_fallback_raw(prev_raw: &str, next_raw: &str, gap_ms: u64) -> String {
    let leading_bs = next_raw.bytes().take_while(|&b| b == 0x08).count();
    if leading_bs > 0 {
        let mut merged = prev_raw.to_string();
        for _ in 0..leading_bs {
            merged.pop();
        }
        merged.push_str(&next_raw[leading_bs..]);
        return merged;
    }
    if prev_raw.is_empty() {
        return next_raw.to_string();
    }
    if next_raw.is_empty() {
        return prev_raw.to_string();
    }
    if gap_ms >= 3_000 && !prev_raw.ends_with('\n') && !next_raw.starts_with('\n') {
        format!("{prev_raw}\n{next_raw}")
    } else {
        format!("{prev_raw}{next_raw}")
    }
}

fn sanitize_fts_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .map(|tok| tok.replace('"', ""))
        .filter(|tok| !tok.is_empty())
        .map(|tok| format!("\"{tok}\"*"))
        .collect();

    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

fn is_valid_hex_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

fn missing_key_preserve_db_error() -> StorageError {
    StorageError::Keychain(
        "encryption key is missing while the database exists; preserving the database".to_string(),
    )
}

#[cfg(unix)]
fn set_data_dir_permissions(data_dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700));
}

#[cfg(any(target_os = "linux", test))]
fn load_or_create_file_key(data_dir: &Path, db_path: &Path) -> Result<String, StorageError> {
    fs::create_dir_all(data_dir).map_err(|e| StorageError::Io(e.to_string()))?;
    #[cfg(unix)]
    fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700))
        .map_err(|e| StorageError::Io(e.to_string()))?;

    let key_path = data_dir.join("vault.key");
    match read_file_key(&key_path) {
        Ok(key) => return Ok(key),
        Err(StorageError::Io(_)) if !key_path.exists() => {}
        Err(err) => return Err(err),
    }

    if db_path.exists() {
        return Err(missing_key_preserve_db_error());
    }

    let key = generate_hex_key();
    if write_new_file_key(&key_path, &key)? {
        Ok(key)
    } else {
        read_file_key(&key_path)
    }
}

#[cfg(any(target_os = "linux", test))]
fn read_file_key(path: &Path) -> Result<String, StorageError> {
    let key = fs::read_to_string(path).map_err(|e| StorageError::Io(e.to_string()))?;
    if !is_valid_hex_key(&key) {
        return Err(StorageError::InvalidKey);
    }
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| StorageError::Io(e.to_string()))?;
    Ok(key)
}

/// Atomically installs a new key file without replacing a key created by another process.
/// Returns `false` when another process installed the destination first.
#[cfg(any(target_os = "linux", test))]
fn write_new_file_key(path: &Path, key: &str) -> Result<bool, StorageError> {
    if !is_valid_hex_key(key) {
        return Err(StorageError::InvalidKey);
    }
    let parent = path
        .parent()
        .ok_or_else(|| StorageError::Io("key file has no parent directory".to_string()))?;
    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    let mut temp_path = PathBuf::new();
    let mut temp_file = None;
    for _ in 0..100 {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        temp_path = parent.join(format!(".vault.key.{}.{}.tmp", std::process::id(), id));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        match options.open(&temp_path) {
            Ok(file) => {
                temp_file = Some(file);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(StorageError::Io(err.to_string())),
        }
    }
    let mut temp_file = temp_file
        .ok_or_else(|| StorageError::Io("could not create a temporary key file".to_string()))?;
    let result = (|| {
        temp_file
            .write_all(key.as_bytes())
            .map_err(|e| StorageError::Io(e.to_string()))?;
        temp_file
            .sync_all()
            .map_err(|e| StorageError::Io(e.to_string()))?;
        #[cfg(unix)]
        fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o600))
            .map_err(|e| StorageError::Io(e.to_string()))?;
        drop(temp_file);

        match fs::hard_link(&temp_path, path) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(err) => Err(StorageError::Io(err.to_string())),
        }
    })();
    let _ = fs::remove_file(&temp_path);
    result
}

#[cfg(any(target_os = "linux", test))]
fn delete_file_key(data_dir: &Path) -> Result<(), StorageError> {
    match fs::remove_file(data_dir.join("vault.key")) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(StorageError::Io(err.to_string())),
    }
}

/// Returns the default per-user SQLite database path and ensures its parent directory exists.
pub fn default_db_path() -> Result<PathBuf, StorageError> {
    let dirs = ProjectDirs::from("com", "draftback", "draftback")
        .ok_or_else(|| StorageError::Io("cannot resolve user data directory".to_string()))?;
    let data_dir = dirs.data_local_dir();
    fs::create_dir_all(data_dir).map_err(|e| StorageError::Io(e.to_string()))?;

    #[cfg(unix)]
    set_data_dir_permissions(data_dir);

    Ok(data_dir.join("drafts.db"))
}

/// Returns the per-user local data directory (`com.draftback.draftback`).
pub fn default_data_dir() -> Result<PathBuf, StorageError> {
    let dirs = ProjectDirs::from("com", "draftback", "draftback")
        .ok_or_else(|| StorageError::Io("cannot resolve user data directory".to_string()))?;
    Ok(dirs.data_local_dir().to_path_buf())
}

/// Returns the default per-user settings JSON path (`settings.json`).
pub fn default_settings_path() -> Result<PathBuf, StorageError> {
    let dirs = ProjectDirs::from("com", "draftback", "draftback")
        .ok_or_else(|| StorageError::Io("cannot resolve user data directory".to_string()))?;
    let data_dir = dirs.data_local_dir();
    fs::create_dir_all(data_dir).map_err(|e| StorageError::Io(e.to_string()))?;

    #[cfg(unix)]
    set_data_dir_permissions(data_dir);

    Ok(data_dir.join("settings.json"))
}

/// Loads `StorageSettings` from `path`, falling back to defaults if missing or invalid.
pub fn load_settings(path: &Path) -> StorageSettings {
    let Ok(raw) = fs::read_to_string(path) else {
        return StorageSettings::default();
    };
    serde_json::from_str::<StorageSettings>(&raw)
        .map(StorageSettings::sanitized)
        .unwrap_or_default()
}

/// Persists `StorageSettings` (sanitized) to `path` as formatted JSON.
pub fn save_settings(path: &Path, settings: &StorageSettings) -> Result<(), StorageError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| StorageError::Io(e.to_string()))?;
    }
    let sanitized = settings.sanitized();
    let json =
        serde_json::to_string_pretty(&sanitized).map_err(|e| StorageError::Io(e.to_string()))?;
    fs::write(path, json).map_err(|e| StorageError::Io(e.to_string()))
}

/// Generates a random 256-bit key encoded as 64 lowercase hex characters.
pub fn generate_hex_key() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Deletes the SQLCipher hex key from the OS Keychain / Credential Manager if present.
pub fn delete_default_keychain_key() -> Result<(), StorageError> {
    let keychain_result = (|| {
        let entry = keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)
            .map_err(|e| StorageError::Keychain(e.to_string()))?;
        match entry.inner.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(StorageError::Keychain(err.to_string())),
        }
    })();
    #[cfg(target_os = "linux")]
    let file_result = default_data_dir().and_then(|data_dir| delete_file_key(&data_dir));
    keychain_result?;
    #[cfg(target_os = "linux")]
    file_result?;
    Ok(())
}

/// Loads the SQLCipher hex key from the OS Keychain or creates and stores one if missing.
pub fn load_or_create_keychain_key(service: &str, account: &str) -> Result<String, StorageError> {
    load_or_create_keychain_key_with_flag(service, account).map(|(key, _)| key)
}

fn load_or_create_keychain_key_with_flag(
    service: &str,
    account: &str,
) -> Result<(String, bool), StorageError> {
    let entry =
        keyring::Entry::new(service, account).map_err(|e| StorageError::Keychain(e.to_string()))?;
    if let Some(key) = load_keychain_key(service, account)? {
        return Ok((key, false));
    }
    let key = generate_hex_key();
    entry
        .inner
        .set_password(&key)
        .map_err(|e| StorageError::Keychain(e.to_string()))?;
    Ok((key, true))
}

fn load_keychain_key(service: &str, account: &str) -> Result<Option<String>, StorageError> {
    let entry =
        keyring::Entry::new(service, account).map_err(|e| StorageError::Keychain(e.to_string()))?;
    match entry.inner.get_password() {
        Ok(key) if is_valid_hex_key(&key) => Ok(Some(key)),
        Ok(_) => Err(StorageError::InvalidKey),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(StorageError::Keychain(err.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{
        DraftStore, FallbackDecoderPreference, NewDraft, PruneStats, RetentionConfig, StorageError,
        StorageSettings, ThemePreference, delete_file_key, generate_hex_key,
        load_or_create_file_key, load_settings, read_file_key, save_settings,
    };
    use crate::AppContext;

    fn ctx(app: &str, title: Option<&str>) -> AppContext {
        AppContext {
            app_name: app.to_string(),
            bundle_id: Some(format!("com.example.{app}")),
            window_title: title.map(str::to_string),
        }
    }

    fn temp_db_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("draftback_test_{name}_{nanos}.db"))
    }

    fn temp_data_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "draftback_test_{name}_{}_{}",
            std::process::id(),
            nanos
        ))
    }

    #[test]
    fn file_key_is_created_with_private_permissions_and_reused() {
        let data_dir = temp_data_dir("file_key");
        let db_path = data_dir.join("drafts.db");

        let key = load_or_create_file_key(&data_dir, &db_path).expect("create file key");
        assert_eq!(key.len(), 64);
        assert!(key.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(
            read_file_key(&data_dir.join("vault.key")).expect("read file key"),
            key
        );
        assert_eq!(
            load_or_create_file_key(&data_dir, &db_path).expect("reuse file key"),
            key
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(data_dir.join("vault.key"))
                    .expect("key metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&data_dir)
                    .expect("data directory metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }

        fs::remove_dir_all(&data_dir).expect("remove temporary data directory");
    }

    #[test]
    fn invalid_file_key_is_rejected() {
        let data_dir = temp_data_dir("invalid_key");
        fs::create_dir_all(&data_dir).expect("create temporary data directory");
        let key_path = data_dir.join("vault.key");
        fs::write(&key_path, "not-a-valid-key").expect("write invalid key");

        assert_eq!(read_file_key(&key_path), Err(StorageError::InvalidKey));
        assert_eq!(
            load_or_create_file_key(&data_dir, &data_dir.join("drafts.db")),
            Err(StorageError::InvalidKey)
        );

        fs::remove_dir_all(&data_dir).expect("remove temporary data directory");
    }

    #[test]
    fn existing_database_without_file_key_is_preserved() {
        let data_dir = temp_data_dir("preserve_db");
        fs::create_dir_all(&data_dir).expect("create temporary data directory");
        let db_path = data_dir.join("drafts.db");
        fs::write(&db_path, b"existing database").expect("create existing database");

        let result = load_or_create_file_key(&data_dir, &db_path);
        assert!(matches!(result, Err(StorageError::Keychain(_))));
        assert!(!data_dir.join("vault.key").exists());
        assert_eq!(
            fs::read(&db_path).expect("read existing database"),
            b"existing database"
        );

        fs::remove_dir_all(&data_dir).expect("remove temporary data directory");
    }

    #[test]
    fn delete_file_key_removes_key_and_ignores_missing_key() {
        let data_dir = temp_data_dir("delete_key");
        fs::create_dir_all(&data_dir).expect("create temporary data directory");
        let key_path = data_dir.join("vault.key");
        fs::write(&key_path, generate_hex_key()).expect("write file key");

        delete_file_key(&data_dir).expect("delete file key");
        assert!(!key_path.exists());
        delete_file_key(&data_dir).expect("ignore missing file key");

        fs::remove_dir_all(&data_dir).expect("remove temporary data directory");
    }

    #[test]
    fn encrypts_database_and_rejects_wrong_key() {
        let path = temp_db_path("enc");
        let right_key = generate_hex_key();
        let wrong_key = generate_hex_key();
        let secret = "super_secret_draft_text_for_cipher_check";

        {
            let mut store = DraftStore::open(&path, &right_key, RetentionConfig::default())
                .expect("open encrypted store");
            store
                .save_draft(NewDraft {
                    context: ctx("Notes", Some("Private")),
                    source: "ax".to_string(),
                    raw_text: secret.to_string(),
                    decoded_text: secret.to_string(),
                    input_source_id: None,
                    timestamp_ms: 1_000,
                })
                .expect("save draft");
        }

        let raw_bytes = fs::read(&path).expect("read db file");
        assert!(
            !raw_bytes
                .windows(secret.len())
                .any(|w| w == secret.as_bytes()),
            "plaintext secret leaked into encrypted SQLite file"
        );

        let err = match DraftStore::open(&path, &wrong_key, RetentionConfig::default()) {
            Ok(_) => panic!("wrong key must fail"),
            Err(e) => e,
        };
        assert!(matches!(err, StorageError::Sqlite(_)));

        let reopened = DraftStore::open(&path, &right_key, RetentionConfig::default())
            .expect("reopen with right key");
        let recent = reopened.recent(10).expect("read recent");
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].decoded_text, secret);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn session_upsert_merges_ax_and_appends_fallback() {
        let key = generate_hex_key();
        let retention = RetentionConfig {
            session_merge_window_ms: 5_000,
            ..RetentionConfig::default()
        };
        let mut store = DraftStore::open_in_memory(&key, retention).expect("open memory store");

        let notes = ctx("Notes", Some("Todo"));
        let id1 = store
            .save_draft(NewDraft {
                context: notes.clone(),
                source: "ax".to_string(),
                raw_text: "hello".to_string(),
                decoded_text: "hello".to_string(),
                input_source_id: None,
                timestamp_ms: 1_000,
            })
            .unwrap();
        let id2 = store
            .save_draft(NewDraft {
                context: notes.clone(),
                source: "ax".to_string(),
                raw_text: "hello world".to_string(),
                decoded_text: "hello world".to_string(),
                input_source_id: None,
                timestamp_ms: 3_000,
            })
            .unwrap();
        assert_eq!(id1, id2);

        let f1 = store
            .save_draft(NewDraft {
                context: ctx("Sublime Text", Some("khi chưa ")),
                source: "fallback".to_string(),
                raw_text: "khi chuwa ".to_string(),
                decoded_text: "khi chưa ".to_string(),
                input_source_id: None,
                timestamp_ms: 4_000,
            })
            .unwrap();
        let f2 = store
            .save_draft(NewDraft {
                context: ctx("Sublime Text", Some("khi chưa có từng")),
                source: "fallback".to_string(),
                raw_text: "cos tuwngf".to_string(),
                decoded_text: "có từng".to_string(),
                input_source_id: None,
                timestamp_ms: 6_000,
            })
            .unwrap();
        assert_eq!(f1, f2);

        // Pause >= 3s within merge window inserts a newline so separate messages stay readable.
        let f2_next_line = store
            .save_draft(NewDraft {
                context: ctx("Sublime Text", Some("dong moi")),
                source: "fallback".to_string(),
                raw_text: "ow tooi".to_string(),
                decoded_text: "ơ tôi".to_string(),
                input_source_id: None,
                timestamp_ms: 9_500,
            })
            .unwrap();
        assert_eq!(f2, f2_next_line);

        // Outside the 5s merge window -> new row
        let f3 = store
            .save_draft(NewDraft {
                context: ctx("Sublime Text", Some("phien moi")),
                source: "fallback".to_string(),
                raw_text: "phien moi".to_string(),
                decoded_text: "phiên mới".to_string(),
                input_source_id: None,
                timestamp_ms: 15_000,
            })
            .unwrap();
        assert_ne!(f2, f3);

        let rows = store.recent(10).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].decoded_text, "phiên mới");
        assert_eq!(rows[1].decoded_text, "khi chưa có từng\nơ tôi");
        assert_eq!(rows[1].context.window_title.as_deref(), Some("dong moi"));
        assert_eq!(rows[2].decoded_text, "hello world");
    }

    #[test]
    fn fts5_search_finds_vietnamese_and_handles_special_chars() {
        let key = generate_hex_key();
        let mut store = DraftStore::open_in_memory(&key, RetentionConfig::default())
            .expect("open memory store");

        store
            .save_draft(NewDraft {
                context: ctx("Notes", Some("Kế hoạch")),
                source: "ax".to_string(),
                raw_text: "xin chào việt nam".to_string(),
                decoded_text: "xin chào việt nam".to_string(),
                input_source_id: None,
                timestamp_ms: 1_000,
            })
            .unwrap();
        store
            .save_draft(NewDraft {
                context: ctx("Slack", Some("#random")),
                source: "ax".to_string(),
                raw_text: "meeting at 3pm".to_string(),
                decoded_text: "meeting at 3pm".to_string(),
                input_source_id: None,
                timestamp_ms: 2_000,
            })
            .unwrap();

        let hits = store.search("chào việt", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].context.app_name, "Notes");

        // Punctuation/quotes must not trigger FTS5 syntax errors.
        let safe = store.search("\"hello\": (test)*", 10).unwrap();
        assert!(safe.is_empty());
    }

    #[test]
    fn prunes_expired_and_over_quota_drafts() {
        let key = generate_hex_key();
        let retention = RetentionConfig {
            ttl_ms: 1_000,
            max_total_bytes: 15,
            session_merge_window_ms: 0,
        };
        let mut store = DraftStore::open_in_memory(&key, retention).expect("open memory store");

        store
            .save_draft(NewDraft {
                context: ctx("Notes", Some("1")),
                source: "ax".to_string(),
                raw_text: "old".to_string(),
                decoded_text: "old".to_string(),
                input_source_id: None,
                timestamp_ms: 100,
            })
            .unwrap();
        store
            .save_draft(NewDraft {
                context: ctx("Notes", Some("2")),
                source: "ax".to_string(),
                raw_text: "1234567890".to_string(),
                decoded_text: "1234567890".to_string(),
                input_source_id: None,
                timestamp_ms: 1_500,
            })
            .unwrap();
        store
            .save_draft(NewDraft {
                context: ctx("Notes", Some("3")),
                source: "ax".to_string(),
                raw_text: "abcdefghij".to_string(),
                decoded_text: "abcdefghij".to_string(),
                input_source_id: None,
                timestamp_ms: 1_600,
            })
            .unwrap();

        let stats = store.prune(2_000).unwrap();
        assert_eq!(
            stats,
            PruneStats {
                expired_deleted: 1,
                cap_deleted: 1,
            }
        );

        let remaining = store.recent(10).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].decoded_text, "abcdefghij");
    }

    #[test]
    fn settings_clamp_and_roundtrip_json() {
        let path = temp_db_path("settings_json");
        let extreme = StorageSettings {
            ttl_hours: 0,
            max_disk_mb: 99_999,
            max_ram_cache_mb: 1,
            ignore_option_shortcuts: false,
            show_advanced: true,
            show_dock_icon: true,
            open_at_login: true,
            run_elevated: true,
            auto_update: true,
            theme: ThemePreference::Dark,
            fallback_decoder: FallbackDecoderPreference::Auto,
        };
        save_settings(&path, &extreme).expect("save settings");
        let loaded = load_settings(&path);
        assert_eq!(
            loaded,
            StorageSettings {
                ttl_hours: 1,
                max_disk_mb: 1024,
                max_ram_cache_mb: 2,
                ignore_option_shortcuts: false,
                show_advanced: true,
                show_dock_icon: true,
                open_at_login: true,
                run_elevated: true,
                auto_update: true,
                theme: ThemePreference::Dark,
                fallback_decoder: FallbackDecoderPreference::Auto,
            }
        );

        // Backward compatibility: JSON missing `ignore_option_shortcuts`, `show_advanced`, `theme`, `run_elevated`.
        fs::write(
            &path,
            r#"{"ttl_hours":24,"max_disk_mb":10,"max_ram_cache_mb":8}"#,
        )
        .expect("write legacy json");
        let legacy = load_settings(&path);
        assert!(legacy.ignore_option_shortcuts);
        assert!(!legacy.show_advanced);
        assert!(!legacy.run_elevated);
        assert!(!legacy.auto_update);
        assert_eq!(legacy.theme, ThemePreference::System);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn store_stats_and_clear_all() {
        let key = generate_hex_key();
        let mut store = DraftStore::open_in_memory(&key, RetentionConfig::default())
            .expect("open memory store");
        store.set_sqlite_cache_kb(2048).expect("set cache_size");

        store
            .save_draft(NewDraft {
                context: ctx("Notes", Some("1")),
                source: "ax".to_string(),
                raw_text: "hello".to_string(),
                decoded_text: "hello".to_string(),
                input_source_id: None,
                timestamp_ms: 1_000,
            })
            .unwrap();

        let stats = store.stats().unwrap();
        assert_eq!(stats.draft_count, 1);
        assert_eq!(stats.total_text_bytes, 5);

        let cleared = store.clear_all().unwrap();
        assert_eq!(cleared, 1);
        assert_eq!(store.stats().unwrap().draft_count, 0);
    }

    #[test]
    fn ax_unrelated_input_inserts_new_row_instead_of_overwriting() {
        let key = generate_hex_key();
        let mut store = DraftStore::open_in_memory(&key, RetentionConfig::default())
            .expect("open memory store");
        let siri = ctx("Siri", None);

        let id1 = store
            .save_draft(NewDraft {
                context: siri.clone(),
                source: "ax".to_string(),
                raw_text: "phùng".to_string(),
                decoded_text: "phùng".to_string(),
                input_source_id: None,
                timestamp_ms: 1_000,
            })
            .unwrap();
        // Extending the same query updates in place.
        let id1_ext = store
            .save_draft(NewDraft {
                context: siri.clone(),
                source: "ax".to_string(),
                raw_text: "phùng khánh linh".to_string(),
                decoded_text: "phùng khánh linh".to_string(),
                input_source_id: None,
                timestamp_ms: 2_000,
            })
            .unwrap();
        assert_eq!(id1, id1_ext);

        // Submitting and typing a completely different query starts a new row.
        let id2 = store
            .save_draft(NewDraft {
                context: siri,
                source: "ax".to_string(),
                raw_text: "thời tiết hôm nay".to_string(),
                decoded_text: "thời tiết hôm nay".to_string(),
                input_source_id: None,
                timestamp_ms: 10_000,
            })
            .unwrap();
        assert_ne!(id1, id2);

        let rows = store.recent(10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].decoded_text, "thời tiết hôm nay");
        assert_eq!(rows[1].decoded_text, "phùng khánh linh");
    }

    #[test]
    fn fallback_input_source_splits_sessions_and_settings_roundtrip() {
        let mut store =
            DraftStore::open_in_memory(&generate_hex_key(), RetentionConfig::default()).unwrap();
        let ctx = AppContext {
            app_name: "Sublime Text".to_string(),
            bundle_id: Some("com.sublimetext.4".to_string()),
            window_title: Some("untitled".to_string()),
        };

        let id_en = store
            .save_draft(NewDraft {
                context: ctx.clone(),
                source: "fallback".to_string(),
                raw_text: "food".to_string(),
                decoded_text: "food".to_string(),
                input_source_id: Some("com.apple.keylayout.ABC".to_string()),
                timestamp_ms: 1_000,
            })
            .unwrap();

        let id_vi = store
            .save_draft(NewDraft {
                context: ctx,
                source: "fallback".to_string(),
                raw_text: "xin chaof".to_string(),
                decoded_text: "xin chào".to_string(),
                input_source_id: Some("com.apple.inputmethod.VietnameseIM.Telex".to_string()),
                timestamp_ms: 2_000,
            })
            .unwrap();

        assert_ne!(id_en, id_vi);
        let rows = store.recent(10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].input_source_id.as_deref(),
            Some("com.apple.inputmethod.VietnameseIM.Telex")
        );
        assert_eq!(
            rows[1].input_source_id.as_deref(),
            Some("com.apple.keylayout.ABC")
        );

        let settings = StorageSettings {
            fallback_decoder: FallbackDecoderPreference::Korean,
            ..StorageSettings::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let parsed: StorageSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.fallback_decoder, FallbackDecoderPreference::Korean);
    }

    #[test]
    fn fallback_cross_flush_backspace_trims_previous_chars() {
        let key = generate_hex_key();
        let mut store = DraftStore::open_in_memory(&key, RetentionConfig::default()).unwrap();

        store
            .save_draft(NewDraft {
                context: ctx("Orca", None),
                source: "fallback".to_string(),
                raw_text: "hello mdg".to_string(),
                decoded_text: "hello mdg".to_string(),
                input_source_id: Some("com.apple.keylayout.ABC".to_string()),
                timestamp_ms: 1_000,
            })
            .unwrap();

        store
            .save_draft(NewDraft {
                context: ctx("Orca", None),
                source: "fallback".to_string(),
                raw_text: "\x08\x08\x08dmg".to_string(),
                decoded_text: "\x08\x08\x08dmg".to_string(),
                input_source_id: Some("com.apple.keylayout.ABC".to_string()),
                timestamp_ms: 5_000,
            })
            .unwrap();

        let rows = store.recent(10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].raw_text, "hello dmg");
        assert_eq!(rows[0].decoded_text, "hello dmg");

        store
            .save_draft(NewDraft {
                context: ctx("Orca", None),
                source: "fallback".to_string(),
                raw_text: "\x08\x08\x08\x08".to_string(),
                decoded_text: "\x08\x08\x08\x08".to_string(),
                input_source_id: Some("com.apple.keylayout.ABC".to_string()),
                timestamp_ms: 6_000,
            })
            .unwrap();

        let rows = store.recent(10).unwrap();
        assert_eq!(rows[0].raw_text, "hello");
    }
}
