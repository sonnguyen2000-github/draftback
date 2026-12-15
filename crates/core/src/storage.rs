//! Encrypted local draft storage using SQLite + FTS5 + SQLCipher + OS Keychain.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};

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
    pub byte_len: usize,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Summary of rows deleted during a `prune` pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PruneStats {
    pub expired_deleted: usize,
    pub cap_deleted: usize,
}

/// Encrypted SQLite + FTS5 draft store.
pub struct DraftStore {
    conn: Connection,
    retention: RetentionConfig,
}

impl DraftStore {
    /// Opens (or creates) an encrypted database at `path` using the 64-hex-char `hex_key`.
    pub fn open(
        path: impl AsRef<Path>,
        hex_key: &str,
        retention: RetentionConfig,
    ) -> Result<Self, StorageError> {
        let conn = Connection::open(path.as_ref())?;
        Self::init_connection(conn, hex_key, retention)
    }

    /// Opens an encrypted in-memory database (primarily for tests).
    pub fn open_in_memory(hex_key: &str, retention: RetentionConfig) -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn, hex_key, retention)
    }

    /// Opens the default per-user database using a key stored in the OS Keychain.
    pub fn open_default(retention: RetentionConfig) -> Result<Self, StorageError> {
        let path = default_db_path()?;
        let hex_key = load_or_create_keychain_key(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT)?;
        Self::open(path, &hex_key, retention)
    }

    fn init_connection(
        conn: Connection,
        hex_key: &str,
        retention: RetentionConfig,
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

        Ok(Self { conn, retention })
    }

    /// Saves a draft, merging into an active session row within `session_merge_window_ms`.
    pub fn save_draft(&mut self, draft: NewDraft) -> Result<i64, StorageError> {
        let cutoff = draft
            .timestamp_ms
            .saturating_sub(self.retention.session_merge_window_ms);

        let existing: Option<(i64, String, String)> = self
            .conn
            .query_row(
                "SELECT id, raw_text, decoded_text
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
                    i64::try_from(cutoff).unwrap_or(i64::MAX),
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;

        let ts = i64::try_from(draft.timestamp_ms).unwrap_or(i64::MAX);

        if let Some((id, prev_raw, prev_decoded)) = existing {
            let (new_raw, new_decoded) = if draft.source == "ax" {
                (draft.raw_text, draft.decoded_text)
            } else {
                (
                    join_non_empty(&prev_raw, &draft.raw_text),
                    join_non_empty(&prev_decoded, &draft.decoded_text),
                )
            };
            let byte_len = i64::try_from(new_raw.len().max(new_decoded.len())).unwrap_or(i64::MAX);

            self.conn.execute(
                "UPDATE drafts
                 SET raw_text = ?1, decoded_text = ?2, byte_len = ?3, updated_at_ms = ?4
                 WHERE id = ?5",
                params![new_raw, new_decoded, byte_len, ts, id],
            )?;
            Ok(id)
        } else {
            let byte_len =
                i64::try_from(draft.raw_text.len().max(draft.decoded_text.len())).unwrap_or(i64::MAX);

            self.conn.execute(
                "INSERT INTO drafts (
                     app_name, bundle_id, window_title, source,
                     raw_text, decoded_text, byte_len, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    draft.context.app_name,
                    draft.context.bundle_id,
                    draft.context.window_title,
                    draft.source,
                    draft.raw_text,
                    draft.decoded_text,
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
        let ttl_cutoff = i64::try_from(now_ms.saturating_sub(self.retention.ttl_ms)).unwrap_or(i64::MAX);
        let expired_deleted = self
            .conn
            .execute("DELETE FROM drafts WHERE updated_at_ms < ?1", params![ttl_cutoff])?;

        let mut cap_deleted = 0usize;
        let max_bytes = i64::try_from(self.retention.max_total_bytes).unwrap_or(i64::MAX);
        let mut total_bytes: i64 =
            self.conn
                .query_row("SELECT COALESCE(SUM(byte_len), 0) FROM drafts", [], |r| r.get(0))?;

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

        Ok(PruneStats {
            expired_deleted,
            cap_deleted,
        })
    }

    /// Returns the most recently updated drafts, newest first.
    pub fn recent(&self, limit: usize) -> Result<Vec<DraftRecord>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, app_name, bundle_id, window_title, source,
                    raw_text, decoded_text, byte_len, created_at_ms, updated_at_ms
             FROM drafts
             ORDER BY updated_at_ms DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![i64::try_from(limit).unwrap_or(100)], row_to_record)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StorageError::from)
    }

    /// Searches drafts via FTS5 (`unicode61`) with sanitized prefix matching.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<DraftRecord>, StorageError> {
        let Some(fts_query) = sanitize_fts_query(query) else {
            return self.recent(limit);
        };

        let mut stmt = self.conn.prepare(
            "SELECT d.id, d.app_name, d.bundle_id, d.window_title, d.source,
                    d.raw_text, d.decoded_text, d.byte_len, d.created_at_ms, d.updated_at_ms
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
        rows.collect::<Result<Vec<_>, _>>().map_err(StorageError::from)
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
        byte_len: usize::try_from(row.get::<_, i64>(7)?.max(0)).unwrap_or(0),
        created_at_ms: u64::try_from(row.get::<_, i64>(8)?.max(0)).unwrap_or(0),
        updated_at_ms: u64::try_from(row.get::<_, i64>(9)?.max(0)).unwrap_or(0),
    })
}

fn join_non_empty(prev: &str, next: &str) -> String {
    if prev.is_empty() {
        next.to_string()
    } else if next.is_empty() {
        prev.to_string()
    } else {
        format!("{prev}\n{next}")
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

/// Returns the default per-user SQLite database path and ensures its parent directory exists.
pub fn default_db_path() -> Result<PathBuf, StorageError> {
    let dirs = ProjectDirs::from("com", "draftback", "draftback")
        .ok_or_else(|| StorageError::Io("cannot resolve user data directory".to_string()))?;
    let data_dir = dirs.data_local_dir();
    fs::create_dir_all(data_dir).map_err(|e| StorageError::Io(e.to_string()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700));
    }

    Ok(data_dir.join("drafts.db"))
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

/// Loads the SQLCipher hex key from the OS Keychain or creates and stores one if missing.
pub fn load_or_create_keychain_key(service: &str, account: &str) -> Result<String, StorageError> {
    let entry =
        keyring::Entry::new(service, account).map_err(|e| StorageError::Keychain(e.to_string()))?;
    match entry.inner.get_password() {
        Ok(key) if is_valid_hex_key(&key) => Ok(key),
        Ok(_) => Err(StorageError::InvalidKey),
        Err(keyring::Error::NoEntry) => {
            let key = generate_hex_key();
            entry
                .inner
                .set_password(&key)
                .map_err(|e| StorageError::Keychain(e.to_string()))?;
            Ok(key)
        }
        Err(err) => Err(StorageError::Keychain(err.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{DraftStore, NewDraft, PruneStats, RetentionConfig, StorageError, generate_hex_key};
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
                    timestamp_ms: 1_000,
                })
                .expect("save draft");
        }

        let raw_bytes = fs::read(&path).expect("read db file");
        assert!(
            !raw_bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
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
                timestamp_ms: 1_000,
            })
            .unwrap();
        let id2 = store
            .save_draft(NewDraft {
                context: notes.clone(),
                source: "ax".to_string(),
                raw_text: "hello world".to_string(),
                decoded_text: "hello world".to_string(),
                timestamp_ms: 3_000,
            })
            .unwrap();
        assert_eq!(id1, id2);

        let sublime = ctx("Sublime Text", Some("scratch"));
        let f1 = store
            .save_draft(NewDraft {
                context: sublime.clone(),
                source: "fallback".to_string(),
                raw_text: "dong 1".to_string(),
                decoded_text: "dòng 1".to_string(),
                timestamp_ms: 4_000,
            })
            .unwrap();
        let f2 = store
            .save_draft(NewDraft {
                context: sublime.clone(),
                source: "fallback".to_string(),
                raw_text: "dong 2".to_string(),
                decoded_text: "dòng 2".to_string(),
                timestamp_ms: 6_000,
            })
            .unwrap();
        assert_eq!(f1, f2);

        // Outside the 5s merge window -> new row
        let f3 = store
            .save_draft(NewDraft {
                context: sublime,
                source: "fallback".to_string(),
                raw_text: "phien moi".to_string(),
                decoded_text: "phiên mới".to_string(),
                timestamp_ms: 15_000,
            })
            .unwrap();
        assert_ne!(f2, f3);

        let rows = store.recent(10).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].decoded_text, "phiên mới");
        assert_eq!(rows[1].decoded_text, "dòng 1\ndòng 2");
        assert_eq!(rows[2].decoded_text, "hello world");
    }

    #[test]
    fn fts5_search_finds_vietnamese_and_handles_special_chars() {
        let key = generate_hex_key();
        let mut store =
            DraftStore::open_in_memory(&key, RetentionConfig::default()).expect("open memory store");

        store
            .save_draft(NewDraft {
                context: ctx("Notes", Some("Kế hoạch")),
                source: "ax".to_string(),
                raw_text: "xin chào việt nam".to_string(),
                decoded_text: "xin chào việt nam".to_string(),
                timestamp_ms: 1_000,
            })
            .unwrap();
        store
            .save_draft(NewDraft {
                context: ctx("Slack", Some("#random")),
                source: "ax".to_string(),
                raw_text: "meeting at 3pm".to_string(),
                decoded_text: "meeting at 3pm".to_string(),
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
                timestamp_ms: 100,
            })
            .unwrap();
        store
            .save_draft(NewDraft {
                context: ctx("Notes", Some("2")),
                source: "ax".to_string(),
                raw_text: "1234567890".to_string(),
                decoded_text: "1234567890".to_string(),
                timestamp_ms: 1_500,
            })
            .unwrap();
        store
            .save_draft(NewDraft {
                context: ctx("Notes", Some("3")),
                source: "ax".to_string(),
                raw_text: "abcdefghij".to_string(),
                decoded_text: "abcdefghij".to_string(),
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
}
