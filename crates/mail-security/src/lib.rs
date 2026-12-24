//! Encrypted profile credentials, legacy OS keyring migration, HTML
//! sanitization and log redaction. Never log secrets or write them to SQLite.
/// Log redaction helpers.
pub mod redact;
/// Email HTML sanitization (stage 1).
pub mod sanitize;
/// OS keychain credential storage.
pub mod secrets;

pub use redact::{redact, Sensitive};
pub use sanitize::{is_plain_text, preprocess_email_html, wrap_plain_text, SanitizedEmail};
pub use secrets::{KeychainStore, MemoryStore, PutReceipt, Secret, SecretStore, KEYCHAIN_SERVICE};

/// Errors returned by this crate. Messages never contain secret values,
/// passwords, tokens, or message bodies.
#[derive(Debug, thiserror::Error)]
pub enum SecurityError {
    /// Caller supplied invalid input (for example an empty account id).
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// The platform secure storage could not be accessed at all (for
    /// example the keychain is locked).
    #[error("{0}")]
    KeychainUnavailable(String),
    /// A keychain operation failed for a platform-specific reason. The
    /// message comes from the platform error only, never from the secret.
    #[error("{0}")]
    Keychain(String),
    /// A secret could not be encoded for storage.
    #[error("secret encoding failed")]
    SecretEncoding,
    /// Stored secret bytes are corrupt or in an unknown format.
    #[error("stored secret is corrupt or in an unknown format")]
    CorruptEntry,
    /// The in-memory store lock was poisoned by a panicked thread.
    #[error("secret store lock poisoned")]
    LockPoisoned,
}

/// Result alias used throughout this crate.
pub type SecurityResult<T> = Result<T, SecurityError>;
pub mod vault;
