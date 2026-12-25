use serde::{Deserialize, Serialize};

use crate::attachment::Attachment;
use crate::label::Tag;

/// A message participant (sender, recipient). The display "name" is
/// optional upstream and is omitted from JSON when absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct Participant {
    /// Optional display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Email address.
    pub email: String,
}

impl Participant {
    /// Creates a participant with only an email address.
    pub fn from_email(email: impl Into<String>) -> Self {
        Participant {
            name: None,
            email: email.into(),
        }
    }

    /// Creates a participant with a display name and an email address.
    pub fn new(name: impl Into<String>, email: impl Into<String>) -> Self {
        Participant {
            name: Some(name.into()),
            email: email.into(),
        }
    }
}

/// One parsed message inside a thread. Field-for-field mirror of upstream
/// ParsedMessageSchema (docs/DATA_CONTRACTS.md section ParsedMessage).
///
/// Option semantics follow upstream zod precisely: fields upstream declares
/// optional (connectionId, listUnsubscribe, decodedBody, references,
/// inReplyTo, replyTo, messageId, threadId, attachments, isDraft,
/// isEmaylSuggestion) are omitted when `None`; fields upstream declares
/// nullable (cc, bcc) serialize as JSON `null` when `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct ParsedMessage {
    /// Stable message id. For IMAP this is a folder-uidvalidity/uid key.
    pub id: String,
    /// Owning connection/account id, when known. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    /// Display title: sender name or email, used by list rows.
    pub title: String,
    /// Message subject (may be empty).
    pub subject: String,
    /// Label/folder/category markers on this message.
    pub tags: Vec<Tag>,
    /// Sender of the message.
    pub sender: Participant,
    /// Primary recipients.
    pub to: Vec<Participant>,
    /// Cc recipients. Upstream nullable: serializes as `null` when `None`.
    #[serde(default)]
    pub cc: Option<Vec<Participant>>,
    /// Bcc recipients. Upstream nullable: serializes as `null` when `None`.
    #[serde(default)]
    pub bcc: Option<Vec<Participant>>,
    /// Whether the message arrived over TLS.
    pub tls: bool,
    /// List-Unsubscribe header value, when present. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_unsubscribe: Option<String>,
    /// List-Unsubscribe-Post header value, when present. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_unsubscribe_post: Option<String>,
    /// Reception timestamp as an ISO 8601 string.
    pub received_on: String,
    /// Whether the message is unread.
    pub unread: bool,
    /// Raw body: plain text or sanitized HTML, provider-dependent.
    pub body: String,
    /// Sanitized HTML ready to render, serialized as "processedHtml".
    pub processed_html: String,
    /// Upstream blob URL field. OpenMayl uses a custom scheme or empty string.
    pub blob_url: String,
    /// Plain-text fallback body, when available. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decoded_body: Option<String>,
    /// RFC 5322 References header value, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<String>,
    /// RFC 5322 In-Reply-To header value, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    /// RFC 5322 Reply-To header value, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// RFC 5322 Message-ID header value, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// Thread this message belongs to, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Attachments on this message, when materialized. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<Attachment>>,
    /// Whether this message is a draft. Omitted when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_draft: Option<bool>,
    /// Whether this is an untouched automatic suggestion draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_emayl_suggestion: Option<bool>,
}

impl ParsedMessage {
    /// Number of recipients used for group-thread detection: "to" plus "cc"
    /// plus "bcc" counts, matching upstream toThreadListSummary.
    pub fn recipient_count(&self) -> usize {
        self.to.len() + self.cc.as_ref().map_or(0, Vec::len) + self.bcc.as_ref().map_or(0, Vec::len)
    }

    /// Whether this message is a draft (isDraft is exactly true upstream).
    pub fn is_draft_message(&self) -> bool {
        self.is_draft == Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachment::{Attachment, HeaderPair};
    use crate::label::Tag;

    fn sample_message() -> ParsedMessage {
        ParsedMessage {
            id: "inbox1-101".to_string(),
            connection_id: None,
            title: "Alice".to_string(),
            subject: "Hello".to_string(),
            tags: vec![Tag::system("INBOX", "Inbox")],
            sender: Participant::new("Alice", "alice@example.com"),
            to: vec![Participant::from_email("me@example.com")],
            cc: None,
            bcc: None,
            tls: true,
            list_unsubscribe: None,
            list_unsubscribe_post: None,
            received_on: "2026-01-01T10:00:00Z".to_string(),
            unread: true,
            body: "raw body".to_string(),
            processed_html: "<p>raw body</p>".to_string(),
            blob_url: String::new(),
            decoded_body: None,
            references: None,
            in_reply_to: None,
            reply_to: None,
            message_id: Some("<m1@example.com>".to_string()),
            thread_id: Some("thread-a".to_string()),
            attachments: Some(vec![Attachment {
                attachment_id: "a1".to_string(),
                filename: "x.txt".to_string(),
                mime_type: "text/plain".to_string(),
                size: 3,
                body: "aGk=".to_string(),
                headers: vec![HeaderPair {
                    name: Some("Content-Type".to_string()),
                    value: Some("text/plain".to_string()),
                }],
            }]),
            is_draft: None,
            is_emayl_suggestion: None,
        }
    }

    #[test]
    fn parsed_message_camel_case_and_nullable_cc() {
        let message = sample_message();
        let json = serde_json::to_string(&message).expect("serialize");
        assert!(json.contains("\"processedHtml\""), "{json}");
        assert!(json.contains("\"blobUrl\":\"\""), "{json}");
        assert!(json.contains("\"mimeType\":\"text/plain\""), "{json}");
        assert!(
            json.contains("\"receivedOn\":\"2026-01-01T10:00:00Z\""),
            "{json}"
        );
        assert!(
            json.contains("\"messageId\":\"<m1@example.com>\""),
            "{json}"
        );
        assert!(json.contains("\"threadId\":\"thread-a\""), "{json}");
        // Nullable upstream fields serialize as null, never omitted.
        assert!(json.contains("\"cc\":null"), "{json}");
        assert!(json.contains("\"bcc\":null"), "{json}");
        // Optional upstream fields are omitted when None.
        assert!(!json.contains("connectionId"), "{json}");
        assert!(!json.contains("listUnsubscribe"), "{json}");
        assert!(!json.contains("decodedBody"), "{json}");
        assert!(!json.contains("isDraft"), "{json}");
        assert!(!json.contains("isEmaylSuggestion"), "{json}");

        let value: serde_json::Value = serde_json::from_str(&json).expect("parse");
        assert_eq!(value["cc"], serde_json::Value::Null);
        assert_eq!(value["processedHtml"], "<p>raw body</p>");

        let back: ParsedMessage = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, message);
    }

    #[test]
    fn parsed_message_deserializes_upstream_minimal_json() {
        // Upstream sends cc/bcc as null and omits optional keys entirely;
        // participants may omit "name".
        let raw = r#"{
          "id": "m1", "title": "Bob", "subject": "Hi",
          "tags": [{"id": "INBOX", "name": "Inbox", "type": "system"}],
          "sender": {"email": "bob@example.com"},
          "to": [{"name": "Me", "email": "me@example.com"}],
          "cc": null, "bcc": null, "tls": false,
          "receivedOn": "2026-01-02T00:00:00Z", "unread": false,
          "body": "b", "processedHtml": "<p>b</p>", "blobUrl": ""
        }"#;
        let message: ParsedMessage = serde_json::from_str(raw).expect("deserialize minimal");
        assert_eq!(message.sender.name, None);
        assert_eq!(message.cc, None);
        assert_eq!(message.attachments, None);
        assert_eq!(message.recipient_count(), 1);
        assert!(!message.is_draft_message());
    }

    #[test]
    fn recipient_count_includes_cc_and_bcc() {
        let mut message = sample_message();
        message.cc = Some(vec![Participant::from_email("c@example.com")]);
        message.bcc = Some(vec![
            Participant::from_email("d@example.com"),
            Participant::from_email("e@example.com"),
        ]);
        assert_eq!(message.recipient_count(), 4);
    }
}
