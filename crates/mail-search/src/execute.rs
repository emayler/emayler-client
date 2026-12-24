//! Plan execution.
//!
//! execute_search_sql runs the compiled SqlWhere (with FTS5 MATCH)
//! against a caller-provided rusqlite connection over the mail-storage
//! schema.
//!
//! execute_search takes a mail_storage::Storage instead. Storage owns
//! its connection privately and exposes no raw-SQL API, so this entry
//! point enumerates accounts, mailboxes, threads and messages through
//! Storage's public repositories and evaluates the same plan tree in
//! memory, per message. The evaluator is written to be semantically
//! identical to the SQL compiler (same label definitions, same
//! to:me=false upstream rule, same date inclusivity, FTS token and
//! phrase matching over the same three FTS columns: subject, body_text,
//! sender_email). Thread results match when ANY message in the thread
//! matches (the same grouping list_threads applies), ordered by the
//! newest matching message first.

#[cfg(test)]
use std::collections::{HashMap, HashSet};

#[cfg(test)]
use mail_core::{ListThreadsRequest, Mailbox, ParsedMessage, Tag};
#[cfg(test)]
use mail_storage::MessageRecord;
use mail_storage::Storage;
use rusqlite::params_from_iter;

use crate::query::SearchPlan;
#[cfg(test)]
use crate::query::{Atom, Expr};

/// Errors returned by search execution.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    /// The underlying mail-storage repository returned an error.
    #[error("storage error: {0}")]
    Storage(#[from] mail_storage::StorageError),
    /// The underlying SQLite connection returned an error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

/// Result alias used throughout this crate.
pub type SearchResult<T> = Result<T, SearchError>;

/// Executes a plan against a rusqlite connection holding the
/// mail-storage schema (messages joined to mailboxes). Returns matching
/// thread ids, newest matching message first.
pub fn execute_search_sql(
    conn: &rusqlite::Connection,
    plan: &SearchPlan,
) -> SearchResult<Vec<String>> {
    let query = crate::sql::to_sql_search_query(plan);
    let joins = query.joins.join(" ");
    let sql = format!(
        "SELECT m.thread_id FROM messages m \
         JOIN mailboxes mb ON mb.id = m.mailbox_id \
         LEFT JOIN message_meta mm ON mm.message_id = m.id {joins} \
         WHERE ({}) \
         AND NOT EXISTS (SELECT 1 FROM snoozed_threads st WHERE st.thread_id = m.thread_id AND st.account_id = m.account_id AND st.wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now')) \
         AND NOT EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = m.thread_id AND tl.account_id = m.account_id AND tl.label_id = 'SNOOZED') \
         GROUP BY m.thread_id \
         ORDER BY MAX(m.received_at) DESC, m.thread_id ASC",
        query.clause
    );
    let mut stmt = conn.prepare(&sql)?;
    let thread_ids: Vec<String> = stmt
        .query_map(params_from_iter(query.params.iter().cloned()), |row| {
            row.get::<_, String>(0)
        })?
        .collect::<Result<Vec<String>, rusqlite::Error>>()?;
    Ok(thread_ids)
}

/// Executes a plan against a mail-storage Storage handle (see module
/// docs for how this relates to the SQL path). Returns matching thread
/// ids, newest matching message first.
pub fn execute_search(storage: &Storage, plan: &SearchPlan) -> SearchResult<Vec<String>> {
    execute_search_scoped(storage, plan, None)
}

/// Account-scoped search: sameplan evaluation, but enumeration is limited
/// to one account (the IPC layer's active connection), so results never
/// leak across accounts.
pub fn execute_search_for_account(
    storage: &Storage,
    plan: &SearchPlan,
    account_id: &str,
) -> SearchResult<Vec<String>> {
    execute_search_scoped(storage, plan, Some(account_id))
}

fn execute_search_scoped(
    storage: &Storage,
    plan: &SearchPlan,
    only_account: Option<&str>,
) -> SearchResult<Vec<String>> {
    let query = crate::sql::to_sql_search_query(plan);
    Ok(storage.search_thread_ids_optional(
        only_account,
        &query.joins,
        &query.clause,
        &query.params,
    )?)
}

/// In-memory reference evaluator (formerly the production non-fast-path).
/// Kept for the SQL-parity test corpus (E-25); production execution now
/// runs the compiled SQL through Storage (E-19) so there is no N+1
/// enumeration.
#[cfg(test)]
pub(crate) fn execute_search_in_memory_scoped(
    storage: &Storage,
    plan: &SearchPlan,
    only_account: Option<&str>,
) -> SearchResult<Vec<String>> {
    // Enumerate every (account, thread) pair, mailbox by mailbox,
    // through the public list_threads API (folder = mailbox id).
    let mut mailbox_by_id: HashMap<String, Mailbox> = HashMap::new();
    let mut thread_keys: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for account in storage.list_accounts()? {
        if let Some(only) = only_account {
            if account.id != only {
                continue;
            }
        }
        for mailbox in storage.list_mailboxes(&account.id)? {
            mailbox_by_id.insert(mailbox.id.clone(), mailbox.clone());
            let mut offset: u64 = 0;
            loop {
                let request = ListThreadsRequest {
                    folder: mailbox.id.clone(),
                    query: None,
                    max_results: Some(500),
                    label_ids: None,
                    page_token: None,
                };
                let response = storage.list_threads(&request, 500, Some(offset))?;
                if response.threads.is_empty() {
                    break;
                }
                for listed in &response.threads {
                    let key = (account.id.clone(), listed.id.clone());
                    if seen.insert(key.clone()) {
                        thread_keys.push(key);
                    }
                }
                match response.next_page_token {
                    Some(token) => match token.trim().parse::<u64>() {
                        Ok(next_offset) if next_offset > offset => offset = next_offset,
                        _ => break,
                    },
                    None => break,
                }
            }
        }
    }

    let mut results: Vec<(String, String)> = Vec::new();
    for (account_id, thread_id) in &thread_keys {
        let thread = match storage.get_thread(account_id, thread_id) {
            Ok(thread) => thread,
            Err(mail_storage::StorageError::NotFound(_)) => continue,
            Err(err) => return Err(SearchError::Storage(err)),
        };
        let thread_labels = storage.list_thread_labels(account_id, thread_id)?;
        let mut newest_matching: Option<String> = None;
        for message in &thread.messages {
            let record = match storage.get_message(&message.id)? {
                Some(record) => record,
                None => synthesized_record(account_id, thread_id, message)?,
            };
            let mailbox = mailbox_by_id.get(&record.mailbox_id);
            let view = MsgView {
                record: &record,
                parsed: Some(message),
                mailbox,
                thread_labels: &thread_labels,
            };
            if evaluate(&plan.expr, &view) {
                let key = record.received_at.clone();
                let replace = newest_matching
                    .as_ref()
                    .is_none_or(|current| key > *current);
                if replace {
                    newest_matching = Some(key);
                }
            }
        }
        if let Some(key) = newest_matching {
            results.push((thread_id.clone(), key));
        }
    }
    results.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(results
        .into_iter()
        .map(|(thread_id, _)| thread_id)
        .collect())
}

/// Builds a MessageRecord from a ParsedMessage for messages whose row was
/// not found by id (defensive fallback; normally unreachable).
#[cfg(test)]
fn synthesized_record(
    account_id: &str,
    thread_id: &str,
    message: &ParsedMessage,
) -> SearchResult<MessageRecord> {
    let body_text = message
        .decoded_body
        .clone()
        .or_else(|| (!message.body.is_empty()).then(|| message.body.clone()));
    Ok(MessageRecord {
        id: message.id.clone(),
        account_id: account_id.to_string(),
        mailbox_id: String::new(),
        uid: 0,
        message_id: message.message_id.clone(),
        thread_id: thread_id.to_string(),
        subject: Some(message.subject.clone()),
        sender_name: message.sender.name.clone(),
        sender_email: Some(message.sender.email.clone()),
        received_at: message.received_on.clone(),
        unread: message.unread,
        flagged: message
            .tags
            .iter()
            .any(|tag| tag.id == "STARRED" || tag.id == "\\Flagged"),
        size: message
            .attachments
            .as_ref()
            .map_or(0, |atts| atts.iter().map(|a| a.size).sum()),
        category: message
            .tags
            .iter()
            .find(|tag| tag.r#type == "category")
            .map(|tag| tag.id.clone()),
        draft: message.is_draft == Some(true),
        moved_to: None,
        important: message.tags.iter().any(|tag| tag.id == "IMPORTANT"),
        body_text,
        parsed_json: Some(
            serde_json::to_string(message)
                .map_err(|err| SearchError::Storage(mail_storage::StorageError::Json(err)))?,
        ),
    })
}

// ---------- in-memory evaluation (mirrors sql.rs) ----------

#[cfg(test)]
struct MsgView<'a> {
    record: &'a MessageRecord,
    parsed: Option<&'a ParsedMessage>,
    mailbox: Option<&'a Mailbox>,
    /// thread_labels memberships for this thread (audit R3 P1-5):
    /// locally-applied user labels live only there, not in envelope tags.
    thread_labels: &'a [String],
}

#[cfg(test)]
fn evaluate(expr: &Expr, view: &MsgView<'_>) -> bool {
    match expr {
        Expr::Atom(atom) => evaluate_atom(atom, view),
        Expr::Not(inner) => !evaluate(inner, view),
        Expr::And(children) => children.iter().all(|c| evaluate(c, view)),
        Expr::Or(children) => children.iter().any(|c| evaluate(c, view)),
    }
}

#[cfg(test)]
fn tags_of<'a>(view: &MsgView<'a>) -> &'a [Tag] {
    static EMPTY: &[Tag] = &[];
    view.parsed.map_or(EMPTY, |parsed| parsed.tags.as_slice())
}

#[cfg(test)]
fn has_label(view: &MsgView<'_>, label: &str) -> bool {
    let record = view.record;
    match label {
        "UNREAD" => record.unread,
        "STARRED" => {
            record.flagged
                || tags_of(view)
                    .iter()
                    .any(|tag| tag.id == "STARRED" || tag.id == "\\Flagged")
        }
        "IMPORTANT" => {
            category_is(record, "important")
                || record.important
                || record.flagged
                || tags_of(view).iter().any(|tag| {
                    tag.id == "IMPORTANT"
                        || tag.id == "$Important"
                        || (tag.r#type == "category" && tag.id.eq_ignore_ascii_case("important"))
                })
        }
        "DRAFT" => {
            view.record.draft
                || view
                    .record
                    .moved_to
                    .as_deref()
                    .is_some_and(|m| m.eq_ignore_ascii_case("DRAFT"))
        }
        "INBOX" | "SENT" | "SPAM" | "TRASH" | "ARCHIVE" => {
            // moved_to is authoritative when present (audit R2 P1-7a).
            if let Some(moved) = view.record.moved_to.as_deref() {
                let canonical = if moved.eq_ignore_ascii_case("BIN") {
                    "TRASH"
                } else {
                    moved
                };
                canonical.eq_ignore_ascii_case(label)
            } else {
                mailbox_matches(view.mailbox, label)
            }
        }
        "CATEGORY_PERSONAL" => has_category(view, "personal", &["CATEGORY_PERSONAL", "Personal"]),
        "CATEGORY_PROMOTIONS" => {
            has_category(view, "promotions", &["CATEGORY_PROMOTIONS", "Promotions"])
        }
        "CATEGORY_UPDATES" => has_category(view, "updates", &["CATEGORY_UPDATES", "Updates"]),
        "CATEGORY_SOCIAL" => has_category(view, "social", &["CATEGORY_SOCIAL", "Social"]),
        "CATEGORY_FORUMS" => has_category(view, "forums", &["CATEGORY_FORUMS", "Forums"]),
        other => {
            tags_of(view).iter().any(|tag| tag.id == other)
                || view.thread_labels.iter().any(|l| l == other)
                || view.mailbox.is_some_and(|mailbox| mailbox.id == other)
        }
    }
}

#[cfg(test)]
fn category_is(record: &MessageRecord, value: &str) -> bool {
    record
        .category
        .as_deref()
        .is_some_and(|c| c.eq_ignore_ascii_case(value))
}

#[cfg(test)]
fn has_category(view: &MsgView<'_>, value: &str, tag_ids: &[&str]) -> bool {
    category_is(view.record, value)
        || tags_of(view).iter().any(|tag| {
            tag_ids.contains(&tag.id.as_str())
                || (tag.r#type == "category" && tag.id.eq_ignore_ascii_case(value))
        })
}

/// Mirrors the mailbox fragments mail-storage uses for system folders.
#[cfg(test)]
fn mailbox_matches(mailbox: Option<&Mailbox>, label: &str) -> bool {
    let Some(mailbox) = mailbox else {
        return false;
    };
    let special = mailbox
        .special_use
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let name = mailbox.name.to_ascii_lowercase();
    match label {
        "INBOX" => special.contains("inbox") || name == "inbox",
        "SENT" => {
            special.contains("sent") || matches!(name.as_str(), "sent" | "sent mail" | "sent items")
        }
        "SPAM" => {
            special.contains("junk")
                || special.contains("spam")
                || matches!(name.as_str(), "spam" | "junk")
        }
        "TRASH" => special.contains("trash") || matches!(name.as_str(), "trash" | "bin"),
        "ARCHIVE" => special.contains("archive") || name == "archive",
        _ => false,
    }
}

#[cfg(test)]
fn evaluate_atom(atom: &Atom, view: &MsgView<'_>) -> bool {
    match atom {
        Atom::True => true,
        Atom::Label(term) => has_label(view, &term.label) == term.present,
        Atom::Text(text) => text_matches(view, text),
        Atom::From(value) => {
            contains_ignore_case(record_sender_email(view), value)
                || contains_ignore_case(option_str(view.record.sender_name.as_deref()), value)
                || view.parsed.is_some_and(|p| {
                    contains_ignore_case(Some(p.sender.email.as_str()), value)
                        || contains_ignore_case(p.sender.name.as_deref(), value)
                })
        }
        Atom::To(value) => recipient_matches(view, value, RecipientField::To),
        Atom::Cc(value) => recipient_matches(view, value, RecipientField::Cc),
        Atom::Bcc(value) => recipient_matches(view, value, RecipientField::Bcc),
        Atom::ToMe => false,
        Atom::Subject(value) => {
            contains_ignore_case(subject_of(view), value)
                || view
                    .parsed
                    .is_some_and(|p| contains_ignore_case(Some(p.subject.as_str()), value))
        }
        Atom::HasAttachment(want) => has_attachment(view) == *want,
        Atom::HasImage(want) => has_image(view) == *want,
        Atom::DateAfter(date) => message_date(view).is_some_and(|d| d >= *date),
        Atom::DateBefore(date) => message_date(view).is_some_and(|d| d < *date),
    }
}

#[derive(Clone, Copy)]
#[cfg(test)]
enum RecipientField {
    To,
    Cc,
    Bcc,
}

#[cfg(test)]
fn recipient_matches(view: &MsgView<'_>, value: &str, field: RecipientField) -> bool {
    if let Some(parsed) = view.parsed {
        let list: &[mail_core::Participant] = match field {
            RecipientField::To => &parsed.to,
            RecipientField::Cc => parsed.cc.as_ref().map_or(&[], Vec::as_slice),
            RecipientField::Bcc => parsed.bcc.as_ref().map_or(&[], Vec::as_slice),
        };
        return list.iter().any(|participant| {
            contains_ignore_case(Some(participant.email.as_str()), value)
                || contains_ignore_case(participant.name.as_deref(), value)
        });
    }
    // Fallback without a parsed envelope: substring over parsed_json.
    view.record
        .parsed_json
        .as_deref()
        .is_some_and(|json| contains_ignore_case(Some(json), value))
}

#[cfg(test)]
fn record_sender_email<'a>(view: &MsgView<'a>) -> Option<&'a str> {
    view.record.sender_email.as_deref()
}

#[cfg(test)]
fn option_str(value: Option<&str>) -> Option<&str> {
    value
}

#[cfg(test)]
fn subject_of<'a>(view: &MsgView<'a>) -> Option<&'a str> {
    view.record.subject.as_deref()
}

#[cfg(test)]
fn contains_ignore_case(haystack: Option<&str>, needle: &str) -> bool {
    haystack.is_some_and(|h| h.to_lowercase().contains(&needle.to_lowercase()))
}

#[cfg(test)]
fn has_attachment(view: &MsgView<'_>) -> bool {
    if let Some(parsed) = view.parsed {
        return parsed
            .attachments
            .as_ref()
            .is_some_and(|atts| !atts.is_empty());
    }
    view.record
        .parsed_json
        .as_deref()
        .is_some_and(|json| json.contains("\"attachments\":[{"))
}

#[cfg(test)]
fn has_image(view: &MsgView<'_>) -> bool {
    if let Some(parsed) = view.parsed {
        return parsed.attachments.as_ref().is_some_and(|atts| {
            atts.iter()
                .any(|a| a.mime_type.to_ascii_lowercase().starts_with("image/"))
        });
    }
    view.record
        .parsed_json
        .as_deref()
        .is_some_and(|json| json.to_ascii_lowercase().contains("\"mimeType\":\"image/"))
}

#[cfg(test)]
fn message_date(view: &MsgView<'_>) -> Option<chrono::NaiveDate> {
    let received = &view.record.received_at;
    let day = received.get(..10)?;
    crate::query::parse_date(day)
}

/// FTS5 unicode61-style tokenization: lowercase alphanumeric runs.
#[cfg(test)]
fn fts_tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
}

/// Phrase match over the three FTS columns (subject, body_text,
/// sender_email), mirroring a quoted FTS5 MATCH phrase.
#[cfg(test)]
fn text_matches(view: &MsgView<'_>, term: &str) -> bool {
    let needle = fts_tokens(term);
    if needle.is_empty() {
        return false;
    }
    let fields: [Option<String>; 3] = [
        view.record
            .subject
            .clone()
            .or_else(|| view.parsed.map(|p| p.subject.clone())),
        view.record.body_text.clone().or_else(|| {
            view.parsed.and_then(|p| {
                p.decoded_body
                    .clone()
                    .or_else(|| (!p.body.is_empty()).then(|| p.body.clone()))
            })
        }),
        view.record
            .sender_email
            .clone()
            .or_else(|| view.parsed.map(|p| p.sender.email.clone())),
    ];
    fields.iter().flatten().any(|field| {
        let tokens = fts_tokens(field);
        tokens
            .windows(needle.len())
            .any(|window| window == needle.as_slice())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::{Attachment, Mailbox, ParsedMessage, Participant, Tag};
    use mail_storage::{AccountRecord, Storage};

    fn participant(name: Option<&str>, email: &str) -> Participant {
        Participant {
            name: name.map(str::to_string),
            email: email.to_string(),
        }
    }

    fn attachment(mime: &str) -> Attachment {
        Attachment {
            attachment_id: "att".to_string(),
            filename: "f".to_string(),
            mime_type: mime.to_string(),
            size: 10,
            body: String::new(),
            headers: Vec::new(),
        }
    }

    fn seed_parity(storage: &Storage) {
        storage
            .upsert_account(&AccountRecord::new("acc", "me@example.com", "imap"))
            .expect("account");
        let mut inbox = Mailbox::new("mb-in", "acc", "INBOX", 1000);
        inbox.special_use = Some("\\Inbox".to_string());
        storage.upsert_mailbox(&inbox).expect("mailbox");

        let mut messages: Vec<(&str, &str, ParsedMessage)> = Vec::new();
        let mut m1 = ParsedMessage {
            id: "m1".into(),
            title: "Alice".into(),
            subject: "First parity".into(),
            tags: vec![Tag::system("INBOX", "Inbox")],
            sender: Participant::new("Alice", "alice@example.com"),
            to: vec![participant(Some("Alice Smith"), "alice@example.com")],
            cc: Some(vec![participant(Some("Carol"), "carol@example.com")]),
            bcc: Some(vec![participant(None, "bob@example.com")]),
            received_on: "2026-01-01T10:00:00Z".into(),
            unread: true,
            body: "first body".into(),
            attachments: Some(vec![attachment("application/pdf")]),
            ..ParsedMessage::default()
        };
        let mut m2 = ParsedMessage {
            id: "m2".into(),
            title: "Bob".into(),
            subject: "Second parity".into(),
            tags: vec![Tag::system("INBOX", "Inbox")],
            sender: Participant::new("Bob", "bob@example.com"),
            to: vec![participant(None, "bob@example.com")],
            cc: None,
            bcc: None,
            received_on: "2026-01-02T10:00:00Z".into(),
            unread: false,
            body: "second body".into(),
            attachments: Some(vec![attachment("image/png")]),
            ..ParsedMessage::default()
        };
        let m3 = ParsedMessage {
            id: "m3".into(),
            title: "Alice".into(),
            subject: "Third parity".into(),
            tags: vec![Tag::system("INBOX", "Inbox")],
            sender: Participant::new("Alice", "alice@example.com"),
            to: vec![participant(Some("Alice Smith"), "alice@example.com")],
            cc: Some(vec![participant(Some("Bob Jones"), "bob@example.com")]),
            bcc: Some(vec![participant(None, "carol@example.com")]),
            received_on: "2026-01-03T10:00:00Z".into(),
            unread: true,
            body: "third body".into(),
            attachments: None,
            ..ParsedMessage::default()
        };
        let m4 = ParsedMessage {
            id: "m4".into(),
            title: "Me".into(),
            subject: "Fourth parity".into(),
            tags: vec![Tag::system("INBOX", "Inbox")],
            sender: Participant::new("Me", "me@example.com"),
            to: vec![participant(None, "me@example.com")],
            cc: None,
            bcc: Some(vec![participant(None, "hidden@example.com")]),
            received_on: "2026-01-04T10:00:00Z".into(),
            unread: false,
            body: "fourth body".into(),
            attachments: Some(vec![
                attachment("application/pdf"),
                attachment("IMAGE/JPEG"),
            ]),
            ..ParsedMessage::default()
        };
        // Clear is_draft explicitly (default None is fine).
        m1.unread = true;
        m2.unread = false;
        messages.push(("m1", "t1", m1));
        messages.push(("m2", "t2", m2));
        messages.push(("m3", "t3", m3));
        messages.push(("m4", "t4", m4));
        for (i, (id, thread, parsed)) in messages.iter().enumerate() {
            storage
                .upsert_parsed_message("acc", "mb-in", thread, (i + 1) as u64, parsed)
                .expect(id);
        }
    }

    #[test]
    fn sql_and_in_memory_agree_on_recipient_and_attachment_corpus() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("parity.db");
        let storage = Storage::open(&path).expect("open");
        seed_parity(&storage);
        let conn = rusqlite::Connection::open(&path).expect("raw conn");
        let corpus = [
            "to:alice@example.com",
            "to:ALICE",
            "to:smith",
            "cc:carol@example.com",
            "cc:jones",
            "cc:bob@example.com",
            "bcc:bob@example.com",
            "bcc:hidden@example.com",
            "bcc:carol@example.com",
            "to:me@example.com",
            "to:nobody@example.com",
            "has:attachment",
            "has:image",
            "-has:attachment",
            "-has:image",
            "NOT has:image",
            "NOT (to:alice@example.com OR cc:bob@example.com)",
            "has:attachment OR has:image",
            "to:alice@example.com cc:carol@example.com",
            "to:bob@example.com NOT is:unread",
            "cc:\"Bob Jones\"",
            "to:ALICE@EXAMPLE.COM",
        ];
        for query in corpus {
            let plan = crate::parse_query(query);
            let in_memory = execute_search_in_memory_scoped(&storage, &plan, None)
                .unwrap_or_else(|e| panic!("in-memory {query:?}: {e}"));
            let via_storage = execute_search(&storage, &plan)
                .unwrap_or_else(|e| panic!("storage {query:?}: {e}"));
            let via_sql =
                execute_search_sql(&conn, &plan).unwrap_or_else(|e| panic!("sql {query:?}: {e}"));
            assert_eq!(
                via_sql, in_memory,
                "SQL vs in-memory disagreement on {query:?}"
            );
            assert_eq!(
                via_storage, in_memory,
                "Storage vs in-memory disagreement on {query:?}"
            );
        }
    }
}
