use serde::{Deserialize, Serialize};

use crate::label::LabelRef;
use crate::message::ParsedMessage;

/// Full thread payload for mail.get. Mirrors upstream IGetThreadResponse
/// with task-specified fields. Upstream optional fields ("latest",
/// "isLatestDraft") are omitted when None so output matches the zod schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct ThreadResponse {
    /// All messages in the thread, oldest first.
    pub messages: Vec<ParsedMessage>,
    /// Latest non-draft message, when the thread has one. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<ParsedMessage>,
    /// Whether any message in the thread is unread.
    pub has_unread: bool,
    /// Number of non-draft messages, matching upstream totalReplies counts.
    pub total_replies: u32,
    /// Union of labels across the thread messages (id and name pairs).
    pub labels: Vec<LabelRef>,
    /// Whether the newest message overall is a draft. Omitted when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_latest_draft: Option<bool>,
}

/// Body-free per-thread summary attached to mail.list rows so the list can
/// render without fetching every message body. Mirrors upstream
/// ThreadListSummarySchema exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListSummary {
    /// Latest non-draft message with bodies stripped: body, processedHtml,
    /// and blobUrl are empty strings; decodedBody and attachments are None.
    pub latest: ParsedMessage,
    /// Thread labels (id and name pairs).
    pub labels: Vec<LabelRef>,
    /// Whether any message in the thread is unread.
    pub has_unread: bool,
    /// Number of non-draft messages in the thread.
    pub total_replies: u32,
    /// Whether any message in the thread is a draft.
    pub has_draft: bool,
    /// Whether the latest message has more than one recipient in total
    /// (to + cc + bcc), matching upstream group-thread detection.
    pub is_group_thread: bool,
}

impl ThreadListSummary {
    /// Derives a list summary from a full thread response, mirroring upstream
    /// toThreadListSummary: the latest message is the last non-draft message
    /// (preferring ThreadResponse.latest), bodies are stripped, hasDraft is
    /// true when any message is a draft, and the thread is a group thread
    /// when the latest message has more than one recipient. Returns None
    /// when there is no usable latest message (empty thread).
    pub fn from_thread(thread: &ThreadResponse) -> Option<ThreadListSummary> {
        let latest_source = match &thread.latest {
            Some(latest) => latest.clone(),
            None => thread
                .messages
                .iter()
                .rev()
                .find(|message| message.is_draft != Some(true))
                .cloned()?,
        };
        if latest_source.id.is_empty() {
            return None;
        }
        let recipients = latest_source.recipient_count();
        let latest = latest_source;
        let mut summary = ThreadListSummary {
            latest,
            labels: thread.labels.clone(),
            has_unread: thread.has_unread,
            total_replies: thread.total_replies,
            has_draft: thread
                .messages
                .iter()
                .any(|message| message.is_draft == Some(true)),
            is_group_thread: recipients > 1,
        };
        summary.strip_bodies();
        Some(summary)
    }

    /// Blanks every body-bearing field on `latest` (defense in depth for
    /// stored snapshots: writers strip via from_thread, but read paths
    /// strip again so a poisoned/legacy summary_json can never leak
    /// bodies or attachment base64 into list payloads).
    pub fn strip_bodies(&mut self) {
        self.latest.body = String::new();
        self.latest.processed_html = String::new();
        self.latest.blob_url = String::new();
        self.latest.decoded_body = None;
        self.latest.attachments = None;
    }
}

/// Parameters for mail.list. Mirrors upstream list params: folder is the
/// folder id string, query is an optional search string, maxResults caps
/// the page, labelIds filters by label, and pageToken continues paging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListThreadsRequest {
    /// Folder id, for example "inbox". Custom mailbox names are allowed.
    pub folder: String,
    /// Optional search query. Omitted from JSON when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Maximum number of threads to return. Omitted from JSON when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_results: Option<u32>,
    /// Optional label ids to filter by. Omitted from JSON when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_ids: Option<Vec<String>>,
    /// Opaque page token from a previous response. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_token: Option<String>,
}

impl Default for ListThreadsRequest {
    fn default() -> Self {
        ListThreadsRequest {
            folder: "inbox".to_string(),
            query: None,
            max_results: None,
            label_ids: None,
            page_token: None,
        }
    }
}

/// One row of a mail.list response: a thread id, an optional provider
/// history id (null for IMAP), and an optional body-free summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedThread {
    /// Thread identifier.
    pub id: String,
    /// Provider history id. Upstream nullable: serializes as `null` when
    /// the provider has none (always the case for IMAP in OpenMayl).
    #[serde(default)]
    pub history_id: Option<String>,
    /// Body-free list summary, when available locally. Omitted when None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<ThreadListSummary>,
}

/// Response for mail.list. Mirrors upstream IGetThreadsResponse (without
/// the provider-specific raw payload): nextPageToken is upstream nullable
/// and serializes as `null` when there are no more pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListThreadsResponse {
    /// Threads in this page, most recent first.
    pub threads: Vec<ListedThread>,
    /// Token for the next page, or null when this is the last page.
    #[serde(default)]
    pub next_page_token: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::label::Tag;
    use crate::message::Participant;

    fn message(
        id: &str,
        received_on: &str,
        is_draft: Option<bool>,
        to_count: usize,
    ) -> ParsedMessage {
        let mut to = Vec::new();
        for i in 0..to_count {
            to.push(Participant::from_email(format!("user{i}@example.com")));
        }
        ParsedMessage {
            id: id.to_string(),
            title: "Alice".to_string(),
            subject: format!("Subject {id}"),
            tags: vec![Tag::system("INBOX", "Inbox")],
            sender: Participant::new("Alice", "alice@example.com"),
            to,
            received_on: received_on.to_string(),
            unread: true,
            body: "body text".to_string(),
            processed_html: "<p>body text</p>".to_string(),
            blob_url: "blob:xyz".to_string(),
            decoded_body: Some("body text".to_string()),
            is_draft,
            ..ParsedMessage::default()
        }
    }

    #[test]
    fn thread_response_omits_none_optionals() {
        let thread = ThreadResponse {
            messages: vec![message("m1", "2026-01-01T00:00:00Z", None, 1)],
            latest: None,
            has_unread: true,
            total_replies: 1,
            labels: vec![LabelRef::new("INBOX", "Inbox")],
            is_latest_draft: None,
        };
        let json = serde_json::to_string(&thread).expect("serialize thread");
        assert!(json.contains("\"totalReplies\":1"), "{json}");
        assert!(json.contains("\"hasUnread\":true"), "{json}");
        assert!(
            !json.contains("\"latest\""),
            "None latest must be omitted: {json}"
        );
        assert!(!json.contains("isLatestDraft"), "{json}");

        let back: ThreadResponse = serde_json::from_str(&json).expect("deserialize thread");
        assert_eq!(back, thread);
    }

    #[test]
    fn from_thread_strips_bodies_and_detects_group_and_draft() {
        let first = message("m1", "2026-01-01T00:00:00Z", None, 1);
        let second = message("m2", "2026-01-02T00:00:00Z", Some(false), 2);
        let draft = message("m3", "2026-01-03T00:00:00Z", Some(true), 1);
        let thread = ThreadResponse {
            messages: vec![first, second, draft],
            latest: None,
            has_unread: true,
            total_replies: 2,
            labels: vec![LabelRef::new("INBOX", "Inbox")],
            is_latest_draft: Some(true),
        };
        let summary = ThreadListSummary::from_thread(&thread).expect("summary");
        // Latest is the last non-draft message, not the trailing draft.
        assert_eq!(summary.latest.id, "m2");
        assert_eq!(summary.latest.body, "");
        assert_eq!(summary.latest.processed_html, "");
        assert_eq!(summary.latest.blob_url, "");
        assert_eq!(summary.latest.decoded_body, None);
        assert_eq!(summary.latest.attachments, None);
        assert!(summary.has_draft);
        assert!(
            summary.is_group_thread,
            "2 recipients on latest means group"
        );
        assert!(summary.has_unread);
        assert_eq!(summary.total_replies, 2);

        let summary_json = serde_json::to_string(&summary).expect("serialize summary");
        assert!(
            summary_json.contains("\"processedHtml\":\"\""),
            "{summary_json}"
        );
        assert!(
            summary_json.contains("\"isGroupThread\":true"),
            "{summary_json}"
        );
        assert!(summary_json.contains("\"hasDraft\":true"), "{summary_json}");
        assert!(!summary_json.contains("decodedBody"), "{summary_json}");
    }

    #[test]
    fn from_thread_single_recipient_is_not_group_and_empty_is_none() {
        let thread = ThreadResponse {
            messages: vec![message("m1", "2026-01-01T00:00:00Z", None, 1)],
            total_replies: 1,
            has_unread: false,
            ..ThreadResponse::default()
        };
        let summary = ThreadListSummary::from_thread(&thread).expect("summary");
        assert!(!summary.is_group_thread);
        assert!(!summary.has_draft);

        assert!(ThreadListSummary::from_thread(&ThreadResponse::default()).is_none());
    }

    #[test]
    fn from_thread_prefers_explicit_latest_and_counts_cc() {
        let explicit = message("mx", "2026-01-05T00:00:00Z", None, 1);
        let thread = ThreadResponse {
            messages: vec![message("m1", "2026-01-01T00:00:00Z", None, 1)],
            latest: Some(explicit),
            ..ThreadResponse::default()
        };
        let summary = ThreadListSummary::from_thread(&thread).expect("summary");
        assert_eq!(summary.latest.id, "mx");

        // Group detection counts cc/bcc recipients too (upstream rule).
        let mut grouped = message("mg", "2026-01-01T00:00:00Z", None, 1);
        grouped.cc = Some(vec![Participant::from_email("cc@example.com")]);
        let thread = ThreadResponse {
            messages: vec![grouped],
            ..ThreadResponse::default()
        };
        assert!(
            ThreadListSummary::from_thread(&thread)
                .expect("summary")
                .is_group_thread
        );
    }

    #[test]
    fn list_threads_request_and_response_shapes() {
        let request = ListThreadsRequest {
            folder: "inbox".to_string(),
            query: Some("zebra".to_string()),
            max_results: Some(25),
            label_ids: Some(vec!["INBOX".to_string()]),
            page_token: None,
        };
        let json = serde_json::to_string(&request).expect("serialize request");
        assert!(json.contains("\"folder\":\"inbox\""), "{json}");
        assert!(json.contains("\"maxResults\":25"), "{json}");
        assert!(json.contains("\"labelIds\":[\"INBOX\"]"), "{json}");
        assert!(!json.contains("pageToken"), "{json}");
        let back: ListThreadsRequest = serde_json::from_str(&json).expect("deserialize request");
        assert_eq!(back, request);

        let minimal: ListThreadsRequest =
            serde_json::from_str(r#"{"folder":"sent"}"#).expect("deserialize minimal");
        assert_eq!(minimal.query, None);
        assert_eq!(minimal.max_results, None);

        let response = ListThreadsResponse {
            threads: vec![ListedThread {
                id: "t1".to_string(),
                history_id: None,
                summary: None,
            }],
            next_page_token: None,
        };
        let json = serde_json::to_string(&response).expect("serialize response");
        assert!(json.contains("\"historyId\":null"), "{json}");
        assert!(json.contains("\"nextPageToken\":null"), "{json}");
        let back: ListThreadsResponse = serde_json::from_str(&json).expect("deserialize response");
        assert_eq!(back, response);
    }
}
