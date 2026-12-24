//! Error types for the protocol crate.

/// Errors returned by mail-protocol operations.
#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    /// Plaintext (non-TLS) transport was requested outside tests.
    /// Per docs/SECURITY_MODEL upstream behaviour: refused at the API level.
    #[error("plaintext transport refused by policy")]
    PlaintextRefused,
    /// Authentication failed or was rejected by the server.
    #[error("authentication failed: {0}")]
    Auth(String),
    /// Connection-level failure (DNS, TCP, TLS handshake).
    #[error("connection error: {0}")]
    Connection(String),
    /// A bounded operation exceeded its client-side deadline; the
    /// connection is dropped and the caller must reconnect.
    #[error("operation timed out: {0}")]
    Timeout(String),
    /// The server returned NO/BAD or an unexpected protocol response.
    #[error("protocol error: {0}")]
    Command(String),
    /// The message was definitely NOT accepted: an explicit negative
    /// SMTP reply (4xx/5xx) to a command, a TLS failure before any
    /// DATA, or a client-side refusal — raised only from structured
    /// lettre error kinds, never guessed from message text. Callers
    /// may safely retry/restore sends failing this way.
    #[error("message not accepted: {0}")]
    Rejected(String),
    /// The server permanently refused the message (explicit 5xx reply
    /// other than a recipient rejection raised separately, e.g. a 554
    /// to MAIL/DATA). Retrying the same envelope unchanged cannot
    /// succeed; the caller must surface it for the user. Raised only
    /// from structured lettre error kinds, never guessed from text.
    #[error("message permanently rejected: {0}")]
    PermanentRejected(String),
    /// A message could not be parsed or built.
    #[error("mime error: {0}")]
    Mime(String),
    /// Caller supplied invalid input.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// An operation the server does not support.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// I/O error surfaced from the underlying transport.
    #[error("io error: {0}")]
    Io(String),
}

impl From<std::io::Error> for ProtocolError {
    fn from(err: std::io::Error) -> Self {
        ProtocolError::Io(err.to_string())
    }
}

impl From<async_imap::error::Error> for ProtocolError {
    fn from(err: async_imap::error::Error) -> Self {
        match err {
            async_imap::error::Error::No(msg) | async_imap::error::Error::Bad(msg) => {
                ProtocolError::Command(msg)
            }
            async_imap::error::Error::Io(io) => ProtocolError::Io(io.to_string()),
            async_imap::error::Error::ConnectionLost => {
                ProtocolError::Connection("connection lost".to_string())
            }
            other => ProtocolError::Command(other.to_string()),
        }
    }
}

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, ProtocolError>;
