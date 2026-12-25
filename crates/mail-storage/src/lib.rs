//! SQLite persistence layer for the OpenMayl Rust engine: schema, migrations,
//! repositories, and FTS5 maintenance.
//!
//! The API is fully synchronous (rusqlite); the Tauri layer is expected to
//! call it from blocking threads. One `Storage` owns one connection behind
//! a mutex, with WAL journaling, NORMAL synchronous mode, and foreign-key
//! enforcement enabled. Secrets are never stored here (OS keychain only).

/// Account, IMAP settings, mailbox, and settings repositories.
pub mod accounts;
/// Draft repositories.
pub mod drafts;
pub use drafts::{
    draft_matches_server_ref, merge_draft_folder_rows, normalize_rfc_id, DraftFamily,
    ServerDraftRef,
};
/// Storage error type.
pub mod error;
/// Persistent user/system label repository (migration 0004).
pub mod labels;
/// Message and thread repositories, including FTS5 search and listing.
pub mod messages;
/// Per-thread note repository (migration 0005).
pub mod notes;
/// Offline outbox queue.
pub mod outbox;
/// Stored record types exchanged with repositories.
pub mod records;
/// Schema migrations.
pub mod schema;
/// Stored thread-summary backfill queries.
pub mod summaries;
/// Folder sync state, new-mail queue, and sync message helpers (migration 0002).
pub mod sync_state;
/// Per-account email template repository (migration 0005).
pub mod templates;
/// Storage accounting, cache clearing, notification candidates.
pub mod usage;
pub use usage::{NewMailCandidate, StorageUsage};

/// Ignored size/timing harness (tests only).
#[cfg(test)]
mod perf_harness;

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

pub use error::{StorageError, StorageResult};
pub use outbox::{EnqueueMeta, SCHEDULED_MARK};
pub use records::{
    AccountRecord, DraftRecord, ImapSettings, IngestMessage, LabelRecord, MessageBlobRecord,
    MessageRecord, NoteRecord, NoteReorderUpdate, OutboxEntry, StoredThreadMessageRef,
    StoredThreadSummary, TemplateRecord, UnifiedInboxPage,
};
pub use schema::{Migration, MIGRATIONS};
pub use sync_state::FolderSyncStateRecord;

/// Synchronous SQLite storage handle. All repository methods take `&self`
/// and lock the single connection internally, so a `Storage` can be shared
/// (for example behind an `Arc`) across blocking threads.
pub struct Storage {
    conn: Mutex<Connection>,
}

impl Storage {
    /// Opens (creating if needed) the database at `path`, enables WAL +
    /// foreign keys, and applies any pending migrations.
    pub fn open(path: impl AsRef<Path>) -> StorageResult<Storage> {
        let path = path.as_ref();
        // Harden the database file before SQLite writes to it, then
        // re-harden it and any WAL/SHM sidecars after WAL is enabled.
        let mut conn = Connection::open(path)?;
        harden_database_files(path)?;
        schema::ensure_compatible(&conn)?;
        Self::configure(&mut conn)?;
        harden_database_files(path)?;
        schema::run_migrations(&mut conn)?;
        Self::analyze_if_missing(&conn)?;
        let storage = Storage {
            conn: Mutex::new(conn),
        };
        // Backfill outbox recovery columns on pre-0008 rows so legacy
        // queued jobs stay listable/recoverable after upgrade.
        storage.repair_outbox_columns()?;
        // An undo-send window cannot outlive the process: park leftovers.
        storage.park_held_sends()?;
        harden_database_files(path)?;
        Ok(storage)
    }

    /// Opens a private in-memory database with the full schema applied.
    /// Intended for tests and ephemeral tooling.
    pub fn open_in_memory() -> StorageResult<Storage> {
        let mut conn = Connection::open_in_memory()?;
        schema::ensure_compatible(&conn)?;
        Self::configure(&mut conn)?;
        schema::run_migrations(&mut conn)?;
        Self::analyze_if_missing(&conn)?;
        Ok(Storage {
            conn: Mutex::new(conn),
        })
    }

    /// One-time planner statistics: without sqlite_stat1 the planner
    /// picks full-account scans for thread assembly (
    /// 7.48ms -> 0.018ms/query after ANALYZE at 10k messages). Runs only
    /// when statistics for `messages` are absent; the sync engine
    /// refreshes them after bulk ingest via `analyze_messages`.
    fn analyze_if_missing(conn: &Connection) -> StorageResult<()> {
        let stat_exists: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='sqlite_stat1'",
            [],
            |row| row.get(0),
        )?;
        if !stat_exists {
            // ANALYZE creates sqlite_stat1 — required on fresh DBs, else
            // the planner misses the FTS-first search plan for 300-500x.
            conn.execute_batch("ANALYZE messages")?;
            return Ok(());
        }
        let has_stats: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_stat1 WHERE tbl = 'messages'",
            [],
            |row| row.get(0),
        )?;
        if !has_stats {
            conn.execute_batch("ANALYZE messages")?;
        }
        Ok(())
    }

    /// Refreshes planner statistics for the messages table (called by
    /// the sync engine after a run that fetched new mail).
    pub fn analyze_messages(&self) -> StorageResult<()> {
        let conn = self.lock()?;
        conn.execute_batch("ANALYZE messages")?;
        Ok(())
    }

    fn configure(conn: &mut Connection) -> StorageResult<()> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        // Read-path tuning for a typically 10-100 MB local database:
        // a 32 MiB page cache (negative = KiB) keeps the hot working
        // set resident, mmap avoids a copy through the page cache for
        // reads, MEMORY temp tables keep sorts off disk, and a 1000-page
        // (~4 MiB) autocheckpoint bounds WAL growth between checkpoints
        // instead of letting a long sync session grow it unbounded.
        conn.pragma_update(None, "cache_size", -32768)?;
        conn.pragma_update(None, "mmap_size", 67108864)?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "wal_autocheckpoint", 1000)?;
        Ok(())
    }

    /// Locks the connection, mapping a poisoned mutex to LockPoisoned.
    pub(crate) fn lock(&self) -> StorageResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn.lock().map_err(|_| StorageError::LockPoisoned)
    }

    /// Highest applied schema version for this database (0 before any
    /// migration; current schema version after open on this build).
    pub fn schema_version(&self) -> StorageResult<u32> {
        let conn = self.lock()?;
        schema::schema_version(&conn)
    }
}

#[cfg(unix)]
fn set_owner_only_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Restricts the SQLite database and its WAL/SHM sidecars to 0600 on Unix.
/// Sidecars that do not exist yet are ignored.
#[cfg(unix)]
fn harden_database_files(path: &Path) -> StorageResult<()> {
    set_owner_only_mode(path, 0o600)?;
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        set_owner_only_mode(Path::new(&sidecar), 0o600)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn harden_database_files(_path: &Path) -> StorageResult<()> {
    Ok(())
}

/// Current time as an ISO 8601 UTC string with a "Z" suffix, at second
/// precision. Used for rows whose timestamps the caller did not supply.
pub fn now_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    format_iso8601_utc(secs)
}

/// Formats epoch seconds as "YYYY-MM-DDTHH:MM:SSZ" in UTC.
pub fn format_iso8601_utc(epoch_seconds: i64) -> String {
    let days = epoch_seconds.div_euclid(86_400);
    let secs_of_day = epoch_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Parses an ISO 8601 timestamp at second precision into epoch seconds
/// (UTC). Accepts a "T" or space separator, optional fractional seconds
/// (truncated), and an optional "Z" or "+HH:MM"/"-HH:MM" UTC offset.
/// Returns InvalidInput for anything else.
pub fn parse_iso8601_seconds(value: &str) -> StorageResult<i64> {
    let trimmed = value.trim();
    let err = || StorageError::InvalidInput(format!("unparseable ISO8601 timestamp: {value}"));
    if trimmed.len() < 19 {
        return Err(err());
    }
    let bytes = trimmed.as_bytes();
    let num = |start: usize, len: usize| -> StorageResult<i64> {
        trimmed
            .get(start..start + len)
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(err)
    };
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !(bytes.get(10) == Some(&b'T') || bytes.get(10) == Some(&b' '))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return Err(err());
    }
    let year = num(0, 4)?;
    let month = num(5, 2)?;
    let day = num(8, 2)?;
    let hour = num(11, 2)?;
    let minute = num(14, 2)?;
    let second = num(17, 2)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return Err(err());
    }
    let mut rest = &trimmed[19..];
    // Optional fractional seconds.
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.take_while(|c: char| c.is_ascii_digit());
        if digits.is_empty() {
            return Err(err());
        }
        rest = &frac[digits.len()..];
    }
    let mut offset_seconds: i64 = 0;
    if !rest.is_empty() && rest != "Z" && rest != "z" {
        let sign: i64 = match rest.chars().next() {
            Some('+') => 1,
            Some('-') => -1,
            _ => return Err(err()),
        };
        let body = &rest[1..];
        let (oh, om) = match body.split_once(':') {
            Some((h, m)) => (
                h.parse::<i64>().map_err(|_| err())?,
                m.parse::<i64>().map_err(|_| err())?,
            ),
            None => {
                // is_ascii guard: [..2] slicing panics on multibyte offsets
                // like "€x" (panic=abort; reachable via snooze wakeAt).
                if body.len() == 4 && body.is_ascii() {
                    (
                        body[..2].parse::<i64>().map_err(|_| err())?,
                        body[2..].parse::<i64>().map_err(|_| err())?,
                    )
                } else {
                    return Err(err());
                }
            }
        };
        if oh > 23 || om > 59 {
            return Err(err());
        }
        offset_seconds = sign * (oh * 3600 + om * 60);
    }
    let days = days_from_civil(year, month, day);
    Ok(days * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds)
}

// Howard Hinnant's civil calendar algorithms (public domain formulas).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y_in: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y_in - 1 } else { y_in };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

trait TakeWhileDigits {
    fn take_while(&self, pred: impl Fn(char) -> bool) -> &str;
}

impl TakeWhileDigits for str {
    fn take_while(&self, pred: impl Fn(char) -> bool) -> &str {
        let mut end = 0;
        for (i, c) in self.char_indices() {
            if pred(c) {
                end = i + c.len_utf8();
            } else {
                break;
            }
        }
        &self[..end]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_round_trip_and_offsets() {
        assert_eq!(format_iso8601_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            parse_iso8601_seconds("1970-01-01T00:00:00Z").expect("parse epoch"),
            0
        );
        assert_eq!(
            parse_iso8601_seconds("2026-01-02T03:04:05Z").expect("parse"),
            parse_iso8601_seconds("2026-01-02T05:04:05+02:00").expect("parse offset")
        );
        assert_eq!(
            format_iso8601_utc(parse_iso8601_seconds("2026-01-02T03:04:05.999Z").expect("frac")),
            "2026-01-02T03:04:05Z"
        );
        for bad in ["", "2026-01-02", "not a date", "2026-13-02T00:00:00Z"] {
            assert!(parse_iso8601_seconds(bad).is_err(), "should reject {bad:?}");
        }
        // Audit R2 P1: multibyte no-colon offsets must error, not panic.
        for bad in [
            "2026-01-01T00:00:00+€x",
            "2026-01-01T00:00:00+éé",
            "2026-01-01T00:00:00-€€",
        ] {
            assert!(parse_iso8601_seconds(bad).is_err(), "should reject {bad:?}");
        }
        let now = now_iso8601();
        assert!(now.ends_with('Z') && now.len() == 20, "now={now}");
        assert!(parse_iso8601_seconds(&now).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn database_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("emayl.db");
        let storage = Storage::open(&db).expect("open database");
        let mode = |path: &Path| {
            std::fs::metadata(path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode(&db), 0o600);
        for suffix in ["-wal", "-shm"] {
            let mut sidecar = db.as_os_str().to_os_string();
            sidecar.push(suffix);
            let sidecar = std::path::PathBuf::from(sidecar);
            assert!(sidecar.exists(), "{} should exist", sidecar.display());
            assert_eq!(mode(&sidecar), 0o600);
        }
        drop(storage);
    }
}
