//! Wire-contract conformance tests for the mail-core domain types.
//!
//! Every assertion here is derived from the upstream zod schemas the React
//! frontend deserializes with, not from a re-read of the Rust structs:
//!
//! - upstream/apps/server/src/types.ts — ParsedMessageSchema
//! - upstream/apps/server/src/lib/thread-list-summary.ts —
//!   ThreadListSummarySchema and toThreadListSummary
//! - upstream/apps/server/src/lib/driver/types.ts — IGetThreadResponse
//! - upstream/apps/server/src/lib/schemas.ts — createDraftData
//! - upstream/apps/server/src/lib/schemas.ts — mailCategorySchema
//!
//! The tests compare serde output field by field (and, for canonical
//! samples, as whole JSON documents) so any casing / nullability / omission
//! drift fails here instead of at runtime in the frontend.

use std::collections::BTreeSet;

use mail_core::{
    Attachment, Category, CreateDraftData, Folder, HeaderPair, LabelRef, ParsedMessage,
    Participant, Tag, ThreadListSummary, ThreadResponse,
};
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn keys(value: &Value) -> BTreeSet<String> {
    value
        .as_object()
        .unwrap_or_else(|| panic!("expected JSON object, got {value}"))
        .keys()
        .cloned()
        .collect()
}

fn key_set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

fn minimal_message() -> ParsedMessage {
    // Every upstream-optional field is None; cc/bcc stay None (null).
    ParsedMessage {
        id: "m1".to_string(),
        connection_id: None,
        title: "Alice".to_string(),
        subject: "Hi".to_string(),
        tags: vec![Tag::system("INBOX", "Inbox")],
        sender: Participant::from_email("alice@example.com"),
        to: vec![Participant::new("Me", "me@example.com")],
        cc: None,
        bcc: None,
        tls: false,
        list_unsubscribe: None,
        list_unsubscribe_post: None,
        received_on: "2026-01-01T00:00:00Z".to_string(),
        unread: true,
        body: "raw".to_string(),
        processed_html: "<p>raw</p>".to_string(),
        blob_url: String::new(),
        decoded_body: None,
        references: None,
        in_reply_to: None,
        reply_to: None,
        message_id: None,
        thread_id: None,
        attachments: None,
        is_draft: None,
        is_emayl_suggestion: None,
    }
}

fn full_message() -> ParsedMessage {
    ParsedMessage {
        id: "1001-101".to_string(),
        connection_id: Some("conn-1".to_string()),
        title: "Alice A".to_string(),
        subject: "Quarterly report".to_string(),
        tags: vec![
            Tag::system("INBOX", "Inbox"),
            Tag {
                id: "prod".to_string(),
                name: "Promotions".to_string(),
                r#type: "category".to_string(),
            },
            Tag::label("lbl-1", "Work"),
        ],
        sender: Participant::new("Alice", "alice@example.com"),
        to: vec![Participant::new("Me", "me@example.com")],
        cc: Some(vec![Participant::from_email("cc@example.com")]),
        bcc: Some(vec![Participant::new("Bee", "bcc@example.com")]),
        tls: true,
        list_unsubscribe: Some("<mailto:unsub@example.com>".to_string()),
        list_unsubscribe_post: Some("List-Unsubscribe=One-Click".to_string()),
        received_on: "2026-01-02T03:04:05Z".to_string(),
        unread: false,
        body: "plain body".to_string(),
        processed_html: "<p>plain body</p>".to_string(),
        blob_url: "emayl://blob/1001-101".to_string(),
        decoded_body: Some("plain body".to_string()),
        references: Some("<m0@example.com>".to_string()),
        in_reply_to: Some("<m0@example.com>".to_string()),
        reply_to: Some("noreply@example.com".to_string()),
        message_id: Some("<m1@example.com>".to_string()),
        thread_id: Some("thread-a".to_string()),
        attachments: Some(vec![Attachment {
            attachment_id: "att-1".to_string(),
            filename: "report.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size: 42,
            body: "aGVsbG8=".to_string(),
            headers: vec![
                HeaderPair {
                    name: Some("Content-Type".to_string()),
                    value: Some("application/pdf".to_string()),
                },
                HeaderPair {
                    name: None,
                    value: None,
                },
            ],
        }]),
        is_draft: Some(false),
        is_emayl_suggestion: Some(false),
    }
}

fn message(id: &str, received_on: &str, is_draft: Option<bool>) -> ParsedMessage {
    ParsedMessage {
        id: id.to_string(),
        title: "Alice".to_string(),
        subject: format!("Subject {id}"),
        tags: vec![Tag::system("INBOX", "Inbox")],
        sender: Participant::new("Alice", "alice@example.com"),
        to: vec![Participant::from_email("me@example.com")],
        received_on: received_on.to_string(),
        unread: true,
        body: "body text".to_string(),
        processed_html: "<p>body text</p>".to_string(),
        blob_url: "blob:xyz".to_string(),
        decoded_body: Some("body text".to_string()),
        attachments: Some(vec![Attachment {
            attachment_id: "att-1".to_string(),
            filename: "a.txt".to_string(),
            mime_type: "text/plain".to_string(),
            size: 1,
            body: "aGk=".to_string(),
            headers: Vec::new(),
        }]),
        is_draft,
        ..ParsedMessage::default()
    }
}

// ---------------------------------------------------------------------------
// ParsedMessage — ParsedMessageSchema
// ---------------------------------------------------------------------------

#[test]
fn parsed_message_minimal_matches_zod_shape_exactly() {
    let message = minimal_message();
    let value = serde_json::to_value(&message).expect("serialize");

    // Exact document: the 14 keys zod requires, in the shape zod requires.
    // sender.name is optional -> omitted; tags[].type stays "type".
    let expected = json!({
        "id": "m1",
        "title": "Alice",
        "subject": "Hi",
        "tags": [{"id": "INBOX", "name": "Inbox", "type": "system"}],
        "sender": {"email": "alice@example.com"},
        "to": [{"name": "Me", "email": "me@example.com"}],
        "cc": null,
        "bcc": null,
        "tls": false,
        "receivedOn": "2026-01-01T00:00:00Z",
        "unread": true,
        "body": "raw",
        "processedHtml": "<p>raw</p>",
        "blobUrl": ""
    });
    assert_eq!(value, expected);

    // No optional key may leak as a null: optional in zod means absent.
    for optional in [
        "connectionId",
        "listUnsubscribe",
        "listUnsubscribePost",
        "decodedBody",
        "references",
        "inReplyTo",
        "replyTo",
        "messageId",
        "threadId",
        "attachments",
        "isDraft",
        "isEmaylSuggestion",
    ] {
        assert!(
            value.get(optional).is_none(),
            "{optional} must be omitted when None, got {value}"
        );
    }
    assert_eq!(keys(&value).len(), 14, "unexpected extra keys: {value}");

    // Round-trip: the exact document above deserializes back.
    let back: ParsedMessage = serde_json::from_value(value.clone()).expect("deserialize");
    assert_eq!(back, message);
}

#[test]
fn parsed_message_all_optionals_present_matches_zod_shapes() {
    let message = full_message();
    let value = serde_json::to_value(&message).expect("serialize");

    // Every field name and type zod expects, checked one by one.
    assert_eq!(value["connectionId"], "conn-1");
    assert_eq!(value["listUnsubscribe"], "<mailto:unsub@example.com>");
    assert_eq!(value["listUnsubscribePost"], "List-Unsubscribe=One-Click");
    assert_eq!(value["decodedBody"], "plain body");
    assert_eq!(value["references"], "<m0@example.com>");
    assert_eq!(value["inReplyTo"], "<m0@example.com>");
    assert_eq!(value["replyTo"], "noreply@example.com");
    assert_eq!(value["messageId"], "<m1@example.com>");
    assert_eq!(value["threadId"], "thread-a");
    assert_eq!(value["isDraft"], false);
    assert_eq!(value["isEmaylSuggestion"], false);
    // cc/bcc nullable arrays, not optional.
    assert_eq!(value["cc"], json!([{"email": "cc@example.com"}]));
    assert_eq!(
        value["bcc"],
        json!([{"name": "Bee", "email": "bcc@example.com"}])
    );
    // Tag serializer must use "type" (a Rust keyword) not "r#type".
    assert_eq!(value["tags"][0]["type"], "system");
    assert_eq!(value["tags"][1]["type"], "category");
    assert_eq!(value["tags"][2]["type"], "label");
    assert!(value["tags"][0].get("type").is_some());
    assert!(value["tags"][0].get("r#type").is_none());

    // Attachment follows AttachmentSchema: attachmentId/mimeType casing,
    // size numeric, headers with nullable name/value.
    let attachment = &value["attachments"][0];
    assert_eq!(attachment["attachmentId"], "att-1");
    assert_eq!(attachment["mimeType"], "application/pdf");
    assert_eq!(attachment["size"], 42);
    assert_eq!(attachment["body"], "aGVsbG8=");
    assert_eq!(
        attachment["headers"],
        json!([
            {"name": "Content-Type", "value": "application/pdf"},
            {"name": null, "value": null}
        ])
    );
    assert_eq!(
        keys(attachment),
        key_set(&[
            "attachmentId",
            "filename",
            "mimeType",
            "size",
            "body",
            "headers"
        ])
    );

    // Round-trip keeps every value.
    let back: ParsedMessage = serde_json::from_value(value).expect("deserialize");
    assert_eq!(back, message);
}

#[test]
fn parsed_message_required_key_set_is_exactly_zods() {
    let value = serde_json::to_value(minimal_message()).expect("serialize");
    // zod requires these keys unconditionally; cc/bcc included as nullable.
    assert_eq!(
        keys(&value),
        key_set(&[
            "id",
            "title",
            "subject",
            "tags",
            "sender",
            "to",
            "cc",
            "bcc",
            "tls",
            "receivedOn",
            "unread",
            "body",
            "processedHtml",
            "blobUrl",
        ])
    );
}

#[test]
fn parsed_message_tolerates_upstream_json_with_extra_fields() {
    // Zod objects strip unknown keys; the Rust side must not reject payloads
    // that gain fields in upstream without breaking deserialization.
    let raw = json!({
        "id": "m1",
        "title": "Bob",
        "subject": "Hi",
        "tags": [],
        "sender": {"email": "bob@example.com"},
        "to": [],
        "cc": null,
        "bcc": null,
        "tls": false,
        "receivedOn": "2026-01-02T00:00:00Z",
        "unread": false,
        "body": "b",
        "processedHtml": "<p>b</p>",
        "blobUrl": "",
        "someFutureField": {"nested": true}
    });
    let parsed: ParsedMessage = serde_json::from_value(raw).expect("deserialize");
    assert_eq!(parsed.sender.name, None);
    assert_eq!(parsed.cc, None);
    assert_eq!(parsed.recipient_count(), 0);
}

#[test]
fn participant_optional_name_is_omitted_not_null() {
    let value = serde_json::to_value(Participant::from_email("a@example.com")).expect("serialize");
    assert_eq!(value, json!({"email": "a@example.com"}));
    let named = serde_json::to_value(Participant::new("A", "a@example.com")).expect("serialize");
    assert_eq!(named, json!({"name": "A", "email": "a@example.com"}));
}

// ---------------------------------------------------------------------------
// ThreadResponse — IGetThreadResponse
// ---------------------------------------------------------------------------

#[test]
fn thread_response_omits_optional_latest_and_is_latest_draft() {
    let thread = ThreadResponse {
        messages: vec![minimal_message()],
        latest: None,
        has_unread: true,
        total_replies: 1,
        labels: vec![LabelRef::new("INBOX", "Inbox")],
        is_latest_draft: None,
    };
    let value = serde_json::to_value(&thread).expect("serialize");
    assert_eq!(
        keys(&value),
        key_set(&["messages", "hasUnread", "totalReplies", "labels"]),
        "latest/isLatestDraft must be omitted when None"
    );
    assert_eq!(value["labels"], json!([{"id": "INBOX", "name": "Inbox"}]));
    assert_eq!(value["totalReplies"], 1);
    assert_eq!(value["hasUnread"], true);

    // When present they serialize under the camelCase names upstream reads.
    let with_latest = ThreadResponse {
        messages: vec![minimal_message()],
        latest: Some(minimal_message()),
        has_unread: false,
        total_replies: 0,
        labels: Vec::new(),
        is_latest_draft: Some(true),
    };
    let value = serde_json::to_value(&with_latest).expect("serialize");
    assert_eq!(value["isLatestDraft"], true);
    assert_eq!(value["latest"]["id"], "m1");

    let back: ThreadResponse = serde_json::from_value(value).expect("deserialize");
    assert_eq!(back, with_latest);
}

// ---------------------------------------------------------------------------
// ThreadListSummary — toThreadListSummary port
// ---------------------------------------------------------------------------

#[test]
fn summary_latest_is_last_non_draft_and_bodies_are_stripped() {
    let first = message("m1", "2026-01-01T00:00:00Z", None);
    let second = message("m2", "2026-01-02T00:00:00Z", Some(false));
    let draft = message("m3", "2026-01-03T00:00:00Z", Some(true));
    let thread = ThreadResponse {
        messages: vec![first, second, draft],
        latest: None,
        has_unread: true,
        total_replies: 2,
        labels: vec![LabelRef::new("INBOX", "Inbox")],
        is_latest_draft: Some(true),
    };

    let summary = ThreadListSummary::from_thread(&thread).expect("summary");
    // Upstream: messages.findLast(m => m.isDraft !== true)
    assert_eq!(summary.latest.id, "m2", "latest is the last non-draft");
    assert_eq!(summary.latest.body, "");
    assert_eq!(summary.latest.processed_html, "");
    assert_eq!(summary.latest.blob_url, "");
    assert_eq!(summary.latest.decoded_body, None);
    assert_eq!(summary.latest.attachments, None);
    assert!(summary.has_draft, "a draft anywhere in the thread counts");
    assert!(summary.has_unread);
    assert_eq!(summary.total_replies, 2);
    assert_eq!(summary.labels, vec![LabelRef::new("INBOX", "Inbox")]);

    // Stripped bodies disappear from JSON entirely (upstream sets undefined).
    let value = serde_json::to_value(&summary).expect("serialize summary");
    assert_eq!(value["latest"]["body"], "");
    assert_eq!(value["latest"]["processedHtml"], "");
    assert_eq!(value["latest"]["blobUrl"], "");
    assert!(value["latest"].get("decodedBody").is_none(), "{value}");
    assert!(value["latest"].get("attachments").is_none(), "{value}");
    assert_eq!(
        keys(&value),
        key_set(&[
            "latest",
            "labels",
            "hasUnread",
            "totalReplies",
            "hasDraft",
            "isGroupThread",
        ])
    );
}

#[test]
fn summary_is_draft_false_is_eligible_as_latest() {
    // Upstream checks `isDraft !== true`, so an explicit false is *not*
    // skipped; only true is.
    let thread = ThreadResponse {
        messages: vec![message("m1", "2026-01-01T00:00:00Z", Some(false))],
        ..ThreadResponse::default()
    };
    let summary = ThreadListSummary::from_thread(&thread).expect("summary");
    assert_eq!(summary.latest.id, "m1");
    assert!(!summary.has_draft);
}

#[test]
fn summary_group_thread_counts_to_cc_and_bcc() {
    let base = message("m1", "2026-01-01T00:00:00Z", None);
    let single = ThreadResponse {
        messages: vec![base.clone()],
        ..ThreadResponse::default()
    };
    assert!(
        !ThreadListSummary::from_thread(&single)
            .expect("summary")
            .is_group_thread
    );

    let mut with_cc = base.clone();
    with_cc.cc = Some(vec![Participant::from_email("cc@example.com")]);
    let thread = ThreadResponse {
        messages: vec![with_cc],
        ..ThreadResponse::default()
    };
    assert!(
        ThreadListSummary::from_thread(&thread)
            .expect("summary")
            .is_group_thread,
        "one to + one cc is a group thread"
    );

    let mut with_bcc = base.clone();
    with_bcc.bcc = Some(vec![Participant::from_email("bcc@example.com")]);
    let thread = ThreadResponse {
        messages: vec![with_bcc],
        ..ThreadResponse::default()
    };
    assert!(
        ThreadListSummary::from_thread(&thread)
            .expect("summary")
            .is_group_thread
    );

    // A different message's recipients must not influence the latest one.
    let mut earlier_group = base.clone();
    earlier_group.id = "m0".to_string();
    earlier_group.to = vec![
        Participant::from_email("a@example.com"),
        Participant::from_email("b@example.com"),
    ];
    let mut latest_single = base;
    latest_single.id = "m2".to_string();
    let thread = ThreadResponse {
        messages: vec![earlier_group, latest_single],
        ..ThreadResponse::default()
    };
    assert!(
        !ThreadListSummary::from_thread(&thread)
            .expect("summary")
            .is_group_thread,
        "group detection inspects only the latest message"
    );
}

#[test]
fn summary_is_none_without_a_valid_latest() {
    // Empty thread.
    assert!(ThreadListSummary::from_thread(&ThreadResponse::default()).is_none());

    // Only drafts.
    let thread = ThreadResponse {
        messages: vec![
            message("d1", "2026-01-01T00:00:00Z", Some(true)),
            message("d2", "2026-01-02T00:00:00Z", Some(true)),
        ],
        ..ThreadResponse::default()
    };
    assert!(ThreadListSummary::from_thread(&thread).is_none());

    // Explicit latest with an empty id (upstream `if (!latest?.id) return null`).
    let mut empty_id = message("", "2026-01-01T00:00:00Z", None);
    empty_id.id = String::new();
    let thread = ThreadResponse {
        messages: vec![message("m1", "2026-01-02T00:00:00Z", None)],
        latest: Some(empty_id),
        ..ThreadResponse::default()
    };
    assert!(
        ThreadListSummary::from_thread(&thread).is_none(),
        "upstream returns null even when older messages exist"
    );
}

#[test]
fn summary_prefers_thread_latest_even_if_it_is_a_draft() {
    // Upstream: `thread.latest ?? findLast(non-draft)` — an explicit latest
    // wins unconditionally, which callers must respect.
    let mut explicit = message("mx", "2026-01-05T00:00:00Z", Some(true));
    explicit.subject = "explicit latest".to_string();
    let thread = ThreadResponse {
        messages: vec![
            message("m1", "2026-01-01T00:00:00Z", None),
            message("d1", "2026-01-02T00:00:00Z", Some(true)),
        ],
        latest: Some(explicit),
        ..ThreadResponse::default()
    };
    let summary = ThreadListSummary::from_thread(&thread).expect("summary");
    assert_eq!(summary.latest.id, "mx");
    assert!(summary.has_draft);
}

// ---------------------------------------------------------------------------
// Folder / Category string contracts
// ---------------------------------------------------------------------------

#[test]
fn folder_ids_round_trip_as_upstream_strings() {
    let cases = [
        ("inbox", Folder::Inbox),
        ("sent", Folder::Sent),
        ("draft", Folder::Draft),
        ("trash", Folder::Trash),
        ("archive", Folder::Archive),
        ("spam", Folder::Spam),
        ("starred", Folder::Starred),
    ];
    for (text, folder) in cases {
        assert_eq!(folder.as_str(), text);
        assert_eq!(
            serde_json::to_string(&folder).expect("serialize folder"),
            format!("\"{text}\"")
        );
        let back: Folder =
            serde_json::from_str(&format!("\"{text}\"")).expect("deserialize folder");
        assert_eq!(back, folder, "{text} must round-trip");
        assert!(folder.is_system());
    }

    // Alias/case handling on read.
    assert_eq!(Folder::parse(" bin ").expect("bin alias"), Folder::Trash);
    assert_eq!(Folder::parse("TRASH").expect("case"), Folder::Trash);
    assert_eq!(Folder::parse("DRAFTS").expect("drafts"), Folder::Draft);
    assert_eq!(Folder::parse("junk").expect("junk"), Folder::Spam);

    // Unknown folder names pass through as Custom, preserving text.
    let back: Folder = serde_json::from_str("\"Projects\"").expect("custom");
    assert_eq!(back, Folder::Custom("Projects".to_string()));
    assert_eq!(back.as_str(), "Projects");
    assert!(!back.is_system());
    assert_eq!(
        serde_json::to_string(&back).expect("serialize custom"),
        "\"Projects\""
    );
}

#[test]
fn folder_alias_names_are_reserved_and_do_not_round_trip_as_custom() {
    // HARDENING NOTE: "bin"/"drafts"/"junk" are reserved aliases. A Custom
    // folder literally named that way serializes to the alias string and
    // deserializes back as the system folder. The engine must never mint a
    // custom mailbox with a reserved name; this pins the consequence.
    let custom_bin = Folder::Custom("bin".to_string());
    let text = serde_json::to_string(&custom_bin).expect("serialize");
    let back: Folder = serde_json::from_str(&text).expect("deserialize");
    assert_eq!(back, Folder::Trash, "alias collision is a documented limit");
}

#[test]
fn category_ids_match_mail_category_schema() {
    let cases = [
        ("Important", Category::Important),
        ("All Mail", Category::AllMail),
        ("Personal", Category::Personal),
        ("Promotions", Category::Promotions),
        ("Updates", Category::Updates),
        ("Unread", Category::Unread),
    ];
    for (text, category) in cases {
        assert_eq!(category.as_str(), text);
        assert_eq!(
            serde_json::to_string(&category).expect("serialize category"),
            format!("\"{text}\"")
        );
        let back: Category =
            serde_json::from_str(&format!("\"{text}\"")).expect("deserialize category");
        assert_eq!(back, category);
        // mailCategorySchema uses the id as the name for default categories.
        assert_eq!(category.name(), text);
    }
    assert_eq!(
        Category::parse("allmail").expect("alias"),
        Category::AllMail
    );
    assert_eq!(
        Category::parse(" All Mail ").expect("trimmed"),
        Category::AllMail
    );
    assert!(
        Category::parse("Everything").is_err(),
        "zod enum rejects unknowns"
    );
}

// ---------------------------------------------------------------------------
// CreateDraftData — createDraftData schema
// ---------------------------------------------------------------------------

#[test]
fn create_draft_data_minimal_matches_zod_shape() {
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
    let value = serde_json::to_value(&draft).expect("serialize");
    assert_eq!(
        value,
        json!({
            "to": "me@example.com",
            "subject": "Hi",
            "message": "<p>Hello</p>",
            "id": null,
            "threadId": null,
            "fromEmail": null
        }),
        "id/threadId/fromEmail are nullable (present, null); the rest omitted"
    );
    for omitted in [
        "cc",
        "bcc",
        "attachments",
        "inReplyTo",
        "references",
        "replyToMessageId",
        "isForward",
        "isEmaylSuggestion",
    ] {
        assert!(value.get(omitted).is_none(), "{omitted} must be omitted");
    }

    // Upstream's own minimal payload deserializes tolerantly (it is
    // generated from the wire, so nullable keys may be absent during
    // migration).
    let minimal: CreateDraftData =
        serde_json::from_str(r#"{"to":"a@b","subject":"S","message":"M"}"#)
            .expect("deserialize minimal");
    assert_eq!(minimal.id, None);
    assert_eq!(minimal.thread_id, None);
    assert_eq!(minimal.from_email, None);
}

#[test]
fn create_draft_data_full_payload_field_by_field() {
    let draft = CreateDraftData {
        to: "a@example.com, b@example.com".to_string(),
        cc: Some("cc@example.com".to_string()),
        bcc: Some("bcc@example.com".to_string()),
        subject: "Re: Hi".to_string(),
        message: "<p>body</p>".to_string(),
        attachments: Some(vec![mail_core::DraftAttachment {
            name: "n.txt".to_string(),
            r#type: "text/plain".to_string(),
            size: 2,
            last_modified: 9,
            base64: "aGk=".to_string(),
        }]),
        id: Some("draft-1".to_string()),
        thread_id: Some("thread-a".to_string()),
        from_email: Some("me@example.com".to_string()),
        in_reply_to: Some("<m1@example.com>".to_string()),
        references: Some("<m0@example.com> <m1@example.com>".to_string()),
        reply_to_message_id: Some("prov-1".to_string()),
        is_forward: Some(true),
        is_emayl_suggestion: Some(false),
    };
    let value = serde_json::to_value(&draft).expect("serialize");
    assert_eq!(value["cc"], "cc@example.com");
    assert_eq!(value["bcc"], "bcc@example.com");
    assert_eq!(value["threadId"], "thread-a");
    assert_eq!(value["fromEmail"], "me@example.com");
    assert_eq!(value["inReplyTo"], "<m1@example.com>");
    assert_eq!(value["references"], "<m0@example.com> <m1@example.com>");
    assert_eq!(value["replyToMessageId"], "prov-1");
    assert_eq!(value["isForward"], true);
    assert_eq!(value["isEmaylSuggestion"], false);
    // serializedFileSchema: type (not "r#type"), lastModified camelCase.
    assert_eq!(value["attachments"][0]["type"], "text/plain");
    assert_eq!(value["attachments"][0]["lastModified"], 9);
    assert_eq!(value["attachments"][0]["base64"], "aGk=");

    let back: CreateDraftData = serde_json::from_value(value).expect("deserialize");
    assert_eq!(back, draft);
}
