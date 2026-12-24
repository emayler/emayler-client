use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::CoreError;

/// A mail folder. System folders serialize to the exact upstream folder id
/// strings ("inbox", "sent", "draft", "trash", "archive", "spam",
/// "starred"); a custom folder wraps the raw folder/mailbox name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum Folder {
    /// Inbox folder.
    #[default]
    Inbox,
    /// Sent folder.
    Sent,
    /// Drafts folder.
    Draft,
    /// Trash folder (upstream also calls this "bin"; see FromStr).
    Trash,
    /// Archive folder.
    Archive,
    /// Spam folder.
    Spam,
    /// Starred (flagged) messages pseudo-folder.
    Starred,
    /// Any other folder, identified by its raw name or mailbox id.
    Custom(String),
}

impl Folder {
    /// All built-in system folders, in canonical display order.
    pub fn system_folders() -> [Folder; 7] {
        [
            Folder::Inbox,
            Folder::Sent,
            Folder::Draft,
            Folder::Trash,
            Folder::Archive,
            Folder::Spam,
            Folder::Starred,
        ]
    }

    /// The upstream folder id string for this folder.
    pub fn as_str(&self) -> &str {
        match self {
            Folder::Inbox => "inbox",
            Folder::Sent => "sent",
            Folder::Draft => "draft",
            Folder::Trash => "trash",
            Folder::Archive => "archive",
            Folder::Spam => "spam",
            Folder::Starred => "starred",
            Folder::Custom(name) => name.as_str(),
        }
    }

    /// Whether this is a built-in system folder (not Custom).
    pub fn is_system(&self) -> bool {
        !matches!(self, Folder::Custom(_))
    }

    /// Parses a folder id string. Matching is case-insensitive for system
    /// folders; "bin" is an upstream alias for Trash. Unknown non-empty
    /// strings become Custom folders preserving the original text.
    pub fn parse(value: &str) -> Result<Folder, CoreError> {
        Folder::from_str(value)
    }
}

impl fmt::Display for Folder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Folder {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Folder, CoreError> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidInput(
                "folder name must not be empty".to_string(),
            ));
        }
        Ok(match trimmed.to_ascii_lowercase().as_str() {
            "inbox" => Folder::Inbox,
            "sent" => Folder::Sent,
            "draft" | "drafts" => Folder::Draft,
            "trash" | "bin" => Folder::Trash,
            "archive" => Folder::Archive,
            "spam" | "junk" => Folder::Spam,
            "starred" => Folder::Starred,
            _ => Folder::Custom(trimmed.to_string()),
        })
    }
}

impl Serialize for Folder {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Folder {
    fn deserialize<D>(deserializer: D) -> Result<Folder, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        Folder::from_str(&text).map_err(serde::de::Error::custom)
    }
}

/// One mailbox on a provider account, with its sync state. Mirrors the
/// storage mailboxes table in docs/DATA_CONTRACTS.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mailbox {
    /// Stable mailbox identifier.
    pub id: String,
    /// Owning account identifier.
    pub account_id: String,
    /// Provider mailbox name, for example "INBOX" or "Sent".
    pub name: String,
    /// Hierarchy delimiter, for example "." or "/". Omitted when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delimiter: Option<String>,
    /// IMAP SPECIAL-USE attribute, for example "\\Inbox". Omitted when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub special_use: Option<String>,
    /// IMAP UIDVALIDITY value; changes invalidate all remembered UIDs.
    pub uidvalidity: u64,
    /// Highest UID processed by the last completed sync.
    #[serde(default)]
    pub last_uid: u64,
    /// ISO 8601 timestamp of the last completed sync. Omitted when never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync_at: Option<String>,
}

impl Mailbox {
    /// Creates a new mailbox record with zeroed sync state.
    pub fn new(
        id: impl Into<String>,
        account_id: impl Into<String>,
        name: impl Into<String>,
        uidvalidity: u64,
    ) -> Self {
        Mailbox {
            id: id.into(),
            account_id: account_id.into(),
            name: name.into(),
            delimiter: None,
            special_use: None,
            uidvalidity,
            last_uid: 0,
            last_sync_at: None,
        }
    }

    /// The system folder this mailbox maps to via its SPECIAL-USE attribute
    /// or, failing that, its name. Custom names map to Folder::Custom.
    pub fn folder(&self) -> Folder {
        let haystack = format!(
            "{} {}",
            self.special_use.as_deref().unwrap_or(""),
            self.name
        )
        .to_ascii_lowercase();
        for (needle, folder) in [
            ("inbox", Folder::Inbox),
            ("sent", Folder::Sent),
            ("draft", Folder::Draft),
            ("trash", Folder::Trash),
            ("archive", Folder::Archive),
            ("junk", Folder::Spam),
            ("spam", Folder::Spam),
        ] {
            if haystack.contains(needle) {
                return folder;
            }
        }
        Folder::Custom(self.name.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_as_str_matches_upstream_ids() {
        assert_eq!(Folder::Inbox.as_str(), "inbox");
        assert_eq!(Folder::Sent.as_str(), "sent");
        assert_eq!(Folder::Draft.as_str(), "draft");
        assert_eq!(Folder::Trash.as_str(), "trash");
        assert_eq!(Folder::Archive.as_str(), "archive");
        assert_eq!(Folder::Spam.as_str(), "spam");
        assert_eq!(Folder::Starred.as_str(), "starred");
        assert_eq!(Folder::Custom("Work".to_string()).as_str(), "Work");
    }

    #[test]
    fn folder_serde_is_plain_string() {
        assert_eq!(
            serde_json::to_string(&Folder::Inbox).expect("serialize"),
            "\"inbox\""
        );
        assert_eq!(
            serde_json::to_string(&Folder::Custom("Work".into())).expect("serialize"),
            "\"Work\""
        );
        let parsed: Folder = serde_json::from_str("\"trash\"").expect("deserialize");
        assert_eq!(parsed, Folder::Trash);
        let custom: Folder = serde_json::from_str("\"Projects\"").expect("deserialize");
        assert_eq!(custom, Folder::Custom("Projects".to_string()));
    }

    #[test]
    fn folder_parse_case_insensitive_and_bin_alias() {
        assert_eq!(Folder::parse("INBOX").expect("parse"), Folder::Inbox);
        assert_eq!(Folder::parse(" bin ").expect("parse"), Folder::Trash);
        assert_eq!(
            Folder::parse("Projects").expect("parse"),
            Folder::Custom("Projects".to_string())
        );
        assert!(Folder::parse("").is_err());
        assert_eq!(Folder::Inbox.to_string(), "inbox");
    }

    #[test]
    fn mailbox_camel_case_and_folder_mapping() {
        let mut mailbox = Mailbox::new("mb-1", "acc-1", "Inbox", 1001);
        mailbox.special_use = Some("\\Inbox".to_string());
        mailbox.delimiter = Some(".".to_string());
        mailbox.last_uid = 77;
        mailbox.last_sync_at = Some("2026-01-01T00:00:00Z".to_string());
        let json = serde_json::to_string(&mailbox).expect("serialize mailbox");
        assert!(json.contains("\"accountId\":\"acc-1\""), "{json}");
        assert!(json.contains("\"specialUse\":\"\\\\Inbox\""), "{json}");
        assert!(json.contains("\"uidvalidity\":1001"), "{json}");
        assert!(json.contains("\"lastUid\":77"), "{json}");
        assert!(
            json.contains("\"lastSyncAt\":\"2026-01-01T00:00:00Z\""),
            "{json}"
        );
        assert_eq!(mailbox.folder(), Folder::Inbox);

        let sent = Mailbox::new("mb-2", "acc-1", "Sent Mail", 5);
        assert_eq!(sent.folder(), Folder::Sent);
        let plain = Mailbox::new("mb-3", "acc-1", "Projects", 5);
        assert_eq!(plain.folder(), Folder::Custom("Projects".to_string()));
    }
}
