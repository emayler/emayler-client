use serde::{Deserialize, Serialize};

use crate::attachment::DraftAttachment;
use crate::message::Participant;

/// Draft creation payload. Mirrors upstream createDraftDataSchema
/// (docs/DATA_CONTRACTS.md section Drafts, source schemas.ts).
///
/// Upstream optional strings (cc, bcc, inReplyTo, references,
/// replyToMessageId, isForward, isEmaylSuggestion, attachments) are omitted
/// when None; the nullable id/threadId/fromEmail fields serialize as JSON
/// `null` when None and also deserialize from a missing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateDraftData {
    /// Recipients as a single comma-separated string, upstream style.
    pub to: String,
    /// Cc recipients string, when present. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cc: Option<String>,
    /// Bcc recipients string, when present. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bcc: Option<String>,
    /// Draft subject line.
    pub subject: String,
    /// Draft body ("message" upstream): HTML authored in the composer.
    pub message: String,
    /// Serialized file attachments, when present. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<DraftAttachment>>,
    /// Existing draft id for updates. Upstream nullable: `null` when None.
    #[serde(default)]
    pub id: Option<String>,
    /// Thread this draft belongs to, for replies. Nullable upstream.
    #[serde(default)]
    pub thread_id: Option<String>,
    /// Sending address override. Upstream nullable: `null` when None.
    #[serde(default)]
    pub from_email: Option<String>,
    /// Message-ID of the message being replied to. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    /// References header for threading. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<String>,
    /// Provider message id being replied to (Graph threading and forwards).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    /// Whether this draft is a forward. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_forward: Option<bool>,
    /// Server-set automatic-draft marker; never set by the client. Omitted
    /// when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_emayl_suggestion: Option<bool>,
}

/// A fully addressed outgoing message ready for SMTP submission. This is
/// the OpenMayl engine shape (HTML and text bodies carried separately) rather
/// than the upstream single "message" field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct OutgoingMessage {
    /// Pinned envelope and header sender. Missing only on legacy or default-sender jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_email: Option<String>,
    /// Primary recipients.
    #[serde(default)]
    pub to: Vec<Participant>,
    /// Cc recipients, when present. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cc: Option<Vec<Participant>>,
    /// Bcc recipients, when present. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bcc: Option<Vec<Participant>>,
    /// Message subject line.
    #[serde(default)]
    pub subject: String,
    /// HTML body. Empty when sending plain text only.
    #[serde(default)]
    pub body_html: String,
    /// Plain-text body. Empty when sending HTML only.
    #[serde(default)]
    pub body_text: String,
    /// File attachments to include.
    #[serde(default)]
    pub attachments: Vec<DraftAttachment>,
    /// Message-ID being replied to, for In-Reply-To threading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    /// References header value for threading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<String>,
    /// Thread this message belongs to, when it is a reply. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Stable RFC 5322 Message-ID (with angle brackets) assigned once at
    /// enqueue and reused on every delivery attempt, so retries of the
    /// same queued message are byte-identical and deduplicable by
    /// Message-ID. Omitted when None (older payloads; the outbox worker
    /// assigns and persists one before the first send attempt).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// Stable RFC 5322 Date header (for example
    /// "Thu, 10 Dec 2026 12:00:00 +0000") assigned once at enqueue
    /// alongside `message_id` and reused on every attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_draft_data_nullable_ids_and_omitted_optionals() {
        let draft = CreateDraftData {
            to: "me@example.com".to_string(),
            cc: None,
            bcc: None,
            subject: "Hi".to_string(),
            message: "<p>Hello</p>".to_string(),
            attachments: None,
            id: None,
            thread_id: None,
            from_email: None,
            in_reply_to: None,
            references: None,
            reply_to_message_id: None,
            is_forward: None,
            is_emayl_suggestion: None,
        };
        let json = serde_json::to_string(&draft).expect("serialize draft");
        assert!(json.contains("\"to\":\"me@example.com\""), "{json}");
        assert!(json.contains("\"id\":null"), "{json}");
        assert!(json.contains("\"threadId\":null"), "{json}");
        assert!(json.contains("\"fromEmail\":null"), "{json}");
        assert!(!json.contains("\"cc\""), "{json}");
        assert!(!json.contains("inReplyTo"), "{json}");
        assert!(!json.contains("isForward"), "{json}");

        let back: CreateDraftData = serde_json::from_str(&json).expect("deserialize draft");
        assert_eq!(back, draft);

        // Missing nullable keys also deserialize (upstream sends them, but
        // tolerant reading matches the optional TS type).
        let minimal: CreateDraftData =
            serde_json::from_str(r#"{"to":"a@b","subject":"S","message":"M"}"#)
                .expect("deserialize minimal draft");
        assert_eq!(minimal.id, None);
        assert_eq!(minimal.subject, "S");
    }

    #[test]
    fn outgoing_message_camel_case_round_trip() {
        let outgoing = OutgoingMessage {
            from_email: None,
            to: vec![Participant::from_email("a@example.com")],
            cc: Some(vec![Participant::new("Bee", "b@example.com")]),
            bcc: None,
            subject: "Out".to_string(),
            body_html: "<p>Hi</p>".to_string(),
            body_text: "Hi".to_string(),
            attachments: vec![DraftAttachment {
                name: "n.txt".to_string(),
                r#type: "text/plain".to_string(),
                size: 2,
                last_modified: 9,
                base64: "aGk=".to_string(),
            }],
            in_reply_to: Some("<m1@example.com>".to_string()),
            references: Some("<m0@example.com> <m1@example.com>".to_string()),
            thread_id: Some("thread-a".to_string()),
            message_id: Some("<out@example.com>".to_string()),
            date: Some("Thu, 10 Dec 2026 12:00:00 +0000".to_string()),
        };
        let json = serde_json::to_string(&outgoing).expect("serialize outgoing");
        assert!(json.contains("\"bodyHtml\":\"<p>Hi</p>\""), "{json}");
        assert!(json.contains("\"bodyText\":\"Hi\""), "{json}");
        assert!(
            json.contains("\"inReplyTo\":\"<m1@example.com>\""),
            "{json}"
        );
        assert!(json.contains("\"threadId\":\"thread-a\""), "{json}");
        assert!(!json.contains("bcc"), "{json}");
        let back: OutgoingMessage = serde_json::from_str(&json).expect("deserialize outgoing");
        assert_eq!(back, outgoing);
    }
}
