use serde::{Deserialize, Serialize};

/// Summary of a mail account (one connected provider identity), as returned
/// to the frontend in account lists. Timestamps are tracked by the storage
/// layer and intentionally not part of this wire type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSummary {
    /// Stable account identifier.
    pub id: String,
    /// Primary email address for the account.
    pub email: String,
    /// Optional display name for the account holder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Provider identifier: one of "imap", "gmail", "microsoft". Emayler
    /// and every other hosted provider connect as plain IMAP/SMTP.
    pub provider_id: String,
    /// Account status string, for example "active".
    #[serde(default = "default_status")]
    pub status: String,
    /// Whether this is the default account used when none is selected.
    #[serde(default)]
    pub is_default: bool,
}

fn default_status() -> String {
    "active".to_string()
}

impl Default for AccountSummary {
    fn default() -> Self {
        AccountSummary {
            id: String::new(),
            email: String::new(),
            name: None,
            provider_id: "imap".to_string(),
            status: default_status(),
            is_default: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_summary_camel_case_and_omitted_name() {
        let account = AccountSummary {
            id: "acc-1".to_string(),
            email: "a@example.com".to_string(),
            name: None,
            provider_id: "imap".to_string(),
            status: "active".to_string(),
            is_default: true,
        };
        let json = serde_json::to_string(&account).expect("serialize");
        assert!(json.contains("\"providerId\":\"imap\""), "{json}");
        assert!(json.contains("\"isDefault\":true"), "{json}");
        assert!(
            !json.contains("\"name\""),
            "None name must be omitted: {json}"
        );

        let value: serde_json::Value = serde_json::from_str(&json).expect("parse");
        assert_eq!(value["providerId"], "imap");
        assert_eq!(value["isDefault"], true);

        let roundtrip: AccountSummary = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(roundtrip, account);
    }

    #[test]
    fn account_summary_missing_name_and_status_use_defaults() {
        let parsed: AccountSummary =
            serde_json::from_str(r#"{"id":"x","email":"e@x","providerId":"gmail"}"#)
                .expect("deserialize minimal");
        assert_eq!(parsed.name, None);
        assert_eq!(parsed.status, "active");
        assert!(!parsed.is_default);
    }
}
