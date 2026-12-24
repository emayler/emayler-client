/// Errors produced by pure domain helpers in this crate (for example folder
/// or category parsing). Storage and protocol failures live in their own
/// crates.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoreError {
    /// Caller supplied a value that is not valid for the requested domain
    /// type, for example an unknown category name.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// A required identifier was empty.
    #[error("missing required field: {0}")]
    MissingField(&'static str),
    /// A lookup by identifier found nothing.
    #[error("not found: {0}")]
    NotFound(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_display_messages() {
        assert_eq!(
            CoreError::InvalidInput("bad folder".to_string()).to_string(),
            "invalid input: bad folder"
        );
        assert_eq!(
            CoreError::MissingField("id").to_string(),
            "missing required field: id"
        );
        assert_eq!(
            CoreError::NotFound("abc".to_string()).to_string(),
            "not found: abc"
        );
    }
}
