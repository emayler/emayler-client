/// Errors returned by the SQLite storage layer. Library code never panics
/// on expected failures; every repository method maps rusqlite and JSON
/// failures into one of these variants.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// The underlying SQLite database returned an error, including
    /// constraint violations and a poisoned connection mutex. The message
    /// is truncated (see MAX_SQLITE_MESSAGE_CHARS) because rusqlite embeds
    /// the full SQL text in some errors (for example a batch past the
    /// 32766-variable ceiling would otherwise produce a ~250KB message).
    #[error("sqlite error: {0}")]
    Sqlite(String),
    /// Serializing or parsing a JSON payload stored in the database failed.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// The requested row (account, thread, outbox entry, ...) does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// Caller supplied input the storage layer refuses, for example an
    /// empty id, an unknown provider id, or an unparseable timestamp.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// The database has an applied migration newer than any migration
    /// this build knows. Opening or writing it could corrupt data created
    /// by a newer OpenMayl, so the storage layer refuses before migrating.
    #[error("database schema version {found} is newer than this build supports (highest supported: {supported})")]
    SchemaTooNew { found: u32, supported: u32 },
    /// Filesystem operation failed while opening or securing the database.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// The internal connection mutex was poisoned by a panicked thread.
    #[error("storage connection lock poisoned")]
    LockPoisoned,
}

/// Result alias used throughout this crate.
pub type StorageResult<T> = Result<T, StorageError>;

/// Maximum length, in characters, of a SQLite message kept in
/// StorageError::Sqlite. Longer messages (rusqlite embeds the full SQL
/// text for errors such as "variable number must be between ?1 and
/// ?32766") are truncated to this many characters plus an ellipsis, so an
/// oversized identity batch yields a bounded, readable error instead of
/// hundreds of kilobytes of placeholder list.
pub const MAX_SQLITE_MESSAGE_CHARS: usize = 200;

/// Truncates text to MAX_SQLITE_MESSAGE_CHARS characters, appending
/// "..." when anything was cut. Character-boundary safe.
fn truncate_sqlite_message(text: &str) -> String {
    if text.chars().count() <= MAX_SQLITE_MESSAGE_CHARS {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(MAX_SQLITE_MESSAGE_CHARS).collect();
    truncated.push_str("...");
    truncated
}

impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> StorageError {
        StorageError::Sqlite(truncate_sqlite_message(&error.to_string()))
    }
}

impl StorageError {
    /// Builds an InvalidInput error from a message.
    pub fn invalid(message: impl Into<String>) -> StorageError {
        StorageError::InvalidInput(message.into())
    }

    /// Builds a NotFound error from an identifier description.
    pub fn not_found(id: impl Into<String>) -> StorageError {
        StorageError::NotFound(id.into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_message_truncation_is_bounded_and_boundary_safe() {
        assert_eq!(truncate_sqlite_message("short"), "short");
        let long: String = "x".repeat(10_000);
        let truncated = truncate_sqlite_message(&long);
        assert_eq!(truncated.chars().count(), MAX_SQLITE_MESSAGE_CHARS + 3);
        assert!(truncated.ends_with("..."));
        // Multi-byte characters are never split.
        let wide: String = "é".repeat(500);
        let truncated_wide = truncate_sqlite_message(&wide);
        assert_eq!(truncated_wide.chars().count(), MAX_SQLITE_MESSAGE_CHARS + 3);
    }
}
