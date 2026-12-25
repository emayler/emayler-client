use std::collections::HashMap;

use mail_core::{
    LabelRef, ListThreadsRequest, ListThreadsResponse, ListedThread, ParsedMessage,
    ThreadListSummary, ThreadResponse,
};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};

use crate::error::{StorageError, StorageResult};
use crate::records::{MessageBlobRecord, MessageRecord, StoredThreadSummary};
use crate::Storage;

fn require_nonempty(field: &str, value: &str) -> StorageResult<()> {
    if value.trim().is_empty() {
        return Err(StorageError::InvalidInput(format!(
            "{field} must not be empty"
        )));
    }
    Ok(())
}

const MESSAGE_COLUMNS: &str = "m.id AS id, m.account_id AS account_id, \
    m.mailbox_id AS mailbox_id, m.uid AS uid, m.message_id AS message_id, \
    m.thread_id AS thread_id, m.subject AS subject, \
    m.sender_name AS sender_name, m.sender_email AS sender_email, \
    m.received_at AS received_at, m.unread AS unread, m.flagged AS flagged, \
    m.size AS size, m.category AS category, m.draft AS draft, \
    m.body_text AS body_text, m.parsed_json AS parsed_json, \
    m.moved_to AS moved_to, m.important AS important";

fn message_from_row(row: &Row<'_>) -> rusqlite::Result<MessageRecord> {
    Ok(MessageRecord {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        mailbox_id: row.get("mailbox_id")?,
        uid: u64::try_from(row.get::<_, i64>("uid")?).unwrap_or(0),
        message_id: row.get("message_id")?,
        thread_id: row.get("thread_id")?,
        subject: row.get("subject")?,
        sender_name: row.get("sender_name")?,
        sender_email: row.get("sender_email")?,
        received_at: row.get("received_at")?,
        unread: row.get::<_, i64>("unread")? != 0,
        flagged: row.get::<_, i64>("flagged")? != 0,
        size: u64::try_from(row.get::<_, i64>("size")?).unwrap_or(0),
        category: row.get("category")?,
        draft: row.get::<_, i64>("draft")? != 0,
        body_text: row.get("body_text")?,
        parsed_json: row.get("parsed_json")?,
        moved_to: row.get("moved_to")?,
        important: row.get::<_, i64>("important")? != 0,
    })
}

/// Prefix marking a zlib-compressed blob payload (`EMZ1` + raw deflate
/// stream). Rows written before blob compression existed carry plain
/// bytes with no prefix; readers detect the prefix and pass plain rows
/// through unchanged, so old and new formats coexist indefinitely and
/// the background migration only has to rewrite rows opportunistically.
const BLOB_MAGIC: &[u8] = b"EMZ1";
/// Blobs smaller than this are stored plain (header overhead would eat
/// the gain and tiny bodies are already cheap).
const MIN_COMPRESS_BYTES: usize = 512;
/// Blobs larger than this are stored plain: they are almost always
/// already-compressed attachments (base64 payloads included), where a
/// compression pass costs CPU for a few percent at best.
const MAX_COMPRESS_BYTES: usize = 1024 * 1024;

/// Compresses a blob for storage when that actually shrinks it;
/// otherwise returns the plain bytes (no magic prefix).
fn encode_blob(data: &[u8]) -> Vec<u8> {
    if !(MIN_COMPRESS_BYTES..=MAX_COMPRESS_BYTES).contains(&data.len()) {
        return data.to_vec();
    }
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    if encoder.write_all(data).is_err() {
        return data.to_vec();
    }
    match encoder.finish() {
        Ok(body) if body.len() + BLOB_MAGIC.len() < data.len() => {
            let mut out = Vec::with_capacity(BLOB_MAGIC.len() + body.len());
            out.extend_from_slice(BLOB_MAGIC);
            out.extend_from_slice(&body);
            out
        }
        _ => data.to_vec(),
    }
}

/// Reverses [`encode_blob`]. Plain (legacy or unprofitable) payloads are
/// returned unchanged. A payload carrying the magic prefix that fails
/// to decompress is also returned unchanged: the stored bytes are the
/// ground truth, and surfacing corrupt compressed data as the raw
/// stored bytes keeps one bad row from breaking thread reads.
fn decode_blob(data: &[u8]) -> Vec<u8> {
    let Some(body) = data.strip_prefix(BLOB_MAGIC) else {
        return data.to_vec();
    };
    use std::io::Read as _;
    let mut out = Vec::with_capacity(body.len() * 3);
    match flate2::read::ZlibDecoder::new(body).read_to_end(&mut out) {
        Ok(_) => out,
        Err(_) => data.to_vec(),
    }
}

/// Decodes a text body read back as bytes. Plain TEXT (all current
/// writes) reads back as its UTF-8 bytes; compressed BLOB payloads
/// (only ever written by a brief intermediate build) decompress.
fn decode_text(bytes: Vec<u8>) -> String {
    let decoded = decode_blob(&bytes);
    String::from_utf8(decoded)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Reads a body_text cell in either storage format: plain TEXT (all
/// current writes) or compressed BLOB bytes from an intermediate
/// build. rusqlite refuses TEXT→`Vec<u8>` reads, hence the Value match.
fn body_text_from_value(value: rusqlite::types::Value) -> Option<String> {
    match value {
        rusqlite::types::Value::Text(text) => Some(text),
        rusqlite::types::Value::Blob(bytes) => Some(decode_text(bytes)),
        _ => None,
    }
}

/// Raw bytes of a BLOB-or-TEXT cell, for the migration chunk which
/// must handle legacy TEXT body_text values too.
fn bytes_from_value(value: rusqlite::types::Value) -> Option<Vec<u8>> {
    match value {
        rusqlite::types::Value::Text(text) => Some(text.into_bytes()),
        rusqlite::types::Value::Blob(bytes) => Some(bytes),
        _ => None,
    }
}

fn blob_from_row(row: &Row<'_>) -> rusqlite::Result<MessageBlobRecord> {
    Ok(MessageBlobRecord {
        message_id: row.get("message_id")?,
        raw_mime: row
            .get::<_, Option<Vec<u8>>>("raw_mime")?
            .map(|bytes| decode_blob(&bytes)),
        processed_html: row.get("processed_html")?,
        body_text: body_text_from_value(row.get::<_, rusqlite::types::Value>("body_text")?),
    })
}

/// Returns a copy of `parsed_json` with the envelope's `processedHtml`
/// and `decodedBody` bodies cleared when they are byte-identical to the
/// blob columns stored alongside (`processed_html` / `body_text`). The
/// envelope otherwise repeats both bodies verbatim, roughly tripling
/// the stored size of every message (`body` is kept: on read-back it
/// cannot be reconstructed from the blobs — see
/// `MessageRecord::to_parsed_message`, whose blob overlay already
/// restores `processedHtml`, and `decodedBody` from the blob text, so
/// reads are unchanged). Returns `None` when nothing changed or the
/// JSON does not parse, so callers keep the original payload.
fn strip_parsed_json_blob_dupes(
    parsed_json: &str,
    processed_html: Option<&str>,
    body_text: Option<&str>,
) -> Option<String> {
    if processed_html.is_none() && body_text.is_none() {
        return None;
    }
    let mut value: serde_json::Value = serde_json::from_str(parsed_json).ok()?;
    let object = value.as_object_mut()?;
    let mut changed = false;
    if let Some(html) = processed_html {
        if object
            .get("processedHtml")
            .and_then(serde_json::Value::as_str)
            == Some(html)
        {
            object.insert(
                "processedHtml".to_string(),
                serde_json::Value::String(String::new()),
            );
            changed = true;
        }
    }
    if let Some(text) = body_text {
        if object
            .get("decodedBody")
            .and_then(serde_json::Value::as_str)
            == Some(text)
        {
            object.insert("decodedBody".to_string(), serde_json::Value::Null);
            changed = true;
        }
    }
    if changed {
        serde_json::to_string(&value).ok()
    } else {
        None
    }
}

fn blob_for(conn: &Connection, message_id: &str) -> StorageResult<Option<MessageBlobRecord>> {
    let mut stmt = conn.prepare(
        "SELECT message_id, raw_mime, processed_html, body_text \
         FROM message_blobs WHERE message_id = ?1",
    )?;
    let mut rows = stmt.query(params![message_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(blob_from_row(row)?)),
        None => Ok(None),
    }
}

/// Precomputed search-index columns derived from a message envelope before
/// acquiring the connection lock (E-19/E-25/E-06).
#[derive(Default)]
struct MessageSearchIndex {
    /// (field, lowercased email, lowercased name) for to/cc/bcc entries.
    recipients: Vec<(String, String, String)>,
    /// Compact serialized tags array from the envelope.
    tags_json: Option<String>,
    has_attachment: bool,
    has_image: bool,
}

impl MessageSearchIndex {
    fn from_parsed_json(parsed_json: Option<&str>) -> MessageSearchIndex {
        let Some(json) = parsed_json.filter(|text| !text.trim().is_empty()) else {
            return MessageSearchIndex::default();
        };
        let Ok(parsed) = serde_json::from_str::<ParsedMessage>(json) else {
            return MessageSearchIndex::default();
        };
        let mut recipients = Vec::new();
        let mut collect = |field: &str, list: &[mail_core::Participant]| {
            for participant in list {
                recipients.push((
                    field.to_string(),
                    participant.email.to_lowercase(),
                    participant
                        .name
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase(),
                ));
            }
        };
        collect("to", &parsed.to);
        if let Some(cc) = &parsed.cc {
            collect("cc", cc);
        }
        if let Some(bcc) = &parsed.bcc {
            collect("bcc", bcc);
        }
        let has_attachment = parsed
            .attachments
            .as_ref()
            .is_some_and(|atts| !atts.is_empty());
        let has_image = parsed.attachments.as_ref().is_some_and(|atts| {
            atts.iter()
                .any(|att| att.mime_type.to_ascii_lowercase().starts_with("image/"))
        });
        let tags_json = serde_json::to_string(&parsed.tags).ok();
        MessageSearchIndex {
            recipients,
            tags_json,
            has_attachment,
            has_image,
        }
    }
}

/// Whether a mailbox maps to the Sent folder (system_label SENT or
/// special-use/name convention). Matches the historical is_known_contact
/// folder predicate.
fn mailbox_is_sent(conn: &Connection, mailbox_id: &str) -> StorageResult<bool> {
    let is_sent: i64 = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM mailboxes mb \
             LEFT JOIN folder_sync_state s ON s.mailbox_id = mb.id \
             WHERE mb.id = ?1 \
               AND (s.system_label = 'SENT' \
                    OR lower(coalesce(mb.special_use, '')) LIKE '%sent%' \
                    OR lower(mb.name) IN ('sent', 'sent mail', 'sent items')))",
        params![mailbox_id],
        |row| row.get(0),
    )?;
    Ok(is_sent != 0)
}

/// Replaces the structured recipient rows (and Sent contacts) for one
/// message. Runs inside the caller's transaction.
fn write_message_search_index(
    conn: &Connection,
    message_id: &str,
    account_id: &str,
    thread_id: &str,
    index: &MessageSearchIndex,
    mailbox_sent: bool,
) -> StorageResult<()> {
    conn.execute(
        "INSERT INTO message_meta(message_id, account_id, thread_id, has_attachment, has_image, tags_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(message_id) DO UPDATE SET \
             account_id = excluded.account_id, \
             thread_id = excluded.thread_id, \
             has_attachment = excluded.has_attachment, \
             has_image = excluded.has_image, \
             tags_json = excluded.tags_json",
        params![
            message_id,
            account_id,
            thread_id,
            i64::from(index.has_attachment),
            i64::from(index.has_image),
            index.tags_json,
        ],
    )?;
    conn.execute(
        "DELETE FROM message_recipients WHERE message_id = ?1",
        params![message_id],
    )?;
    if index.recipients.is_empty() {
        return Ok(());
    }
    {
        let mut insert = conn.prepare_cached(
            "INSERT OR IGNORE INTO message_recipients(message_id, field, email_lower, name_lower) \
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (field, email_lower, name_lower) in &index.recipients {
            insert.execute(params![message_id, field, email_lower, name_lower])?;
        }
    }
    if mailbox_sent {
        let mut insert = conn.prepare_cached(
            "INSERT OR IGNORE INTO contacts(account_id, email_lower) VALUES (?1, ?2)",
        )?;
        for (_, email_lower, _) in &index.recipients {
            if !email_lower.is_empty() {
                insert.execute(params![account_id, email_lower])?;
            }
        }
    }
    Ok(())
}

/// SQL fragment (against aliases m and mb) selecting messages in a folder.
/// `param` renders a numbered placeholder for the custom-folder value when
/// the folder is not a known system folder.
///
/// Effective folder (migration 0004): a message with moved_to set lives
/// in that system folder regardless of its origin mailbox; the mailbox
/// special_use/name mapping only applies while moved_to IS NULL. This
/// is what makes local archive/bin/spam moves show up in the target
/// folder (and disappear from the source) without rewriting mailbox_id,
/// whose (mailbox, uid) identity must stay stable for sync.
/// Active snoozes compare wake_at against SQLite's strftime('now') in
/// the same normalized YYYY-MM-DDTHH:MM:SSZ form snooze_thread stores,
/// so string comparison is chronological and expired snoozes fall out
/// of the snoozed folder at read time with no background waker.
fn folder_fragment_aliased(
    folder: &str,
    msg: &str,
    mb: &str,
    param: &mut dyn FnMut() -> String,
) -> String {
    match folder.trim().to_ascii_lowercase().as_str() {
        "" | "inbox" => format!(
            "({msg}.moved_to = 'INBOX' OR ({msg}.moved_to IS NULL AND (lower(coalesce({mb}.special_use, '')) LIKE '%inbox%' OR lower({mb}.name) = 'inbox')))"
        ),
        "sent" => format!(
            "({msg}.moved_to = 'SENT' OR ({msg}.moved_to IS NULL AND (lower(coalesce({mb}.special_use, '')) LIKE '%sent%' OR lower({mb}.name) IN ('sent', 'sent mail', 'sent items'))))"
        ),
        "draft" | "drafts" => format!("({msg}.draft = 1 OR {msg}.moved_to = 'DRAFT')"),
        "trash" | "bin" => format!(
            "({msg}.moved_to = 'TRASH' OR ({msg}.moved_to IS NULL AND (lower(coalesce({mb}.special_use, '')) LIKE '%trash%' OR lower({mb}.name) IN ('trash', 'bin'))))"
        ),
        "archive" => format!(
            "({msg}.moved_to = 'ARCHIVE' OR ({msg}.moved_to IS NULL AND (lower(coalesce({mb}.special_use, '')) LIKE '%archive%' OR lower({mb}.name) = 'archive')))"
        ),
        "spam" | "junk" => format!(
            "({msg}.moved_to = 'SPAM' OR ({msg}.moved_to IS NULL AND (lower(coalesce({mb}.special_use, '')) LIKE '%junk%' OR lower(coalesce({mb}.special_use, '')) LIKE '%spam%' OR lower({mb}.name) IN ('spam', 'junk'))))"
        ),
        // Starred mail from every folder but Trash and Spam.
        "starred" => format!(
            "(({msg}.flagged = 1 OR EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = {msg}.thread_id AND tl.account_id = {msg}.account_id AND tl.label_id = 'STARRED')) AND NOT coalesce({}, 0) AND NOT coalesce({}, 0))",
            folder_fragment_aliased("trash", msg, mb, param),
            folder_fragment_aliased("spam", msg, mb, param),
        ),
        "unread" => format!("{msg}.unread = 1"),
        "important" => format!(
            "({msg}.important = 1 OR EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = {msg}.thread_id AND tl.account_id = {msg}.account_id AND tl.label_id = 'IMPORTANT') OR lower(coalesce({msg}.category, '')) = 'important' OR {msg}.flagged = 1)"
        ),
        "snoozed" | "snooze" => format!(
            "(EXISTS (SELECT 1 FROM snoozed_threads st WHERE st.thread_id = {msg}.thread_id AND st.account_id = {msg}.account_id AND st.wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now')) OR EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = {msg}.thread_id AND tl.account_id = {msg}.account_id AND tl.label_id = 'SNOOZED'))"
        ),
        "all" | "all mail" | "allmail" => format!("{msg}.draft = 0"),
        _ => {
            let p = param();
            format!(
                "(lower({mb}.name) = lower({p}) OR {mb}.id = {p} \
                 OR lower(coalesce({mb}.special_use, '')) = lower({p}) \
                 OR upper(coalesce({msg}.moved_to, '')) = upper({p}))"
            )
        }
    }
}

fn folder_fragment(folder: &str, param: &mut dyn FnMut() -> String) -> String {
    folder_fragment_aliased(folder, "m", "mb", param)
}

fn bind_param(params: &mut Vec<rusqlite::types::Value>, value: rusqlite::types::Value) -> String {
    params.push(value);
    format!("?{}", params.len())
}

enum ListScope {
    Row,
    Thread,
}

/// Appends the shared account/folder/snoozed/label scope predicates used
/// by list_threads, search page, and unified inbox queries. In `Thread`
/// scope each predicate checks thread membership through an EXISTS over
/// messages (used by search, where the outer row is a matching message
/// that may live in a different folder than the thread's folder label).
fn push_list_scope_conditions(
    params: &mut Vec<rusqlite::types::Value>,
    conditions: &mut Vec<String>,
    account_id: Option<&str>,
    folder: &str,
    label_ids: Option<&[String]>,
    scope: ListScope,
) {
    if let Some(account) = account_id {
        let p = bind_param(params, rusqlite::types::Value::Text(account.to_string()));
        conditions.push(format!("m.account_id = {p}"));
    }
    let folder_lower = folder.trim().to_ascii_lowercase();
    let is_known_folder = matches!(
        folder_lower.as_str(),
        "" | "inbox"
            | "sent"
            | "draft"
            | "drafts"
            | "trash"
            | "bin"
            | "archive"
            | "spam"
            | "junk"
            | "starred"
            | "unread"
            | "important"
            | "snoozed"
            | "snooze"
            | "all"
            | "all mail"
            | "allmail"
    );
    let folder_fragment_for = |params: &mut Vec<rusqlite::types::Value>, msg: &str, mb: &str| {
        if is_known_folder {
            let mut no_param = || "?1".to_string();
            folder_fragment_aliased(folder, msg, mb, &mut no_param)
        } else {
            let p = bind_param(params, rusqlite::types::Value::Text(folder.to_string()));
            let p2 = p.clone();
            let p3 = p.clone();
            let mut iter = [p, p2, p3].into_iter();
            folder_fragment_aliased(folder, msg, mb, &mut || {
                iter.next().unwrap_or_else(|| "?1".to_string())
            })
        }
    };
    match scope {
        ListScope::Row => {
            conditions.push(folder_fragment_for(params, "m", "mb"));
        }
        ListScope::Thread => {
            let fragment = folder_fragment_for(params, "fm", "fmb");
            conditions.push(format!(
                "EXISTS (SELECT 1 FROM messages fm JOIN mailboxes fmb ON fmb.id = fm.mailbox_id \
                 WHERE fm.account_id = m.account_id AND fm.thread_id = m.thread_id AND {fragment})"
            ));
        }
    }
    if folder_lower != "snoozed" && folder_lower != "snooze" {
        conditions.push(
            "NOT EXISTS (SELECT 1 FROM snoozed_threads st WHERE st.thread_id = m.thread_id AND st.account_id = m.account_id AND st.wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now')) \
             AND NOT EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = m.thread_id AND tl.account_id = m.account_id AND tl.label_id = 'SNOOZED')"
                .to_string(),
        );
    }
    let Some(labels) = label_ids else {
        return;
    };
    for label in labels {
        if label.trim().is_empty() {
            continue;
        }
        let upper = label.trim().to_ascii_uppercase();
        let make_label_predicate = |params: &mut Vec<rusqlite::types::Value>,
                                    msg: &str|
         -> String {
            if upper == "STARRED" {
                let p_label = bind_param(params, rusqlite::types::Value::Text(label.clone()));
                return format!(
                    "({msg}.flagged = 1 OR EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = {msg}.thread_id AND tl.account_id = {msg}.account_id AND tl.label_id = {p_label}))"
                );
            }
            if upper == "UNREAD" {
                return format!("({msg}.unread = 1)");
            }
            let json_escaped = label.replace('\\', "\\\\").replace('"', "\\\"");
            let pattern = format!("%\"id\":\"{}\"%", escape_like(&json_escaped));
            let p = bind_param(params, rusqlite::types::Value::Text(pattern));
            let p_label = bind_param(params, rusqlite::types::Value::Text(label.clone()));
            let moved_label = match label.trim().to_ascii_uppercase().as_str() {
                "BIN" => "TRASH".to_string(),
                other => other.to_string(),
            };
            let p_moved = bind_param(params, rusqlite::types::Value::Text(moved_label));
            format!(
                "(COALESCE( \
                     (SELECT CASE WHEN mm.tags_json IS NOT NULL AND mm.tags_json LIKE {p} ESCAPE '\\' \
                                  THEN 1 ELSE 0 END \
                      FROM message_meta mm WHERE mm.message_id = {msg}.id), \
                     CASE WHEN json_valid({msg}.parsed_json) \
                               AND json_type({msg}.parsed_json, '$.tags') = 'array' \
                               AND json_extract({msg}.parsed_json, '$.tags') LIKE {p} ESCAPE '\\' \
                          THEN 1 ELSE 0 END) = 1 \
                 OR EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = {msg}.thread_id AND tl.account_id = {msg}.account_id AND tl.label_id = {p_label}) \
                 OR {msg}.moved_to = {p_moved})"
            )
        };
        match scope {
            ListScope::Row => {
                let predicate = make_label_predicate(params, "m");
                // Preserve the stored-summary LIKE arm in row scope.
                // (tags_json already covers live message tags.)
                conditions.push(predicate);
            }
            ListScope::Thread => {
                let predicate = make_label_predicate(params, "fm");
                conditions.push(format!(
                    "EXISTS (SELECT 1 FROM messages fm WHERE fm.account_id = m.account_id AND fm.thread_id = m.thread_id AND {predicate})"
                ));
            }
        }
    }
}

/// Splits a search query into FTS5 terms plus SQL conditions for Gmail-style
/// is: operators (is:unread, is:starred, is:draft, is:inbox, is:sent,
/// is:important, is:personal/promotions/updates, is:read).
struct ParsedQuery {
    fts_terms: Vec<String>,
    conditions: Vec<String>,
}

fn parse_query(query: &str, param: &mut dyn FnMut() -> String) -> ParsedQuery {
    let mut parsed = ParsedQuery {
        fts_terms: Vec::new(),
        conditions: Vec::new(),
    };
    for raw_token in query.split_whitespace() {
        // Strip C0/C1 control characters (including NUL) before any FTS5
        // use: a NUL inside the quoted phrase truncates it for the FTS5
        // query parser and fails with "unterminated string". Sanitized
        // terms simply search for the remaining text (or nothing).
        let stripped: String = raw_token.chars().filter(|c| !c.is_control()).collect();
        if stripped.is_empty() {
            continue;
        }
        let token = stripped.as_str();
        let lowered = token.to_ascii_lowercase();
        if let Some(rest) = lowered.strip_prefix("is:") {
            match rest {
                "unread" => parsed.conditions.push("m.unread = 1".to_string()),
                "read" => parsed.conditions.push("m.unread = 0".to_string()),
                "starred" | "flagged" => parsed.conditions.push("m.flagged = 1".to_string()),
                "draft" | "drafts" => parsed.conditions.push("m.draft = 1".to_string()),
                "important" => parsed.conditions.push(
                    "(m.important = 1 OR EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = m.thread_id AND tl.account_id = m.account_id AND tl.label_id = 'IMPORTANT') OR lower(coalesce(m.category, '')) = 'important' OR m.flagged = 1)".to_string(),
                ),
                "personal" | "promotions" | "updates" => parsed
                    .conditions
                    .push(format!("lower(coalesce(m.category, '')) = '{rest}'")),
                "inbox" | "sent" | "archive" | "spam" | "junk" | "trash" | "bin" => {
                    let fragment = folder_fragment(rest, &mut || param());
                    parsed.conditions.push(fragment);
                }
                _ => {}
            }
            continue;
        }
        let cleaned = token.trim_matches(|c: char| {
            c == '"' || c == '\'' || c == '(' || c == ')' || c == ',' || c == ';'
        });
        if cleaned.chars().any(char::is_alphanumeric) {
            parsed
                .fts_terms
                .push(format!("\"{}\"", cleaned.replace('"', "\"\"")));
        }
    }
    parsed
}

/// Escapes LIKE metacharacters (backslash, percent, underscore) so a value
/// is matched literally when the query uses ESCAPE '\'.
fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("\\%"),
            '_' => out.push_str("\\_"),
            other => out.push(other),
        }
    }
    out
}
fn in_placeholders(count: usize) -> String {
    (1..=count)
        .map(|i| format!("?{i}"))
        .collect::<Vec<String>>()
        .join(", ")
}

/// Rowid of the message with this id, if any.
fn message_rowid_by_id(conn: &Connection, id: &str) -> StorageResult<Option<i64>> {
    let mut stmt = conn.prepare_cached("SELECT rowid FROM messages WHERE id = ?1")?;
    let mut rows = stmt.query(params![id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row.get::<_, i64>(0)?)),
        None => Ok(None),
    }
}

/// Rowid of the message occupying this (mailbox_id, uid) slot, if any.
fn message_rowid_by_slot(
    conn: &Connection,
    mailbox_id: &str,
    uid: i64,
) -> StorageResult<Option<i64>> {
    let mut stmt =
        conn.prepare_cached("SELECT rowid FROM messages WHERE mailbox_id = ?1 AND uid = ?2")?;
    let mut rows = stmt.query(params![mailbox_id, uid])?;
    match rows.next()? {
        Some(row) => Ok(Some(row.get::<_, i64>(0)?)),
        None => Ok(None),
    }
}

fn message_id_exists_in(
    conn: &Connection,
    account_id: &str,
    message_id: &str,
) -> StorageResult<bool> {
    let mut stmt = conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE account_id = ?1 AND message_id = ?2)",
    )?;
    let mut rows = stmt.query(params![account_id, message_id])?;
    match rows.next()? {
        Some(row) => Ok(row.get::<_, i64>(0)? != 0),
        None => Ok(false),
    }
}
/// Lightweight per-message columns used to derive list summaries without
/// loading blobs or full parsed_json envelopes (E-05).
#[derive(Debug, Clone)]
struct LightMessageRow {
    id: String,
    draft: bool,
    unread: bool,
    flagged: bool,
    important: bool,
    moved_to: Option<String>,
    tags_json: Option<String>,
}

impl LightMessageRow {
    /// Rebuilds the message tags exactly like MessageRecord::to_parsed_message
    /// overlays moved_to, flagged, and important onto the envelope tags.
    fn effective_tags(&self) -> Vec<mail_core::Tag> {
        let mut tags: Vec<mail_core::Tag> = self
            .tags_json
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default();
        if let Some(target) = &self.moved_to {
            let is_folder_tag = |id: &str| {
                matches!(
                    id.to_ascii_uppercase().as_str(),
                    "INBOX" | "SENT" | "DRAFT" | "DRAFTS" | "SPAM" | "TRASH" | "BIN" | "ARCHIVE"
                )
            };
            tags.retain(|tag| !is_folder_tag(&tag.id));
            let target_upper = target.to_ascii_uppercase();
            let display = match target_upper.as_str() {
                "INBOX" => "Inbox",
                "SENT" => "Sent",
                "DRAFT" => "Draft",
                "SPAM" => "Spam",
                "TRASH" => "Trash",
                "ARCHIVE" => "Archive",
                other => other,
            };
            tags.push(mail_core::Tag::system(target.clone(), display));
        }
        if self.flagged {
            if !tags
                .iter()
                .any(|tag| tag.id.eq_ignore_ascii_case("STARRED"))
            {
                tags.push(mail_core::Tag::system("STARRED", "STARRED"));
            }
        } else {
            tags.retain(|tag| !tag.id.eq_ignore_ascii_case("STARRED") && tag.id != "\\Flagged");
        }
        if self.important {
            if !tags
                .iter()
                .any(|tag| tag.id.eq_ignore_ascii_case("IMPORTANT"))
            {
                tags.push(mail_core::Tag::system("IMPORTANT", "IMPORTANT"));
            }
        } else {
            tags.retain(|tag| !tag.id.eq_ignore_ascii_case("IMPORTANT") && tag.id != "$Important");
        }
        tags
    }
}

struct ThreadLiveInfo {
    labels: Vec<LabelRef>,
    has_unread: bool,
    total_replies: u32,
    has_draft: bool,
    latest_id: Option<String>,
    unread_by_id: HashMap<String, bool>,
}

fn compute_live_info(
    rows: &[LightMessageRow],
    memberships: &[(String, Option<String>)],
) -> ThreadLiveInfo {
    let mut labels: Vec<LabelRef> = Vec::new();
    for row in rows {
        for tag in row.effective_tags() {
            let candidate = LabelRef::new(tag.id.clone(), tag.name.clone());
            if !labels.contains(&candidate) {
                labels.push(candidate);
            }
        }
    }
    for (label_id, name) in memberships {
        if !labels.iter().any(|existing| existing.id == *label_id) {
            labels.push(LabelRef::new(
                label_id.clone(),
                name.clone().unwrap_or_else(|| label_id.clone()),
            ));
        }
    }
    let total_replies = rows.iter().filter(|row| !row.draft).count();
    let latest_id = rows
        .iter()
        .rev()
        .find(|row| !row.draft)
        .map(|r| r.id.clone());
    ThreadLiveInfo {
        labels,
        has_unread: rows.iter().any(|row| row.unread),
        total_replies: u32::try_from(total_replies).unwrap_or(u32::MAX),
        has_draft: rows.iter().any(|row| row.draft),
        latest_id,
        unread_by_id: rows
            .iter()
            .map(|row| (row.id.clone(), row.unread))
            .collect(),
    }
}

enum ParsedStoredSummary {
    List(ThreadListSummary),
    V1(StoredThreadSummary),
    Absent,
}

fn parse_stored_summary_enum(text: Option<&str>) -> ParsedStoredSummary {
    let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
        return ParsedStoredSummary::Absent;
    };
    if let Ok(mut summary) = serde_json::from_str::<ThreadListSummary>(text) {
        summary.strip_bodies();
        return ParsedStoredSummary::List(summary);
    }
    match serde_json::from_str::<StoredThreadSummary>(text) {
        Ok(stored) if stored.v == StoredThreadSummary::VERSION_V1 => {
            ParsedStoredSummary::V1(stored)
        }
        _ => ParsedStoredSummary::Absent,
    }
}

fn strip_latest_bodies(latest: &mut ParsedMessage) {
    latest.body = String::new();
    latest.processed_html = String::new();
    latest.blob_url = String::new();
    latest.decoded_body = None;
    latest.attachments = None;
}

fn build_thread_summary(
    stored: ParsedStoredSummary,
    live: &ThreadLiveInfo,
    computed_latest: Option<ParsedMessage>,
) -> Option<ThreadListSummary> {
    let computed_summary = computed_latest.map(|mut latest| {
        let is_group_thread = latest.recipient_count() > 1;
        strip_latest_bodies(&mut latest);
        ThreadListSummary {
            latest,
            labels: live.labels.clone(),
            has_unread: live.has_unread,
            total_replies: live.total_replies,
            has_draft: live.has_draft,
            is_group_thread,
        }
    });
    let stored_summary = match stored {
        ParsedStoredSummary::List(mut summary) => {
            summary.strip_bodies();
            Some(summary)
        }
        ParsedStoredSummary::V1(snapshot) => {
            let mut latest = snapshot.latest.clone();
            strip_latest_bodies(&mut latest);
            let is_group_thread = latest.recipient_count() > 1;
            Some(ThreadListSummary {
                latest,
                labels: live.labels.clone(),
                has_unread: live.has_unread,
                total_replies: live.total_replies,
                has_draft: live.has_draft,
                is_group_thread,
            })
        }
        ParsedStoredSummary::Absent => None,
    };
    let computed_exists = live.latest_id.is_some();
    match (stored_summary, computed_exists) {
        (Some(mut stored_summary), true) => {
            let latest_is_live = live.unread_by_id.contains_key(&stored_summary.latest.id);
            if !latest_is_live {
                computed_summary
            } else {
                stored_summary.labels = live.labels.clone();
                stored_summary.has_unread = live.has_unread;
                stored_summary.has_draft = live.has_draft;
                stored_summary.total_replies = live.total_replies;
                stored_summary.is_group_thread = stored_summary.latest.recipient_count() > 1;
                if let Some(unread) = live.unread_by_id.get(&stored_summary.latest.id) {
                    stored_summary.latest.unread = *unread;
                }
                Some(stored_summary)
            }
        }
        (Some(stored_summary), false) => {
            if live.unread_by_id.contains_key(&stored_summary.latest.id) {
                Some(stored_summary)
            } else {
                None
            }
        }
        (None, true) => computed_summary,
        (None, false) => None,
    }
}

fn load_light_messages_for_thread(
    conn: &Connection,
    account_id: &str,
    thread_ids: &[String],
) -> StorageResult<HashMap<String, Vec<LightMessageRow>>> {
    let mut out: HashMap<String, Vec<LightMessageRow>> = HashMap::new();
    for chunk in thread_ids.chunks(400) {
        let placeholders = (2..=(chunk.len() + 1))
            .map(|i| format!("?{i}"))
            .collect::<Vec<String>>()
            .join(", ");
        let sql = format!(
            "SELECT m.id, m.thread_id, m.draft, m.unread, m.flagged, \
                    m.important, m.moved_to, \
                    CASE WHEN mm.message_id IS NOT NULL THEN mm.tags_json \
                         WHEN json_valid(m.parsed_json) \
                              AND json_type(m.parsed_json, '$.tags') = 'array' \
                         THEN json_extract(m.parsed_json, '$.tags') \
                         ELSE NULL END AS tags_json \
             FROM messages m LEFT JOIN message_meta mm ON mm.message_id = m.id \
             WHERE m.account_id = ?1 AND m.thread_id IN ({placeholders}) \
             ORDER BY m.thread_id ASC, m.received_at ASC, m.uid ASC, m.id ASC"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(account_id.to_string())];
        values.extend(
            chunk
                .iter()
                .map(|id| rusqlite::types::Value::Text(id.clone())),
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter().cloned()), |row| {
            Ok((
                row.get::<_, String>(1)?,
                LightMessageRow {
                    id: row.get(0)?,
                    draft: row.get::<_, i64>(2)? != 0,
                    unread: row.get::<_, i64>(3)? != 0,
                    flagged: row.get::<_, i64>(4)? != 0,
                    important: row.get::<_, i64>(5)? != 0,
                    moved_to: row.get(6)?,
                    tags_json: row.get(7)?,
                },
            ))
        })?;
        for row in rows {
            let (thread_id, row) = row?;
            out.entry(thread_id).or_default().push(row);
        }
    }
    // The list pencil must show exactly the drafts the thread view shows:
    // mirror rows of discarded drafts are hidden there, and local drafts of the
    // thread appear there even before any server copy exists.
    let hidden = crate::drafts::hidden_draft_keys(conn, account_id)?;
    if !hidden.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT m.id, m.message_id FROM messages m \
             WHERE m.account_id = ?1 AND (m.draft = 1 OR m.moved_to = 'DRAFT') \
               AND m.message_id IS NOT NULL",
        )?;
        let hidden_ids: std::collections::HashSet<String> = stmt
            .query_map(params![account_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<(String, String)>, rusqlite::Error>>()?
            .into_iter()
            .filter(|(_, rfc)| hidden.contains(&crate::drafts::normalize_rfc_id(rfc)))
            .map(|(id, _)| id)
            .collect();
        if !hidden_ids.is_empty() {
            for rows in out.values_mut() {
                rows.retain(|row| !(row.draft && hidden_ids.contains(&row.id)));
            }
        }
    }
    for chunk in thread_ids.chunks(400) {
        let placeholders = (2..=(chunk.len() + 1))
            .map(|i| format!("?{i}"))
            .collect::<Vec<String>>()
            .join(", ");
        let sql = format!(
            "SELECT id, thread_id FROM drafts WHERE account_id = ?1 AND thread_id IN ({placeholders})"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(account_id.to_string())];
        values.extend(
            chunk
                .iter()
                .map(|id| rusqlite::types::Value::Text(id.clone())),
        );
        let mut stmt = conn.prepare(&sql)?;
        let locals = stmt
            .query_map(params_from_iter(values.iter().cloned()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<(String, String)>, rusqlite::Error>>()?;
        for (draft_id, thread_id) in locals {
            let id = format!("local-draft:{draft_id}");
            let rows = out.entry(thread_id).or_default();
            // A local draft paired with a mirror row already counts via that row.
            rows.push(LightMessageRow {
                id,
                draft: true,
                unread: false,
                flagged: false,
                important: false,
                moved_to: None,
                tags_json: None,
            });
        }
    }
    Ok(out)
}

type ThreadLabelRows = HashMap<String, Vec<(String, Option<String>)>>;
type ThreadParts = (
    Vec<MessageRecord>,
    HashMap<String, MessageBlobRecord>,
    Vec<(String, Option<String>)>,
);

fn load_thread_label_rows(
    conn: &Connection,
    account_id: &str,
    thread_ids: &[String],
) -> StorageResult<ThreadLabelRows> {
    let mut out: ThreadLabelRows = HashMap::new();
    for chunk in thread_ids.chunks(400) {
        let placeholders = (2..=(chunk.len() + 1))
            .map(|i| format!("?{i}"))
            .collect::<Vec<String>>()
            .join(", ");
        let sql = format!(
            "SELECT tl.thread_id, tl.label_id, l.name FROM thread_labels tl \
             LEFT JOIN labels l ON l.id = tl.label_id \
             WHERE tl.account_id = ?1 AND tl.thread_id IN ({placeholders}) \
             ORDER BY tl.thread_id ASC, tl.label_id ASC"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(account_id.to_string())];
        values.extend(
            chunk
                .iter()
                .map(|id| rusqlite::types::Value::Text(id.clone())),
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter().cloned()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (thread_id, label_id, name) = row?;
            out.entry(thread_id).or_default().push((label_id, name));
        }
    }
    Ok(out)
}

fn load_message_record_for_account(
    conn: &Connection,
    account_id: &str,
    message_id: &str,
) -> StorageResult<Option<MessageRecord>> {
    let sql =
        format!("SELECT {MESSAGE_COLUMNS} FROM messages m WHERE m.id = ?1 AND m.account_id = ?2");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params![message_id, account_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(message_from_row(row)?)),
        None => Ok(None),
    }
}

fn refresh_thread_summary_conn(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
) -> StorageResult<()> {
    let thread_ids = vec![thread_id.to_string()];
    let mut light = load_light_messages_for_thread(conn, account_id, &thread_ids)?;
    let rows = light.remove(thread_id).unwrap_or_default();
    let memberships = load_thread_label_rows(conn, account_id, &thread_ids)?
        .remove(thread_id)
        .unwrap_or_default();
    let live = compute_live_info(&rows, &memberships);
    let computed_latest = match &live.latest_id {
        Some(id) => match load_message_record_for_account(conn, account_id, id)? {
            Some(record) => Some(record.to_parsed_message(None)?),
            None => None,
        },
        None => None,
    };
    if let Some(summary) = build_thread_summary(ParsedStoredSummary::Absent, &live, computed_latest)
    {
        let json = serde_json::to_string(&summary)?;
        conn.execute(
            "INSERT INTO threads(id, account_id, summary_json) VALUES (?1, ?2, ?3) \
             ON CONFLICT(account_id, id) DO UPDATE SET summary_json = excluded.summary_json",
            params![thread_id, account_id, json],
        )?;
    }
    Ok(())
}
impl Storage {
    /// List-only metadata. Never return HTML, raw MIME or attachment bytes to list queries.
    pub fn list_previews(&self, ids: &[String]) -> StorageResult<std::collections::HashMap<String, (String, bool)>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT m.id, substr(COALESCE(m.body_text,''),1,320), COALESCE(meta.has_attachment,0)
             FROM messages m LEFT JOIN message_meta meta ON meta.message_id=m.id
             WHERE m.id IN (SELECT value FROM json_each(?1))")?;
        let rows = stmt.query_map(params![serde_json::to_string(ids)?], |row| {
            let text: String = row.get(1)?;
            let snippet = text.split_whitespace().collect::<Vec<_>>().join(" ");
            Ok((row.get(0)?, (snippet.chars().take(160).collect(), row.get(2)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Inserts or updates one message. Both unique keys are resolved
    /// first, inside one transaction, because SQLite UPSERT handles only
    /// one conflict target and messages carry two:
    ///
    /// - (mailbox_id, uid) already present (same slot, possibly a new id
    ///   string after a UIDVALIDITY change): that row is updated in place.
    /// - id already present under a different mailbox/uid or account
    ///   (ids are "<uidvalidity>-<uid>", so they recur across mailboxes on
    ///   IMAP MOVE and across accounts): that row is moved to the new
    ///   location instead of failing with a raw UNIQUE constraint error.
    /// - Both keys claimed by two different rows: the id row wins (its
    ///   blob stays attached by id) and the slot row is dropped, since the
    ///   incoming record describes one message claiming both identities.
    ///
    /// In every update path the envelope columns are replaced but unread
    /// and flagged are preserved, because sync must never clobber local
    /// read/star state. body_text and parsed_json fall back to the stored
    /// values when the incoming record has None for them.
    pub fn upsert_message(&self, record: &MessageRecord) -> StorageResult<()> {
        require_nonempty("message.id", &record.id)?;
        require_nonempty("message.account_id", &record.account_id)?;
        require_nonempty("message.mailbox_id", &record.mailbox_id)?;
        require_nonempty("message.thread_id", &record.thread_id)?;
        require_nonempty("message.received_at", &record.received_at)?;
        let uid = i64::try_from(record.uid)
            .map_err(|_| StorageError::InvalidInput("message.uid exceeds i64 range".into()))?;
        let size = i64::try_from(record.size)
            .map_err(|_| StorageError::InvalidInput("message.size exceeds i64 range".into()))?;
        let index = MessageSearchIndex::from_parsed_json(record.parsed_json.as_deref());
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let by_id = message_rowid_by_id(&tx, &record.id)?;
        let by_slot = message_rowid_by_slot(&tx, &record.mailbox_id, uid)?;
        if let (Some(id_row), Some(slot_row)) = (by_id, by_slot) {
            if id_row != slot_row {
                tx.execute("DELETE FROM messages WHERE rowid = ?1", params![slot_row])?;
            }
        }
        let mailbox_sent =
            record.parsed_json.is_some() && mailbox_is_sent(&tx, &record.mailbox_id)?;
        match by_id.or(by_slot) {
            Some(rowid) => {
                tx.execute(
                    "UPDATE messages SET \
                         id = ?1, account_id = ?2, mailbox_id = ?3, uid = ?4, \
                         message_id = ?5, thread_id = ?6, subject = ?7, \
                         sender_name = ?8, sender_email = ?9, received_at = ?10, \
                         size = ?11, category = ?12, draft = ?13, \
                         body_text = COALESCE(?14, body_text), \
                         parsed_json = COALESCE(?15, parsed_json) \
                     WHERE rowid = ?16",
                    params![
                        record.id,
                        record.account_id,
                        record.mailbox_id,
                        uid,
                        record.message_id,
                        record.thread_id,
                        record.subject,
                        record.sender_name,
                        record.sender_email,
                        record.received_at,
                        size,
                        record.category,
                        i64::from(record.draft),
                        record.body_text,
                        record.parsed_json,
                        rowid,
                    ],
                )?;
            }
            None => {
                tx.execute(
                    "INSERT INTO messages(id, account_id, mailbox_id, uid, message_id, \
                         thread_id, subject, sender_name, sender_email, received_at, \
                         unread, flagged, size, category, draft, body_text, parsed_json, \
                         moved_to, important) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
                    params![
                        record.id,
                        record.account_id,
                        record.mailbox_id,
                        uid,
                        record.message_id,
                        record.thread_id,
                        record.subject,
                        record.sender_name,
                        record.sender_email,
                        record.received_at,
                        i64::from(record.unread),
                        i64::from(record.flagged),
                        size,
                        record.category,
                        i64::from(record.draft),
                        record.body_text,
                        record.parsed_json,
                        record.moved_to,
                        i64::from(record.important),
                    ],
                )?;
            }
        }
        if record.parsed_json.is_some() {
            write_message_search_index(
                &tx,
                &record.id,
                &record.account_id,
                &record.thread_id,
                &index,
                mailbox_sent,
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Convenience wrapper: builds a MessageRecord from a ParsedMessage and
    /// upserts it. Returns the message id.
    pub fn upsert_parsed_message(
        &self,
        account_id: &str,
        mailbox_id: &str,
        thread_id: &str,
        uid: u64,
        parsed: &ParsedMessage,
    ) -> StorageResult<String> {
        let record = MessageRecord::from_parsed(account_id, mailbox_id, thread_id, uid, parsed)?;
        let id = record.id.clone();
        self.upsert_message(&record)?;
        Ok(id)
    }

    /// Stores or replaces part of a message body. Provided parts overwrite;
    /// omitted parts keep their stored values. A provided body_text also
    /// updates messages.body_text, which re-syncs the FTS5 index through
    /// the update trigger. NotFound when the message does not exist.
    pub fn upsert_body(
        &self,
        message_id: &str,
        raw_mime: Option<&[u8]>,
        processed_html: Option<&str>,
        body_text: Option<&str>,
    ) -> StorageResult<()> {
        require_nonempty("message_id", message_id)?;
        if raw_mime.is_none() && processed_html.is_none() && body_text.is_none() {
            return Err(StorageError::InvalidInput(
                "upsert_body requires at least one body part".into(),
            ));
        }
        let mut conn = self.lock()?;
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE id = ?1",
            params![message_id],
            |row| row.get(0),
        )?;
        if exists == 0 {
            return Err(StorageError::NotFound(format!("message {message_id}")));
        }
        let encoded_raw = raw_mime.map(encode_blob);
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO message_blobs(message_id, raw_mime, processed_html, body_text) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(message_id) DO UPDATE SET \
                 raw_mime = COALESCE(excluded.raw_mime, message_blobs.raw_mime), \
                 processed_html = COALESCE(excluded.processed_html, message_blobs.processed_html), \
                 body_text = COALESCE(excluded.body_text, message_blobs.body_text)",
            params![
                message_id,
                encoded_raw.as_deref(),
                processed_html,
                body_text
            ],
        )?;
        if let Some(text) = body_text {
            tx.execute(
                "UPDATE messages SET body_text = ?2 WHERE id = ?1",
                params![message_id, text],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Transactional batch ingest for one sync chunk (E-06): validates and
    /// indexes every message before taking the connection lock, then
    /// upserts rows, bodies, search indexes, new-mail queue entries, and
    /// touched thread summaries in ONE transaction. Returns one created
    /// flag per input item.
    pub fn ingest_batch(
        &self,
        items: &[crate::records::IngestMessage],
    ) -> StorageResult<Vec<bool>> {
        struct Prepared<'a> {
            item: &'a crate::records::IngestMessage,
            uid: i64,
            size: i64,
            index: MessageSearchIndex,
            /// parsed_json with blob-duplicated bodies stripped (see
            /// strip_parsed_json_blob_dupes); falls back to the
            /// record's original payload when nothing was stripped.
            parsed_json: Option<String>,
            encoded_raw_mime: Option<Vec<u8>>,
        }
        let mut prepared = Vec::with_capacity(items.len());
        for item in items {
            let record = &item.record;
            require_nonempty("message.id", &record.id)?;
            require_nonempty("message.account_id", &record.account_id)?;
            require_nonempty("message.mailbox_id", &record.mailbox_id)?;
            require_nonempty("message.thread_id", &record.thread_id)?;
            require_nonempty("message.received_at", &record.received_at)?;
            let uid = i64::try_from(record.uid)
                .map_err(|_| StorageError::InvalidInput("message.uid exceeds i64 range".into()))?;
            let size = i64::try_from(record.size)
                .map_err(|_| StorageError::InvalidInput("message.size exceeds i64 range".into()))?;
            let parsed_json = record
                .parsed_json
                .as_deref()
                .and_then(|json| {
                    strip_parsed_json_blob_dupes(
                        json,
                        item.processed_html.as_deref(),
                        item.body_text.as_deref(),
                    )
                })
                .or_else(|| record.parsed_json.clone());
            prepared.push(Prepared {
                item,
                uid,
                size,
                index: MessageSearchIndex::from_parsed_json(record.parsed_json.as_deref()),
                parsed_json,
                encoded_raw_mime: item.raw_mime.as_deref().map(encode_blob),
            });
        }
        let mut created_flags = Vec::with_capacity(prepared.len());
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let mut mailbox_sent_cache: HashMap<String, bool> = HashMap::new();
        let mut touched: Vec<(String, String)> = Vec::new();
        let mut hidden_cache: HashMap<String, std::collections::HashSet<String>> = HashMap::new();
        for entry in &prepared {
            let item = entry.item;
            let record = &item.record;
            // A mirror copy of a draft we discarded: the sync that fetched it started
            // before the discard, so drop it instead of resurrecting the draft.
            if record.draft || record.moved_to.as_deref() == Some("DRAFT") {
                if let Some(rfc) = record.message_id.as_deref() {
                    if !hidden_cache.contains_key(&record.account_id) {
                        let keys = crate::drafts::hidden_draft_keys(&tx, &record.account_id)?;
                        hidden_cache.insert(record.account_id.clone(), keys);
                    }
                    let key = crate::drafts::normalize_rfc_id(rfc);
                    if hidden_cache
                        .get(&record.account_id)
                        .is_some_and(|keys| keys.contains(&key))
                    {
                        created_flags.push(false);
                        continue;
                    }
                }
            }
            let by_id = message_rowid_by_id(&tx, &record.id)?;
            let by_slot = message_rowid_by_slot(&tx, &record.mailbox_id, entry.uid)?;
            if let (Some(id_row), Some(slot_row)) = (by_id, by_slot) {
                if id_row != slot_row {
                    tx.execute("DELETE FROM messages WHERE rowid = ?1", params![slot_row])?;
                }
            }
            let created = by_slot.is_none()
                && match &record.message_id {
                    Some(mid) => !message_id_exists_in(&tx, &record.account_id, mid)?,
                    None => true,
                };
            let mailbox_sent = if record.parsed_json.is_some() {
                match mailbox_sent_cache.get(&record.mailbox_id) {
                    Some(value) => *value,
                    None => {
                        let value = mailbox_is_sent(&tx, &record.mailbox_id)?;
                        mailbox_sent_cache.insert(record.mailbox_id.clone(), value);
                        value
                    }
                }
            } else {
                false
            };
            match by_id.or(by_slot) {
                Some(rowid) => {
                    tx.execute(
                        "UPDATE messages SET \
                             id = ?1, account_id = ?2, mailbox_id = ?3, uid = ?4, \
                             message_id = ?5, thread_id = ?6, subject = ?7, \
                             sender_name = ?8, sender_email = ?9, received_at = ?10, \
                             size = ?11, category = ?12, draft = ?13, \
                             body_text = COALESCE(?14, body_text), \
                             parsed_json = COALESCE(?15, parsed_json) \
                         WHERE rowid = ?16",
                        params![
                            record.id,
                            record.account_id,
                            record.mailbox_id,
                            entry.uid,
                            record.message_id,
                            record.thread_id,
                            record.subject,
                            record.sender_name,
                            record.sender_email,
                            record.received_at,
                            entry.size,
                            record.category,
                            i64::from(record.draft),
                            record.body_text,
                            entry.parsed_json.as_deref(),
                            rowid,
                        ],
                    )?;
                }
                None => {
                    tx.execute(
                        "INSERT INTO messages(id, account_id, mailbox_id, uid, message_id, \
                             thread_id, subject, sender_name, sender_email, received_at, \
                             unread, flagged, size, category, draft, body_text, parsed_json, \
                             moved_to, important) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
                        params![
                            record.id,
                            record.account_id,
                            record.mailbox_id,
                            entry.uid,
                            record.message_id,
                            record.thread_id,
                            record.subject,
                            record.sender_name,
                            record.sender_email,
                            record.received_at,
                            i64::from(record.unread),
                            i64::from(record.flagged),
                            entry.size,
                            record.category,
                            i64::from(record.draft),
                            record.body_text,
                            entry.parsed_json.as_deref(),
                            record.moved_to,
                            i64::from(record.important),
                        ],
                    )?;
                }
            }
            if record.parsed_json.is_some() {
                write_message_search_index(
                    &tx,
                    &record.id,
                    &record.account_id,
                    &record.thread_id,
                    &entry.index,
                    mailbox_sent,
                )?;
            }
            if item.raw_mime.is_some() || item.processed_html.is_some() || item.body_text.is_some()
            {
                tx.execute(
                    "INSERT INTO message_blobs(message_id, raw_mime, processed_html, body_text) \
                     VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT(message_id) DO UPDATE SET \
                         raw_mime = COALESCE(excluded.raw_mime, message_blobs.raw_mime), \
                         processed_html = COALESCE(excluded.processed_html, message_blobs.processed_html), \
                         body_text = COALESCE(excluded.body_text, message_blobs.body_text)",
                    params![
                        record.id,
                        entry.encoded_raw_mime.as_deref(),
                        item.processed_html.as_deref(),
                        item.body_text.as_deref(),
                    ],
                )?;
                if let Some(text) = item.body_text.as_deref() {
                    tx.execute(
                        "UPDATE messages SET body_text = ?2 WHERE id = ?1 AND body_text IS NOT ?2",
                        params![record.id, text],
                    )?;
                }
            }
            if created && item.queue_new_mail {
                tx.execute(
                    "INSERT OR IGNORE INTO new_mail_queue(account_id, thread_id, created_at) \
                     VALUES (?1, ?2, ?3)",
                    params![record.account_id, record.thread_id, crate::now_iso8601()],
                )?;
            }
            let key = (record.account_id.clone(), record.thread_id.clone());
            if !touched.contains(&key) {
                touched.push(key);
            }
            created_flags.push(created);
        }
        for (account_id, thread_id) in &touched {
            refresh_thread_summary_conn(&tx, account_id, thread_id)?;
        }
        tx.commit()?;
        Ok(created_flags)
    }

    /// One chunk of the lazy blob-storage migration: compresses legacy
    /// plain raw_mime payloads and strips blob-duplicated
    /// bodies from legacy `parsed_json` rows (see `encode_blob` and
    /// `strip_parsed_json_blob_dupes`). Progress is a settings-persisted
    /// id cursor, so the migration survives restarts and never touches
    /// startup: callers run it in bounded chunks from a background
    /// task. Returns `true` when no legacy rows remain. Rows written by
    /// current ingest/upsert paths are already in the new format and
    /// pass through unchanged (re-encoding is skipped by magic prefix).
    pub fn migrate_blob_storage_chunk(&self, limit: usize) -> StorageResult<bool> {
        const CURSOR_KEY: &str = "blob_storage_migration_v1_cursor";
        const DONE_KEY: &str = "blob_storage_migration_v1_done";
        let mut conn = self.lock()?;
        let done: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key = ?1 AND value_json = '1')",
            params![DONE_KEY],
            |row| row.get(0),
        )?;
        if done {
            return Ok(true);
        }
        let cursor: String = conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![CURSOR_KEY],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .and_then(|json| serde_json::from_str::<String>(&json).ok().or(Some(json)))
            .unwrap_or_default();
        let tx = conn.transaction()?;
        let mut stmt = tx.prepare(
            "SELECT m.id, m.parsed_json, b.raw_mime, b.body_text, b.processed_html \
             FROM messages m JOIN message_blobs b ON b.message_id = m.id \
             WHERE m.id > ?1 ORDER BY m.id LIMIT ?2",
        )?;
        type MigrationRow = (
            String,
            Option<String>,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            Option<String>,
        );
        let rows: Vec<MigrationRow> = stmt
            .query_map(
                params![cursor, i64::try_from(limit).unwrap_or(i64::MAX)],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get::<_, Option<Vec<u8>>>(2)?,
                        bytes_from_value(row.get::<_, rusqlite::types::Value>(3)?),
                        row.get(4)?,
                    ))
                },
            )?
            .collect::<Result<Vec<_>, rusqlite::Error>>()?;
        drop(stmt);
        let exhausted = rows.len() < limit;
        let mut last_id: Option<String> = None;
        for (id, parsed_json, raw_mime, body_text, processed_html) in &rows {
            let new_raw = raw_mime.as_deref().map(|bytes| {
                if bytes.starts_with(BLOB_MAGIC) {
                    bytes.to_vec()
                } else {
                    encode_blob(bytes)
                }
            });
            // body_text stays plain: it is decompressed on every
            // thread open, and measured warm reads were slower with
            // compression than the page-cache savings it bought.
            // (decode_text still tolerates compressed values.)
            let decoded_text = body_text.as_ref().map(|bytes| decode_text(bytes.clone()));
            let new_parsed = parsed_json.as_deref().and_then(|json| {
                strip_parsed_json_blob_dupes(
                    json,
                    processed_html.as_deref(),
                    decoded_text.as_deref(),
                )
            });
            if new_raw != *raw_mime {
                tx.execute(
                    "UPDATE message_blobs SET raw_mime = ?2 WHERE message_id = ?1",
                    params![id, new_raw.as_deref()],
                )?;
            }
            if let Some(stripped) = new_parsed {
                tx.execute(
                    "UPDATE messages SET parsed_json = ?2 WHERE id = ?1",
                    params![id, stripped],
                )?;
            }
            last_id = Some(id.clone());
        }
        if let Some(last) = &last_id {
            tx.execute(
                "INSERT INTO settings(key, value_json) VALUES (?1, ?2) \
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
                params![CURSOR_KEY, serde_json::to_string(last)?],
            )?;
        }
        if exhausted {
            tx.execute(
                "INSERT INTO settings(key, value_json) VALUES (?1, '1') \
                 ON CONFLICT(key) DO UPDATE SET value_json = '1'",
                params![DONE_KEY],
            )?;
        }
        tx.commit()?;
        Ok(exhausted)
    }

    /// Fetches the stored body parts for a message, or None when no blob
    /// row exists yet.
    pub fn get_blob(&self, message_id: &str) -> StorageResult<Option<MessageBlobRecord>> {
        let conn = self.lock()?;
        blob_for(&conn, message_id)
    }

    /// Fetches one message row by id, or None when it does not exist.
    pub fn get_message(&self, message_id: &str) -> StorageResult<Option<MessageRecord>> {
        let conn = self.lock()?;
        let sql = format!("SELECT {MESSAGE_COLUMNS} FROM messages m WHERE m.id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(params![message_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(message_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Counts messages belonging to an account.
    pub fn mailbox_volume(&self, account_id: &str) -> StorageResult<(i64,i64)> {
        Ok(self.lock()?.query_row(
            "SELECT COUNT(*), COALESCE(SUM(MAX(0, COALESCE(size, 0))), 0) FROM messages WHERE account_id=?1",
            params![account_id], |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub fn count_messages(&self, account_id: &str) -> StorageResult<u64> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    fn set_unread(
        &self,
        account_id: Option<&str>,
        thread_ids: &[String],
        unread: bool,
    ) -> StorageResult<u64> {
        if thread_ids.is_empty() {
            return Ok(0);
        }
        let conn = self.lock()?;
        let scope = if account_id.is_some() {
            " AND account_id = ?"
        } else {
            ""
        };
        let sql = format!(
            "UPDATE messages SET unread = ?1 WHERE thread_id IN ({}){scope}",
            (2..=(thread_ids.len() + 1))
                .map(|i| format!("?{i}"))
                .collect::<Vec<String>>()
                .join(", ")
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(i64::from(unread))];
        values.extend(
            thread_ids
                .iter()
                .map(|id| rusqlite::types::Value::Text(id.clone())),
        );
        if let Some(account) = account_id {
            values.push(rusqlite::types::Value::Text(account.to_string()));
        }
        let updated = conn.execute(&sql, params_from_iter(values))?;
        Ok(u64::try_from(updated).unwrap_or(0))
    }

    /// Marks every message in the given threads as read. Returns the number
    /// of message rows updated.
    pub fn mark_read(&self, thread_ids: &[String]) -> StorageResult<u64> {
        self.set_unread(None, thread_ids, false)
    }

    /// Marks every message in the given threads as unread. Returns the
    /// number of message rows updated.
    pub fn mark_unread(&self, thread_ids: &[String]) -> StorageResult<u64> {
        self.set_unread(None, thread_ids, true)
    }

    /// Account-scoped mark-read (thread keys are Message-ID-derived and can
    /// collide across accounts; unscoped updates would hit the other copy).
    pub fn mark_read_for_account(
        &self,
        account_id: &str,
        thread_ids: &[String],
    ) -> StorageResult<u64> {
        require_nonempty("account_id", account_id)?;
        self.set_unread(Some(account_id), thread_ids, false)
    }

    /// Account-scoped mark-unread; see mark_read_for_account.
    pub fn mark_unread_for_account(
        &self,
        account_id: &str,
        thread_ids: &[String],
    ) -> StorageResult<u64> {
        require_nonempty("account_id", account_id)?;
        self.set_unread(Some(account_id), thread_ids, true)
    }

    /// Server locations of a thread's messages: (mailbox path, UID) per
    /// message row, for IMAP STORE push operations. Rows with a local
    /// moved_to overlay still report their ORIGIN mailbox + UID (where the
    /// server copy actually lives).
    /// Each tuple contains mailbox name, UIDVALIDITY and UID.
    pub fn thread_locations(
        &self,
        account_id: &str,
        thread_ids: &[String],
    ) -> StorageResult<Vec<(String, u64, u32)>> {
        if thread_ids.is_empty() {
            return Ok(Vec::new());
        }
        require_nonempty("account_id", account_id)?;
        // Account binds as ?1; thread ids start at ?2.
        let placeholders = (2..=(thread_ids.len() + 1))
            .map(|i| format!("?{i}"))
            .collect::<Vec<String>>()
            .join(", ");
        let sql = format!(
            "SELECT mb.name, mb.uidvalidity, m.uid FROM messages m JOIN mailboxes mb ON mb.id = m.mailbox_id WHERE m.account_id = ?1 AND m.thread_id IN ({placeholders}) ORDER BY mb.name, m.uid"
        );
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&sql)?;
        let mut params: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(account_id.to_string())];
        params.extend(
            thread_ids
                .iter()
                .map(|id| rusqlite::types::Value::Text(id.clone())),
        );
        let rows = stmt.query_map(params_from_iter(params.iter().cloned()), |row| {
            let uidvalidity: i64 = row.get(1)?;
            let uidvalidity = u64::try_from(uidvalidity)
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, uidvalidity))?;
            Ok((row.get::<_, String>(0)?, uidvalidity, row.get::<_, u32>(2)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Reconciles stored envelope K_ keyword tags for one message with
    /// the server's current keyword set (flag-pull path, audit R3 P1-7):
    /// K_ tags whose keyword vanished are removed, missing ones added.
    /// Non-K_ tags are untouched. `tags` carries (label_id, keyword).
    pub fn sync_keyword_tags_at(
        &self,
        mailbox_id: &str,
        uid: u64,
        tags: &[(String, String)],
    ) -> StorageResult<()> {
        require_nonempty("mailbox_id", mailbox_id)?;
        let uid_i64 = i64::try_from(uid)
            .map_err(|_| StorageError::InvalidInput("uid out of range".to_string()))?;
        let conn = self.lock()?;
        let parsed_json: Option<String> = conn.query_row(
            "SELECT parsed_json FROM messages WHERE mailbox_id = ?1 AND uid = ?2",
            params![mailbox_id, uid_i64],
            |row| row.get(0),
        )?;
        let Some(json) = parsed_json else {
            return Ok(());
        };
        let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&json) else {
            return Ok(());
        };
        let keep: Vec<&str> = tags.iter().map(|(id, _)| id.as_str()).collect();
        let changed = {
            let Some(tag_arr) = value.get_mut("tags").and_then(|t| t.as_array_mut()) else {
                return Ok(());
            };
            let before = tag_arr.len();
            tag_arr.retain(|tag| {
                let id = tag.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                !id.starts_with("K_") || keep.contains(&id)
            });
            let mut changed = tag_arr.len() != before;
            for (label_id, keyword) in tags {
                let present = tag_arr
                    .iter()
                    .any(|t| t.get("id").and_then(|v| v.as_str()) == Some(label_id.as_str()));
                if !present {
                    tag_arr.push(serde_json::json!({
                        "id": label_id,
                        "name": keyword,
                        "type": "user",
                    }));
                    changed = true;
                }
            }
            changed
        };
        if changed {
            let tags_json = value.get("tags").map(serde_json::to_string).transpose()?;
            conn.execute(
                "UPDATE messages SET parsed_json = ?3 WHERE mailbox_id = ?1 AND uid = ?2",
                params![mailbox_id, uid_i64, serde_json::to_string(&value)?],
            )?;
            if let Some(tags_json) = tags_json {
                conn.execute(
                    "UPDATE message_meta SET tags_json = ?1 WHERE message_id = \
                     (SELECT id FROM messages WHERE mailbox_id = ?2 AND uid = ?3)",
                    params![tags_json, mailbox_id, uid_i64],
                )?;
            }
        }
        Ok(())
    }

    /// Sets or clears the flagged (starred) state on individual messages.
    /// Returns the number of message rows updated.
    pub fn set_flagged(&self, message_ids: &[String], flagged: bool) -> StorageResult<u64> {
        if message_ids.is_empty() {
            return Ok(0);
        }
        let conn = self.lock()?;
        let sql = format!(
            "UPDATE messages SET flagged = ?1 WHERE id IN ({})",
            (2..=(message_ids.len() + 1))
                .map(|i| format!("?{i}"))
                .collect::<Vec<String>>()
                .join(", ")
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(i64::from(flagged))];
        values.extend(
            message_ids
                .iter()
                .map(|id| rusqlite::types::Value::Text(id.clone())),
        );
        let updated = conn.execute(&sql, params_from_iter(values))?;
        Ok(u64::try_from(updated).unwrap_or(0))
    }

    /// Sets or clears the flagged (starred) state on every message in a
    /// thread. Returns the number of message rows updated.
    pub fn set_thread_flagged(
        &self,
        account_id: &str,
        thread_id: &str,
        flagged: bool,
    ) -> StorageResult<u64> {
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE messages SET flagged = ?3 WHERE account_id = ?1 AND thread_id = ?2",
            params![account_id, thread_id, i64::from(flagged)],
        )?;
        Ok(u64::try_from(updated).unwrap_or(0))
    }

    /// Canonical system label for a folder label spelling, or None
    /// when the label is not a system folder (BIN is the TRASH alias).
    fn canonical_folder_label(label: &str) -> Option<&'static str> {
        match label.trim().to_ascii_uppercase().as_str() {
            "INBOX" => Some("INBOX"),
            "SENT" => Some("SENT"),
            "DRAFT" | "DRAFTS" => Some("DRAFT"),
            "TRASH" | "BIN" => Some("TRASH"),
            "ARCHIVE" => Some("ARCHIVE"),
            "SPAM" | "JUNK" => Some("SPAM"),
            _ => None,
        }
    }

    /// Display name for a canonical folder label on the wire.
    fn folder_tag_display(canonical: &str) -> &'static str {
        match canonical {
            "INBOX" => "Inbox",
            "SENT" => "Sent",
            "DRAFT" => "Draft",
            "SPAM" => "Spam",
            "TRASH" => "Trash",
            "ARCHIVE" => "Archive",
            _ => "Folder",
        }
    }

    /// Rewrites tags inside stored parsed_json envelopes for one thread:
    /// removes every tag whose id (uppercased) is in remove_upper, then
    /// appends add when its id is not already present. Rows without a
    /// parseable envelope are left untouched (column overlays in
    /// to_parsed_message cover them on read). Runs on the caller's
    /// connection so it can join an existing transaction.
    fn apply_tag_rewrite(
        conn: &Connection,
        account_id: &str,
        thread_id: &str,
        remove_upper: &[String],
        add: Option<&mail_core::Tag>,
    ) -> StorageResult<u64> {
        let rows: Vec<(String, String)> = {
            let mut stmt = conn.prepare(
                "SELECT id, parsed_json FROM messages \
                 WHERE account_id = ?1 AND thread_id = ?2 AND parsed_json IS NOT NULL",
            )?;
            let collected = stmt
                .query_map(params![account_id, thread_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<(String, String)>, rusqlite::Error>>()?;
            collected
        };
        let mut rewritten: u64 = 0;
        for (message_id, json) in rows {
            let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&json) else {
                continue;
            };
            let Some(tags) = value.get_mut("tags").and_then(|t| t.as_array_mut()) else {
                continue;
            };
            tags.retain(|tag| {
                let id = tag.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                !remove_upper.contains(&id.to_ascii_uppercase())
            });
            if let Some(tag) = add {
                let present = tags.iter().any(|existing| {
                    existing
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(|id| id.eq_ignore_ascii_case(&tag.id))
                        .unwrap_or(false)
                });
                if !present {
                    if let Ok(encoded) = serde_json::to_value(tag) {
                        tags.push(encoded);
                    }
                }
            }
            let Ok(encoded) = serde_json::to_string(&value) else {
                continue;
            };
            let tags_json = value.get("tags").map(serde_json::to_string).transpose()?;
            conn.execute(
                "UPDATE messages SET parsed_json = ?2 WHERE id = ?1",
                params![message_id, encoded],
            )?;
            if let Some(tags_json) = tags_json {
                conn.execute(
                    "UPDATE message_meta SET tags_json = ?1 WHERE message_id = ?2",
                    params![tags_json, message_id],
                )?;
            }
            rewritten += 1;
        }
        Ok(rewritten)
    }

    /// Effective folder of a thread: the moved_to marker when present,
    /// otherwise the mailbox mapping of its newest message. Returns the
    /// canonical system label, or None for custom/unknown folders.
    fn effective_folder_label(
        &self,
        account_id: &str,
        thread_id: &str,
    ) -> StorageResult<Option<String>> {
        let conn = self.lock()?;
        let row = conn.query_row(
            "SELECT m.moved_to, mb.special_use, mb.name FROM messages m \
             JOIN mailboxes mb ON mb.id = m.mailbox_id \
             WHERE m.account_id = ?1 AND m.thread_id = ?2 \
             ORDER BY m.received_at DESC, m.uid DESC LIMIT 1",
            params![account_id, thread_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        );
        let (moved_to, special_use, name) = match row {
            Ok(row) => row,
            Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if let Some(moved) = moved_to {
            if !moved.trim().is_empty() {
                return Ok(Self::canonical_folder_label(&moved).map(|c| c.to_string()));
            }
        }
        if name.eq_ignore_ascii_case("bin") {
            return Ok(Some("TRASH".to_string()));
        }
        let haystack = format!("{} {}", special_use.unwrap_or_default(), name).to_ascii_lowercase();
        for (needle, canonical) in [
            ("archive", "ARCHIVE"),
            ("trash", "TRASH"),
            ("spam", "SPAM"),
            ("junk", "SPAM"),
            ("sent", "SENT"),
            ("draft", "DRAFT"),
            ("inbox", "INBOX"),
        ] {
            if haystack.contains(needle) {
                return Ok(Some(canonical.to_string()));
            }
        }
        Ok(None)
    }

    /// Locally moves a thread to a system folder.
    ///
    /// Design (v1, honest local semantics): the origin mailbox_id/uid
    /// pair is never rewritten because IMAP UIDs are only meaningful
    /// per source mailbox and a later sync must reconcile against that
    /// origin. Instead every message row of the thread records the
    /// target in moved_to (migration 0004), folder filters treat
    /// moved_to as authoritative, and stored envelopes have their
    /// folder tags rewritten to the target so wire labels/search agree.
    /// Moving back is the same call with the origin label, which the
    /// UI reaches by adding INBOX / removing SPAM|TRASH. No server
    /// MOVE is issued here; mail-sync reconciliation is out of scope.
    /// Returns the number of message rows updated.
    pub fn move_thread(
        &self,
        account_id: &str,
        thread_id: &str,
        target_system_label: &str,
    ) -> StorageResult<u64> {
        require_nonempty("account_id", account_id)?;
        require_nonempty("thread_id", thread_id)?;
        let target = Self::canonical_folder_label(target_system_label).ok_or_else(|| {
            StorageError::InvalidInput(format!(
                "unsupported target system label {target_system_label:?}                  (expected INBOX, SENT, DRAFT, TRASH/BIN, ARCHIVE, or SPAM)"
            ))
        })?;
        // Server-move push (audit R2 P1-5): capture origin locations and
        // the destination mailbox path BEFORE the local move. The local
        // overlay and the durable outbox move rows commit in ONE
        // transaction: a crash or enqueue failure can no longer leave
        // the overlay authoritative locally while the server move is
        // silently lost. When the destination cannot be resolved yet,
        // the op still lands with an empty toMailbox plus the target
        // label; the worker resolves the path at execution time and
        // fails visibly (retryable) if it still cannot.
        let origin_locations = self.thread_locations(account_id, &[thread_id.to_string()])?;
        let dest_path = self.system_mailbox_path(account_id, target);
        let mut by_mailbox: std::collections::HashMap<(String, u64), Vec<u32>> =
            std::collections::HashMap::new();
        for (mailbox, validity, uid) in &origin_locations {
            if dest_path.as_deref() != Some(mailbox.as_str()) {
                by_mailbox
                    .entry((mailbox.clone(), *validity))
                    .or_default()
                    .push(*uid);
            }
        }
        let updated = {
            let mut conn = self.lock()?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let updated = tx.execute(
                "UPDATE messages SET moved_to = ?3 WHERE account_id = ?1 AND thread_id = ?2",
                params![account_id, thread_id, target],
            )?;
            let folder_tags: Vec<String> = [
                "INBOX", "SENT", "DRAFT", "DRAFTS", "SPAM", "TRASH", "BIN", "ARCHIVE",
            ]
            .iter()
            .map(|tag| tag.to_string())
            .collect();
            let add = mail_core::Tag::system(target, Self::folder_tag_display(target));
            Self::apply_tag_rewrite(&tx, account_id, thread_id, &folder_tags, Some(&add))?;
            Self::delete_summary_on(&tx, account_id, thread_id)?;
            for ((mailbox, validity), uids) in &by_mailbox {
                let payload = serde_json::json!({
                    "kind": "move",
                    "accountId": account_id,
                    "mailbox": mailbox,
                    "uidValidity": validity,
                    "uids": uids,
                    "toMailbox": dest_path.clone().unwrap_or_default(),
                    "target": target,
                });
                tx.execute(
                    "INSERT INTO outbox(payload_json, state, account_id, kind, \
                        attempts, next_attempt_at, created_at) \
                     VALUES (?1, 'queued', ?2, 'move', 0, NULL, ?3)",
                    params![payload.to_string(), account_id, crate::now_iso8601()],
                )?;
            }
            tx.commit()?;
            updated
        };
        Ok(u64::try_from(updated).unwrap_or(0))
    }

    /// Deletes everything in the bin, whether or not newer mail of the same
    /// conversation is elsewhere. Returns how many conversations it touched.
    pub fn empty_trash(&self, account_id: &str) -> StorageResult<usize> {
        require_nonempty("account_id", account_id)?;
        let in_trash = folder_fragment("trash", &mut String::new);
        let thread_ids: Vec<String> = {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&format!(
                "SELECT DISTINCT m.thread_id FROM messages m \
                 JOIN mailboxes mb ON mb.id = m.mailbox_id \
                 WHERE m.account_id = ?1 AND {in_trash}"
            ))?;
            let rows = stmt.query_map(params![account_id], |row| row.get(0))?;
            rows.collect::<Result<_, rusqlite::Error>>()?
        };
        for thread_id in &thread_ids {
            self.expunge_thread(account_id, thread_id)?;
        }
        Ok(thread_ids.len())
    }

    /// Deletes a thread's messages that are in the bin, and queues an IMAP
    /// expunge for the server copies. Its messages in other folders stay,
    /// and a thread with nothing in the bin is refused:
    /// ordinary delete still moves to the bin. A pending move into the
    /// bin for these UIDs is dropped so it cannot land a copy in Trash
    /// after the expunge. The queued payload keeps the RFC Message-IDs
    /// so the worker can also remove a copy that an earlier move already
    /// placed in Trash under a new UID.
    pub fn expunge_thread(&self, account_id: &str, thread_id: &str) -> StorageResult<u64> {
        require_nonempty("account_id", account_id)?;
        require_nonempty("thread_id", thread_id)?;
        let trash_path = self
            .system_mailbox_path(account_id, "TRASH")
            .unwrap_or_default();
        let mut groups: std::collections::BTreeMap<(String, u64), Vec<u32>> =
            std::collections::BTreeMap::new();
        let in_trash = folder_fragment("trash", &mut String::new);
        let mut row_ids: Vec<String> = Vec::new();
        let mut message_ids: Vec<String> = Vec::new();

        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        {
            let mut stmt = tx.prepare(&format!(
                "SELECT m.id, coalesce(m.message_id, ''), mb.name, mb.uidvalidity, m.uid \
                 FROM messages m JOIN mailboxes mb ON mb.id = m.mailbox_id \
                 WHERE m.account_id = ?1 AND m.thread_id = ?2 AND {in_trash} \
                 ORDER BY mb.name, m.uid"
            ))?;
            let mut rows = stmt.query(params![account_id, thread_id])?;
            while let Some(row) = rows.next()? {
                row_ids.push(row.get(0)?);
                let message_id: String = row.get(1)?;
                if !message_id.is_empty() {
                    message_ids.push(message_id);
                }
                let validity: i64 = row.get(3)?;
                let validity = u64::try_from(validity)
                    .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(3, validity))?;
                groups
                    .entry((row.get(2)?, validity))
                    .or_default()
                    .push(row.get(4)?);
            }
        }
        if row_ids.is_empty() {
            return Err(StorageError::InvalidInput(
                "Only mail already in the bin can be deleted forever.".into(),
            ));
        }
        let pending: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, payload_json FROM outbox \
                 WHERE account_id = ?1 AND kind = 'move' AND state IN ('queued', 'failed')",
            )?;
            let collected = stmt
                .query_map(params![account_id], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<(i64, String)>, rusqlite::Error>>()?;
            collected
        };
        for (id, payload) in pending {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&payload) else {
                continue;
            };
            // UIDs repeat across folders, so the folder has to match too.
            let overlaps = value["uids"].as_array().is_some_and(|uids| {
                uids.iter().filter_map(|uid| uid.as_u64()).any(|uid| {
                    groups.iter().any(|((mailbox, _), mine)| {
                        value["mailbox"].as_str() == Some(mailbox.as_str())
                            && mine.iter().any(|m| u64::from(*m) == uid)
                    })
                })
            });
            if overlaps {
                tx.execute(
                    "DELETE FROM outbox WHERE id = ?1 AND state IN ('queued', 'failed')",
                    params![id],
                )?;
            }
        }
        let now = crate::now_iso8601();
        for ((mailbox, validity), uids) in &groups {
            let payload = serde_json::json!({
                "kind": "expunge",
                "accountId": account_id,
                "mailbox": mailbox,
                "uidValidity": validity,
                "uids": uids,
                "messageIds": message_ids,
                "trashMailbox": trash_path,
            });
            tx.execute(
                "INSERT INTO outbox(payload_json, state, account_id, kind, \
                    attempts, next_attempt_at, created_at) \
                 VALUES (?1, 'queued', ?2, 'expunge', 0, NULL, ?3)",
                params![payload.to_string(), account_id, now],
            )?;
        }
        for id in &row_ids {
            tx.execute("DELETE FROM messages WHERE id = ?1", params![id])?;
        }
        Self::delete_summary_on(&tx, account_id, thread_id)?;
        tx.execute(
            "DELETE FROM threads WHERE account_id = ?1 AND id = ?2 \
             AND NOT EXISTS (SELECT 1 FROM messages \
                 WHERE account_id = threads.account_id AND thread_id = threads.id)",
            params![account_id, thread_id],
        )?;
        tx.commit()?;
        Ok(row_ids.len() as u64)
    }

    /// Resolves the IMAP path of a system mailbox for a canonical
    /// system label (INBOX/SENT/DRAFT/TRASH/ARCHIVE/SPAM), when one
    /// exists locally. Used by the outbox worker to finish move ops
    /// whose destination was not resolvable at enqueue time.
    pub fn system_mailbox_for_label(
        &self,
        account_id: &str,
        target_system_label: &str,
    ) -> Option<String> {
        let target = Self::canonical_folder_label(target_system_label)?;
        self.system_mailbox_path(account_id, target)
    }

    /// Resolves the IMAP path of a system mailbox (special-use or
    /// conventional name) for server-move destinations.
    fn system_mailbox_path(&self, account_id: &str, target: &str) -> Option<String> {
        let conn = self.lock().ok()?;
        let mut stmt = conn
            .prepare(
                "SELECT name FROM mailboxes WHERE account_id = ?1 \
                 AND (upper(special_use) = ?5 OR lower(coalesce(special_use, '')) LIKE ?2 \
                      OR lower(name) = ?3 OR lower(name) = ?4) \
                 ORDER BY CASE WHEN upper(special_use) = ?5 THEN 0 \
                               WHEN lower(special_use) LIKE ?2 THEN 1 ELSE 2 END, name LIMIT 1",
            )
            .ok()?;
        let (token, n1, n2) = match target {
            "INBOX" => ("%inbox%", "inbox", "inbox"),
            "SENT" => ("%sent%", "sent", "sent mail"),
            "DRAFT" => ("%draft%", "drafts", "draft"),
            "TRASH" => ("%trash%", "trash", "bin"),
            "ARCHIVE" => ("%archive%", "archive", "archive"),
            "SPAM" => ("%junk%", "spam", "junk"),
            _ => return None,
        };
        stmt.query_row(params![account_id, token, n1, n2, target], |row| {
            row.get::<_, String>(0)
        })
        .ok()
    }

    /// Sets or clears IMPORTANT on every message of a thread: the
    /// important column, the reserved IMPORTANT thread_label, and the
    /// stored envelope tags all move together so folder filters,
    /// labelIds filters, search, and thread wire labels agree.
    /// Returns the number of message rows updated.
    pub fn set_thread_important(
        &self,
        account_id: &str,
        thread_id: &str,
        important: bool,
    ) -> StorageResult<u64> {
        require_nonempty("account_id", account_id)?;
        require_nonempty("thread_id", thread_id)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let updated = tx.execute(
            "UPDATE messages SET important = ?3 WHERE account_id = ?1 AND thread_id = ?2",
            params![account_id, thread_id, i64::from(important)],
        )?;
        if important {
            tx.execute(
                "INSERT OR IGNORE INTO thread_labels(account_id, thread_id, label_id) VALUES (?1, ?2, 'IMPORTANT')",
                params![account_id, thread_id],
            )?;
        } else {
            tx.execute(
                "DELETE FROM thread_labels WHERE account_id = ?1 AND thread_id = ?2 AND label_id = 'IMPORTANT'",
                params![account_id, thread_id],
            )?;
        }
        let (remove, add_tag) = if important {
            (
                Vec::new(),
                Some(mail_core::Tag::system("IMPORTANT", "IMPORTANT")),
            )
        } else {
            (vec!["IMPORTANT".to_string()], None)
        };
        Self::apply_tag_rewrite(&tx, account_id, thread_id, &remove, add_tag.as_ref())?;
        Self::delete_summary_on(&tx, account_id, thread_id)?;
        tx.commit()?;
        Ok(u64::try_from(updated).unwrap_or(0))
    }

    /// Applies upstream modifyLabels semantics for whole threads:
    ///
    /// - Folder labels (INBOX/SENT/DRAFT/TRASH/BIN/ARCHIVE/SPAM/JUNK)
    ///   move the thread: an added folder label wins; with only
    ///   removals, threads currently in a removed folder move to INBOX
    ///   when SPAM/TRASH was removed and to ARCHIVE otherwise (archive
    ///   is "leaves INBOX", mirroring imap.ts modifyLabels).
    /// - IMPORTANT/STARRED are flags (column + envelope tag +
    ///   thread_label), UNREAD is the unread column, SNOOZED adds and
    ///   removes the SNOOZED thread_label (and clears any wake row on
    ///   removal; timed snoozes go through snooze_threads).
    /// - Every other label (persistent user labels, MUTE, category
    ///   ids, ...) toggles plain thread_labels membership.
    ///
    /// When the same label appears in both lists the add wins.
    pub fn modify_thread_labels(
        &self,
        account_id: &str,
        thread_ids: &[String],
        add_labels: &[String],
        remove_labels: &[String],
    ) -> StorageResult<()> {
        require_nonempty("account_id", account_id)?;
        if thread_ids.is_empty() {
            return Ok(());
        }
        let upper = |labels: &[String]| -> Vec<String> {
            labels
                .iter()
                .filter(|label| !label.trim().is_empty())
                .map(|label| label.trim().to_ascii_uppercase())
                .collect()
        };
        let add_upper = upper(add_labels);
        let remove_upper = upper(remove_labels);

        // Folder moves first; flags/membership below are folder-neutral.
        let add_folder = add_upper
            .iter()
            .find_map(|label| Self::canonical_folder_label(label));
        if let Some(target) = add_folder {
            for thread_id in thread_ids {
                self.move_thread(account_id, thread_id, target)?;
            }
        } else {
            let remove_folders: Vec<&'static str> = remove_upper
                .iter()
                .filter_map(|label| Self::canonical_folder_label(label))
                .collect();
            if !remove_folders.is_empty() {
                let target =
                    if remove_folders.contains(&"SPAM") || remove_folders.contains(&"TRASH") {
                        "INBOX"
                    } else {
                        "ARCHIVE"
                    };
                for thread_id in thread_ids {
                    if let Some(current) = self.effective_folder_label(account_id, thread_id)? {
                        if remove_folders.contains(&current.as_str()) {
                            self.move_thread(account_id, thread_id, target)?;
                        }
                    }
                }
            }
        }

        if add_upper.iter().any(|l| l == "IMPORTANT") {
            for thread_id in thread_ids {
                self.set_thread_important(account_id, thread_id, true)?;
            }
        } else if remove_upper.iter().any(|l| l == "IMPORTANT") {
            for thread_id in thread_ids {
                self.set_thread_important(account_id, thread_id, false)?;
            }
        }

        if add_upper.iter().any(|l| l == "STARRED") {
            for thread_id in thread_ids {
                self.set_thread_flagged(account_id, thread_id, true)?;
                self.set_thread_label(account_id, thread_id, "STARRED", true)?;
                let conn = self.lock()?;
                let tag = mail_core::Tag::system("STARRED", "STARRED");
                Self::apply_tag_rewrite(&conn, account_id, thread_id, &[], Some(&tag))?;
            }
        } else if remove_upper.iter().any(|l| l == "STARRED") {
            for thread_id in thread_ids {
                self.set_thread_flagged(account_id, thread_id, false)?;
                self.set_thread_label(account_id, thread_id, "STARRED", false)?;
                let conn = self.lock()?;
                Self::apply_tag_rewrite(
                    &conn,
                    account_id,
                    thread_id,
                    &["STARRED".to_string()],
                    None,
                )?;
            }
        }

        if add_upper.iter().any(|l| l == "UNREAD") {
            self.mark_unread_for_account(account_id, thread_ids)?;
        } else if remove_upper.iter().any(|l| l == "UNREAD") {
            self.mark_read_for_account(account_id, thread_ids)?;
        }

        if add_upper.iter().any(|l| l == "SNOOZED") {
            for thread_id in thread_ids {
                self.set_thread_label(account_id, thread_id, "SNOOZED", true)?;
            }
        } else if remove_upper.iter().any(|l| l == "SNOOZED") {
            self.unsnooze_threads(account_id, thread_ids)?;
        }

        let classified = |label: &str| -> bool {
            Self::canonical_folder_label(label).is_some()
                || matches!(label, "IMPORTANT" | "STARRED" | "UNREAD" | "SNOOZED")
        };
        let generic = |labels: &[String]| -> Vec<String> {
            labels
                .iter()
                .filter(|label| {
                    !label.trim().is_empty() && !classified(&label.trim().to_ascii_uppercase())
                })
                .cloned()
                .collect()
        };
        for label in generic(remove_labels) {
            for thread_id in thread_ids {
                self.set_thread_label(account_id, thread_id, &label, false)?;
            }
        }
        for label in generic(add_labels) {
            for thread_id in thread_ids {
                self.set_thread_label(account_id, thread_id, &label, true)?;
            }
        }
        // Flag/label mutations must not serve stale snapshots (P1-7b).
        for thread_id in thread_ids {
            self.invalidate_thread_summary(account_id, thread_id)?;
        }
        Ok(())
    }

    /// Snoozes one thread until wake_at (ISO 8601). The instant is
    /// normalized to YYYY-MM-DDTHH:MM:SSZ so list filters can compare
    /// strings against strftime('now'). Past instants are accepted and
    /// simply read as already expired (see snooze_threads).
    pub fn snooze_thread(
        &self,
        account_id: &str,
        thread_id: &str,
        wake_at: &str,
    ) -> StorageResult<()> {
        require_nonempty("account_id", account_id)?;
        require_nonempty("thread_id", thread_id)?;
        let seconds = crate::parse_iso8601_seconds(wake_at)?;
        let normalized = crate::format_iso8601_utc(seconds);
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO snoozed_threads(thread_id, account_id, wake_at) VALUES (?1, ?2, ?3)              ON CONFLICT(account_id, thread_id) DO UPDATE SET                  wake_at = excluded.wake_at",
            params![thread_id, account_id, normalized],
        )?;
        Self::delete_summary_on(&conn, account_id, thread_id)?;
        Ok(())
    }

    /// Snoozes threads until wake_at. Read-time expiry only: list
    /// filters compare wake_at > now, so once the instant passes the
    /// thread naturally reappears in its folder and leaves the snoozed
    /// folder. There is no background waker and no row cleanup sweep;
    /// unsnooze_threads removes rows explicitly.
    pub fn snooze_threads(
        &self,
        account_id: &str,
        thread_ids: &[String],
        wake_at: &str,
    ) -> StorageResult<()> {
        // Validate (and normalize-parse) once so a bad timestamp fails
        // before any thread is snoozed.
        let _ = crate::parse_iso8601_seconds(wake_at)?;
        for thread_id in thread_ids {
            self.snooze_thread(account_id, thread_id, wake_at)?;
        }
        Ok(())
    }

    /// Removes the wake row and any SNOOZED thread_label for one
    /// thread. The thread's effective folder is unchanged (its origin
    /// folder, or wherever a move put it).
    pub fn unsnooze_thread(&self, account_id: &str, thread_id: &str) -> StorageResult<()> {
        require_nonempty("account_id", account_id)?;
        require_nonempty("thread_id", thread_id)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM snoozed_threads WHERE thread_id = ?1 AND account_id = ?2",
            params![thread_id, account_id],
        )?;
        tx.execute(
            "DELETE FROM thread_labels WHERE account_id = ?1 AND thread_id = ?2 AND label_id = 'SNOOZED'",
            params![account_id, thread_id],
        )?;
        Self::delete_summary_on(&tx, account_id, thread_id)?;
        tx.commit()?;
        Ok(())
    }

    /// Unsnoozes every listed thread (see unsnooze_thread).
    pub fn unsnooze_threads(&self, account_id: &str, thread_ids: &[String]) -> StorageResult<()> {
        for thread_id in thread_ids {
            self.unsnooze_thread(account_id, thread_id)?;
        }
        Ok(())
    }

    /// Thread ids with an active (unexpired) snooze for an account,
    /// earliest wake first.
    pub fn list_snoozed_thread_ids(&self, account_id: &str) -> StorageResult<Vec<String>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT thread_id FROM snoozed_threads \
             WHERE account_id = ?1 AND wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now') \
             ORDER BY wake_at ASC, thread_id ASC",
        )?;
        let ids = stmt
            .query_map(params![account_id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<String>, rusqlite::Error>>()?;
        Ok(ids)
    }

    /// Number of threads with an active snooze for an account.
    pub fn snoozed_count(&self, account_id: &str) -> StorageResult<u64> {
        Ok(u64::try_from(self.list_snoozed_thread_ids(account_id)?.len()).unwrap_or(0))
    }

    /// Number of threads marked IMPORTANT for an account (important
    /// column or reserved thread_label), excluding actively snoozed
    /// threads like every other non-snoozed folder count.
    pub fn important_count(&self, account_id: &str) -> StorageResult<u64> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT m.thread_id) FROM messages m WHERE m.account_id = ?1 \
             AND (m.important = 1 OR EXISTS (SELECT 1 FROM thread_labels tl \
                 WHERE tl.thread_id = m.thread_id AND tl.account_id = m.account_id AND tl.label_id = 'IMPORTANT')) \
             AND NOT EXISTS (SELECT 1 FROM snoozed_threads st \
                 WHERE st.thread_id = m.thread_id AND st.account_id = m.account_id \
                 AND st.wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
            params![account_id],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Deletes messages by id (blobs cascade). Thread summary rows left
    /// with no messages are removed too. Returns messages deleted.
    pub fn delete_messages(&self, message_ids: &[String]) -> StorageResult<u64> {
        if message_ids.is_empty() {
            return Ok(0);
        }
        let placeholders = in_placeholders(message_ids.len());
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let thread_keys: Vec<(String, String)> = {
            let sql = format!(
                "SELECT DISTINCT account_id, thread_id FROM messages WHERE id IN ({placeholders})"
            );
            let mut stmt = tx.prepare(&sql)?;
            let collected = stmt
                .query_map(params_from_iter(message_ids.iter()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<(String, String)>, rusqlite::Error>>()?;
            collected
        };
        let deleted = tx.execute(
            &format!("DELETE FROM messages WHERE id IN ({placeholders})"),
            params_from_iter(message_ids.iter()),
        )?;
        for (account_id, thread_id) in &thread_keys {
            tx.execute(
                "DELETE FROM threads WHERE account_id = ?1 AND id = ?2 \
                 AND NOT EXISTS (SELECT 1 FROM messages \
                     WHERE account_id = threads.account_id AND thread_id = threads.id)",
                params![account_id, thread_id],
            )?;
        }
        tx.commit()?;
        Ok(u64::try_from(deleted).unwrap_or(0))
    }

    /// Removes every locally mirrored copy (a Drafts-folder `messages` row) of the
    /// draft carrying this RFC Message-ID, and refreshes the thread summaries they
    /// belonged to. Called as soon as the server copy is gone (a confirmed
    /// `deleteDraft`, or the replace step of `appendDraft`) so the mirror never
    /// outlives the server copy until the next Drafts reconcile. Matches by the
    /// normalised Message-ID (angle brackets and case ignored) and only ever touches
    /// draft rows, never a delivered message that happens to share the id.
    /// Returns the number of rows removed.
    pub fn delete_draft_mirror_rows(
        &self,
        account_id: &str,
        rfc_message_id: &str,
    ) -> StorageResult<u64> {
        let key = crate::drafts::normalize_rfc_id(rfc_message_id);
        if key.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, thread_id FROM messages \
                 WHERE account_id = ?1 AND (draft = 1 OR moved_to = 'DRAFT') \
                   AND message_id IS NOT NULL \
                   AND lower(trim(message_id, '<> ')) = ?2",
            )?;
            let collected = stmt
                .query_map(params![account_id, key], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<(String, String)>, rusqlite::Error>>()?;
            collected
        };
        if rows.is_empty() {
            return Ok(0);
        }
        let mut deleted = 0u64;
        for (id, _) in &rows {
            deleted +=
                u64::try_from(tx.execute("DELETE FROM messages WHERE id = ?1", params![id])?)
                    .unwrap_or(0);
        }
        let mut threads: Vec<&String> = rows.iter().map(|(_, t)| t).collect();
        threads.sort();
        threads.dedup();
        for thread_id in threads {
            let remaining: i64 = tx.query_row(
                "SELECT COUNT(*) FROM messages WHERE account_id = ?1 AND thread_id = ?2",
                params![account_id, thread_id],
                |row| row.get(0),
            )?;
            if remaining == 0 {
                tx.execute(
                    "DELETE FROM threads WHERE account_id = ?1 AND id = ?2",
                    params![account_id, thread_id],
                )?;
            } else {
                refresh_thread_summary_conn(&tx, account_id, thread_id)?;
            }
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// Loads a full thread's raw rows, blobs, and label memberships under
    /// the caller's connection lock; JSON parsing/serialization happens
    /// afterwards in build_thread_from_parts.
    fn load_thread_parts(
        conn: &Connection,
        account_id: &str,
        thread_id: &str,
    ) -> StorageResult<ThreadParts> {
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m \
             WHERE m.account_id = ?1 AND m.thread_id = ?2 \
             ORDER BY m.received_at ASC, m.uid ASC, m.id ASC"
        );
        let records: Vec<MessageRecord> = {
            let mut stmt = conn.prepare(&sql)?;
            let collected = stmt
                .query_map(params![account_id, thread_id], message_from_row)?
                .collect::<Result<Vec<MessageRecord>, rusqlite::Error>>()?;
            collected
        };
        let blobs: HashMap<String, MessageBlobRecord> = {
            // raw_mime deliberately not selected: thread assembly never
            // reads it (to_parsed_message overlays only processed_html
            // and body_text), and cached raw MIME is the largest blob
            // column — loading it here copied megabytes per thread open
            // just to drop them. get_blob still returns it on demand.
            let mut stmt = conn.prepare(
                "SELECT b.message_id, NULL AS raw_mime, b.processed_html, b.body_text \
                 FROM message_blobs b JOIN messages m ON m.id = b.message_id \
                 WHERE m.account_id = ?1 AND m.thread_id = ?2",
            )?;
            let rows = stmt.query_map(params![account_id, thread_id], |row| {
                Ok((row.get::<_, String>("message_id")?, blob_from_row(row)?))
            })?;
            let mut map = HashMap::new();
            for row in rows {
                let (message_id, blob) = row?;
                map.insert(message_id, blob);
            }
            map
        };
        let memberships: Vec<(String, Option<String>)> = {
            let mut stmt = conn.prepare(
                "SELECT tl.label_id, l.name FROM thread_labels tl \
                 LEFT JOIN labels l ON l.id = tl.label_id \
                 WHERE tl.account_id = ?1 AND tl.thread_id = ?2 ORDER BY tl.label_id ASC",
            )?;
            let collected = stmt
                .query_map(params![account_id, thread_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                })?
                .collect::<Result<Vec<(String, Option<String>)>, rusqlite::Error>>()?;
            collected
        };
        Ok((records, blobs, memberships))
    }

    fn build_thread_from_parts(
        records: &[MessageRecord],
        blobs: &HashMap<String, MessageBlobRecord>,
        memberships: &[(String, Option<String>)],
    ) -> StorageResult<ThreadResponse> {
        let mut messages: Vec<ParsedMessage> = Vec::with_capacity(records.len());
        for record in records {
            messages.push(record.to_parsed_message(blobs.get(&record.id))?);
        }
        let mut labels: Vec<LabelRef> = Vec::new();
        for message in &messages {
            for tag in &message.tags {
                let candidate = LabelRef::new(tag.id.clone(), tag.name.clone());
                if !labels.contains(&candidate) {
                    labels.push(candidate);
                }
            }
        }
        for (label_id, name) in memberships {
            if !labels.iter().any(|existing| existing.id == *label_id) {
                labels.push(LabelRef::new(
                    label_id.clone(),
                    name.clone().unwrap_or_else(|| label_id.clone()),
                ));
            }
        }
        let latest = messages
            .iter()
            .rev()
            .find(|message| !message.is_draft_message())
            .cloned();
        let total_replies = messages
            .iter()
            .filter(|message| !message.is_draft_message())
            .count();
        Ok(ThreadResponse {
            has_unread: messages.iter().any(|message| message.unread),
            total_replies: u32::try_from(total_replies).unwrap_or(u32::MAX),
            is_latest_draft: messages.last().map(|m| m.is_draft_message()),
            latest,
            labels,
            messages,
        })
    }

    /// Assembles a full thread under the caller's connection (legacy test
    /// helper; production get_thread loads under the lock then parses
    /// outside it).
    #[cfg(test)]
    fn assemble_thread(
        conn: &Connection,
        account_id: &str,
        thread_id: &str,
    ) -> StorageResult<ThreadResponse> {
        let (records, blobs, memberships) = Self::load_thread_parts(conn, account_id, thread_id)?;
        Self::build_thread_from_parts(&records, &blobs, &memberships)
    }

    /// Fetches a full thread (all messages with bodies) for an account.
    /// NotFound when the thread has no messages for that account.
    pub fn get_thread(&self, account_id: &str, thread_id: &str) -> StorageResult<ThreadResponse> {
        let (records, blobs, memberships) = {
            let conn = self.lock()?;
            Self::load_thread_parts(&conn, account_id, thread_id)?
        };
        let thread = Self::build_thread_from_parts(&records, &blobs, &memberships)?;
        if thread.messages.is_empty() {
            return Err(StorageError::NotFound(format!(
                "thread {thread_id} for account {account_id}"
            )));
        }
        Ok(thread)
    }

    /// Stores the body-free summary snapshot for a thread (threads table),
    /// used by list_threads when present.
    pub fn upsert_thread_summary(
        &self,
        account_id: &str,
        thread_id: &str,
        summary: &ThreadListSummary,
    ) -> StorageResult<()> {
        require_nonempty("account_id", account_id)?;
        require_nonempty("thread_id", thread_id)?;
        self.upsert_thread_summary_json(account_id, thread_id, &serde_json::to_string(summary)?)
    }

    /// Stores a pre-serialized thread-summary JSON snapshot after
    /// validating it. Two shapes are accepted, matching
    /// docs/DATA_CONTRACTS.md: a serialized ThreadListSummary, and the
    /// documented StoredThreadSummary v1 payload
    /// ({ v: 1, latest, messages: [{ id, isDraft }] }). Payloads matching
    /// neither shape (or a StoredThreadSummary with a version other than
    /// v1) are rejected; a payload matching neither shape returns the
    /// ThreadListSummary parse error it failed first.
    pub fn upsert_thread_summary_json(
        &self,
        account_id: &str,
        thread_id: &str,
        summary_json: &str,
    ) -> StorageResult<()> {
        require_nonempty("account_id", account_id)?;
        require_nonempty("thread_id", thread_id)?;
        match serde_json::from_str::<ThreadListSummary>(summary_json) {
            Ok(_) => {}
            Err(list_error) => match serde_json::from_str::<StoredThreadSummary>(summary_json) {
                Ok(stored) => {
                    if stored.v != StoredThreadSummary::VERSION_V1 {
                        return Err(StorageError::InvalidInput(format!(
                            "unsupported StoredThreadSummary version {} (expected v1)",
                            stored.v
                        )));
                    }
                    if stored.latest.id.trim().is_empty() {
                        return Err(StorageError::InvalidInput(
                            "StoredThreadSummary latest.id must not be empty".into(),
                        ));
                    }
                }
                Err(_) => return Err(list_error.into()),
            },
        }
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO threads(id, account_id, summary_json) VALUES (?1, ?2, ?3) \
             ON CONFLICT(account_id, id) DO UPDATE SET \
                 summary_json = excluded.summary_json",
            params![thread_id, account_id, summary_json],
        )?;
        Ok(())
    }

    /// Drops the stored summary snapshot for one (account, thread) so
    /// the next read reassembles live state. Called after every local
    /// mutation that changes labels/flags/folder (audit R2 P1-7b):
    /// snapshots otherwise serve stale tags to IPC search post-filters.
    pub fn invalidate_thread_summary(
        &self,
        account_id: &str,
        thread_id: &str,
    ) -> StorageResult<()> {
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        Self::delete_summary_on(&conn, account_id, thread_id)
    }

    fn delete_summary_on(
        conn: &Connection,
        account_id: &str,
        thread_id: &str,
    ) -> StorageResult<()> {
        conn.execute(
            "DELETE FROM threads WHERE account_id = ?1 AND id = ?2",
            params![account_id, thread_id],
        )?;
        Ok(())
    }

    /// Drops snapshots for every thread with a message in one mailbox
    /// (flag-pull path: mailbox-scoped invalidation without threading
    /// the account through the engine's flag updater signature).
    pub fn invalidate_summaries_for_mailbox(&self, mailbox_id: &str) -> StorageResult<()> {
        require_nonempty("mailbox_id", mailbox_id)?;
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM threads WHERE (account_id, id) IN (SELECT DISTINCT account_id, thread_id FROM messages WHERE mailbox_id = ?1)",
            params![mailbox_id],
        )?;
        Ok(())
    }

    /// Fetches the stored summary JSON for a thread in one account.
    /// Thread keys are content-derived and can exist in multiple
    /// accounts; unscoped reads would leak the other account's snapshot.
    pub fn get_stored_summary_json(
        &self,
        account_id: &str,
        thread_id: &str,
    ) -> StorageResult<Option<String>> {
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        let mut stmt =
            conn.prepare("SELECT summary_json FROM threads WHERE account_id = ?1 AND id = ?2")?;
        let mut rows = stmt.query(params![account_id, thread_id])?;
        match rows.next()? {
            Some(row) => Ok(row.get::<_, Option<String>>(0)?),
            None => Ok(None),
        }
    }

    /// Builds body-free list summaries for a set of (account, thread,
    /// stored_summary_json) keys without assembling full threads or loading
    /// blobs (E-05). Lightweight columns (tags_json, flags, draft, unread)
    /// provide live labels/counters; the stored snapshot supplies the
    /// latest message when valid, falling back to ONE lightweight message
    /// row (no blob) only for snapshots that are missing, invalid, or
    /// point at a deleted message. JSON parsing happens outside the
    /// connection lock.
    pub(crate) fn summaries_for_threads(
        &self,
        keys: &[(String, String, Option<String>)],
    ) -> StorageResult<Vec<Option<ThreadListSummary>>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut by_account: HashMap<String, Vec<String>> = HashMap::new();
        for (account, thread, _) in keys {
            let threads = by_account.entry(account.clone()).or_default();
            if !threads.contains(thread) {
                threads.push(thread.clone());
            }
        }
        let (light_map, labels_map) = {
            let conn = self.lock()?;
            let mut light_map: HashMap<(String, String), Vec<LightMessageRow>> = HashMap::new();
            let mut labels_map: ThreadLabelRows = HashMap::new();
            for (account, thread_ids) in &by_account {
                for (thread, rows) in load_light_messages_for_thread(&conn, account, thread_ids)? {
                    light_map.insert((account.clone(), thread), rows);
                }
                for (thread, rows) in load_thread_label_rows(&conn, account, thread_ids)? {
                    let labels = labels_map
                        .entry(format!("{account}\0{thread}"))
                        .or_default();
                    labels.extend(rows);
                }
            }
            (light_map, labels_map)
        };
        let live_infos: Vec<ThreadLiveInfo> = keys
            .iter()
            .map(|(account, thread, _)| {
                let rows = light_map
                    .get(&(account.clone(), thread.clone()))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let memberships = labels_map
                    .get(&format!("{account}\0{thread}"))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                compute_live_info(rows, memberships)
            })
            .collect();
        let parsed_stored: Vec<ParsedStoredSummary> = keys
            .iter()
            .map(|(_, _, stored)| parse_stored_summary_enum(stored.as_deref()))
            .collect();
        let mut needed_latest: HashMap<(String, String), ()> = HashMap::new();
        for (((account, _, _), live), stored) in keys.iter().zip(&live_infos).zip(&parsed_stored) {
            let stored_latest_id = match stored {
                ParsedStoredSummary::List(summary) => Some(summary.latest.id.as_str()),
                ParsedStoredSummary::V1(snapshot) => Some(snapshot.latest.id.as_str()),
                ParsedStoredSummary::Absent => None,
            };
            let latest_is_live =
                stored_latest_id.is_some_and(|id| live.unread_by_id.contains_key(id));
            let need_computed = match stored {
                ParsedStoredSummary::Absent => live.latest_id.is_some(),
                ParsedStoredSummary::List(_) | ParsedStoredSummary::V1(_) => {
                    live.latest_id.is_some() && !latest_is_live
                }
            };
            if need_computed {
                if let Some(latest_id) = &live.latest_id {
                    needed_latest.insert((account.clone(), latest_id.clone()), ());
                }
            }
        }
        let mut latest_parsed: HashMap<(String, String), ParsedMessage> = HashMap::new();
        if !needed_latest.is_empty() {
            let records = {
                let conn = self.lock()?;
                let mut records = HashMap::new();
                for (account, message_id) in needed_latest.keys() {
                    if let Some(record) =
                        load_message_record_for_account(&conn, account, message_id)?
                    {
                        records.insert((account.clone(), message_id.clone()), record);
                    }
                }
                records
            };
            for (key, record) in records {
                latest_parsed.insert(key, record.to_parsed_message(None)?);
            }
        }
        let mut out = Vec::with_capacity(keys.len());
        for (((account, _, _), live), stored) in keys.iter().zip(live_infos).zip(parsed_stored) {
            let computed_latest = live
                .latest_id
                .as_ref()
                .and_then(|id| latest_parsed.get(&(account.clone(), id.clone())).cloned());
            out.push(build_thread_summary(stored, &live, computed_latest));
        }
        Ok(out)
    }

    /// Legacy full-assembly summary derivation kept under cfg(test) so the
    /// fast summary path can be asserted byte-for-byte identical on a
    /// fixture (E-05).
    #[cfg(test)]
    fn summary_for_legacy(
        conn: &Connection,
        account_id: &str,
        thread_id: &str,
        stored_json: Option<&str>,
    ) -> StorageResult<Option<ThreadListSummary>> {
        let computed_thread = Self::assemble_thread(conn, account_id, thread_id)?;
        let computed = ThreadListSummary::from_thread(&computed_thread);
        let stored = stored_json
            .filter(|text| !text.trim().is_empty())
            .and_then(|text| {
                if let Ok(mut summary) = serde_json::from_str::<ThreadListSummary>(text) {
                    summary.strip_bodies();
                    return Some(summary);
                }
                let stored = serde_json::from_str::<StoredThreadSummary>(text).ok()?;
                if stored.v != StoredThreadSummary::VERSION_V1 {
                    return None;
                }
                Some(stored.to_list_summary(&computed_thread))
            });
        let latest_is_live = |summary: &ThreadListSummary| {
            computed_thread
                .messages
                .iter()
                .any(|message| message.id == summary.latest.id)
        };
        Ok(match (stored, computed) {
            (Some(mut stored_summary), Some(computed_summary)) => {
                if !latest_is_live(&stored_summary) {
                    Some(computed_summary)
                } else {
                    stored_summary.labels = computed_summary.labels.clone();
                    stored_summary.has_unread = computed_summary.has_unread;
                    stored_summary.has_draft = computed_summary.has_draft;
                    stored_summary.total_replies = computed_summary.total_replies;
                    stored_summary.is_group_thread = stored_summary.latest.recipient_count() > 1;
                    if let Some(live) = computed_thread
                        .messages
                        .iter()
                        .find(|m| m.id == stored_summary.latest.id)
                    {
                        stored_summary.latest.unread = live.unread;
                    }
                    Some(stored_summary)
                }
            }
            (Some(stored_summary), None) => {
                if latest_is_live(&stored_summary) {
                    Some(stored_summary)
                } else {
                    None
                }
            }
            (None, computed_summary) => computed_summary,
        })
    }

    fn list_threads_impl(
        &self,
        account_id: Option<&str>,
        request: &ListThreadsRequest,
        page_size: u32,
        page_token: Option<u64>,
    ) -> StorageResult<ListThreadsResponse> {
        let effective_page_size = if page_size > 0 {
            page_size
        } else {
            request.max_results.unwrap_or(50)
        }
        .min(500);
        if effective_page_size == 0 {
            return Err(StorageError::InvalidInput(
                "page size must be at least 1".into(),
            ));
        }
        let offset = match page_token {
            Some(value) => value,
            None => match &request.page_token {
                Some(token) if !token.trim().is_empty() => {
                    token.trim().parse::<u64>().map_err(|_| {
                        StorageError::InvalidInput(format!(
                            "page_token {token:?} is not a numeric offset"
                        ))
                    })?
                }
                _ => 0,
            },
        };

        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        let mut conditions: Vec<String> = Vec::new();
        push_list_scope_conditions(
            &mut params,
            &mut conditions,
            account_id,
            request.folder.as_str(),
            request.label_ids.as_deref(),
            ListScope::Row,
        );

        let query_text = request.query.clone().unwrap_or_default();
        let parsed_query = {
            let mut param = || -> String {
                // is: folder branches may need the folder text itself as a
                // parameter; reuse a neutral placeholder bound later.
                bind_param(&mut params, rusqlite::types::Value::Text(String::new()))
            };
            parse_query(&query_text, &mut param)
        };
        // parse_query is: folder fragments that needed a parameter got an
        // empty-string binding, which matches nothing extra; the common
        // is: filters need no parameters at all.
        conditions.extend(parsed_query.conditions.iter().cloned());

        let use_fts = !parsed_query.fts_terms.is_empty();
        let fts_value = parsed_query.fts_terms.join(" AND ");
        let fts_placeholder = if use_fts {
            Some(bind_param(
                &mut params,
                rusqlite::types::Value::Text(fts_value),
            ))
        } else {
            None
        };
        let limit_placeholder = bind_param(
            &mut params,
            rusqlite::types::Value::Integer(i64::from(effective_page_size + 1)),
        );
        let offset_placeholder = bind_param(
            &mut params,
            rusqlite::types::Value::Integer(i64::try_from(offset).unwrap_or(i64::MAX)),
        );

        let mut sql = String::from(
            "SELECT m.thread_id AS thread_id, MAX(m.account_id) AS account_id, \
                    MAX(t.summary_json) AS summary_json \
             FROM messages m \
             JOIN mailboxes mb ON mb.id = m.mailbox_id \
             LEFT JOIN threads t ON t.id = m.thread_id AND t.account_id = m.account_id",
        );
        if use_fts {
            sql.push_str(" JOIN message_fts fts ON fts.rowid = m.rowid");
        }
        let mut all_conditions = conditions;
        if let (Some(placeholder), true) = (&fts_placeholder, use_fts) {
            all_conditions.push(format!("fts.message_fts MATCH {placeholder}"));
        }
        if !all_conditions.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&all_conditions.join(" AND "));
        }
        // The row displays the newest non-draft in the whole thread, so the
        // order key has to be that same instant. MAX(m.received_at) only
        // sees rows that passed the folder filter, which left a sent reply
        // sorted as if the thread still ended at its inbox start. Drafts
        // are excluded to match the displayed date; a draft-only thread
        // (no non-draft anywhere) falls back to the folder match.
        sql.push_str(&format!(
            " GROUP BY m.thread_id ORDER BY COALESCE( \
                (SELECT MAX(mx.received_at) FROM messages mx \
                  WHERE mx.thread_id = m.thread_id \
                    AND mx.account_id = m.account_id \
                    AND mx.draft = 0), \
                MAX(m.received_at) \
             ) DESC, m.thread_id ASC \
             LIMIT {limit_placeholder} OFFSET {offset_placeholder}"
        ));

        let rows: Vec<(String, String, Option<String>)> = {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&sql)?;
            let collected = stmt
                .query_map(params_from_iter(params.iter().cloned()), |row| {
                    Ok((
                        row.get::<_, String>("thread_id")?,
                        row.get::<_, String>("account_id")?,
                        row.get::<_, Option<String>>("summary_json")?,
                    ))
                })?
                .collect::<Result<Vec<(String, String, Option<String>)>, rusqlite::Error>>()?;
            collected
        };

        let has_more = rows.len() > effective_page_size as usize;
        let page_rows: Vec<(String, String, Option<String>)> = rows
            .into_iter()
            .take(effective_page_size as usize)
            .collect();
        let summary_keys: Vec<(String, String, Option<String>)> = page_rows
            .iter()
            .map(|(thread_id, account, summary_json)| {
                (account.clone(), thread_id.clone(), summary_json.clone())
            })
            .collect();
        let summaries = self.summaries_for_threads(&summary_keys)?;
        let threads: Vec<ListedThread> = page_rows
            .into_iter()
            .zip(summaries)
            .map(|((thread_id, _, _), summary)| ListedThread {
                id: thread_id,
                history_id: None,
                summary,
            })
            .collect();
        Ok(ListThreadsResponse {
            threads,
            next_page_token: has_more
                .then(|| (offset + u64::from(effective_page_size)).to_string()),
        })
    }

    /// Lists threads matching a ListThreadsRequest. `page_size` overrides
    /// request.max_results when non-zero (50 by default, capped at 500);
    /// `page_token` is a numeric offset overriding request.page_token.
    /// Threads order by their newest non-draft message (the time the row
    /// displays), including messages outside the requested folder, then by
    /// thread id. The response carries the next offset as a string token
    /// when more pages exist.
    pub fn list_threads(
        &self,
        request: &ListThreadsRequest,
        page_size: u32,
        page_token: Option<u64>,
    ) -> StorageResult<ListThreadsResponse> {
        self.list_threads_impl(None, request, page_size, page_token)
    }

    /// Account-scoped variant of list_threads.
    pub fn list_threads_for_account(
        &self,
        account_id: &str,
        request: &ListThreadsRequest,
        page_size: u32,
        page_token: Option<u64>,
    ) -> StorageResult<ListThreadsResponse> {
        self.list_threads_impl(Some(account_id), request, page_size, page_token)
    }

    /// Search + folder/label filtering + paging all in SQL (E-18/E-19).
    /// The search clause/params compile over aliases m/mb; folder and
    /// label predicates are applied at thread scope so a matching message
    /// anywhere in a thread keeps a thread whose folder/label label lives
    /// on another message, preserving the previous post-filter semantics
    /// while paging in the database.
    #[allow(clippy::too_many_arguments)]
    pub fn search_threads_page(
        &self,
        account_id: &str,
        joins: &[String],
        clause: &str,
        query_params: &[rusqlite::types::Value],
        folder: &str,
        label_ids: Option<&[String]>,
        page_size: u32,
        offset: u64,
    ) -> StorageResult<ListThreadsResponse> {
        require_nonempty("account_id", account_id)?;
        let effective_page_size = if page_size > 0 { page_size } else { 50 }.min(500);
        let mut params: Vec<rusqlite::types::Value> = query_params.to_vec();
        let mut conditions: Vec<String> = vec![format!("({clause})")];
        push_list_scope_conditions(
            &mut params,
            &mut conditions,
            Some(account_id),
            folder,
            label_ids,
            ListScope::Thread,
        );
        let limit_placeholder = bind_param(
            &mut params,
            rusqlite::types::Value::Integer(i64::from(effective_page_size + 1)),
        );
        let offset_placeholder = bind_param(
            &mut params,
            rusqlite::types::Value::Integer(i64::try_from(offset).unwrap_or(i64::MAX)),
        );
        let joins_sql = joins.join(" ");
        let sql = format!(
            "SELECT m.thread_id AS thread_id, MAX(m.account_id) AS account_id, \
                    MAX(t.summary_json) AS summary_json \
             FROM messages m \
             JOIN mailboxes mb ON mb.id = m.mailbox_id \
             LEFT JOIN threads t ON t.id = m.thread_id AND t.account_id = m.account_id \
             LEFT JOIN message_meta mm ON mm.message_id = m.id \
             {joins_sql} \
             WHERE {} \
             GROUP BY m.thread_id \
             ORDER BY MAX(m.received_at) DESC, m.thread_id ASC \
             LIMIT {limit_placeholder} OFFSET {offset_placeholder}",
            conditions.join(" AND ")
        );
        let rows: Vec<(String, String, Option<String>)> = {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&sql)?;
            let collected = stmt
                .query_map(params_from_iter(params.iter().cloned()), |row| {
                    Ok((
                        row.get::<_, String>("thread_id")?,
                        row.get::<_, String>("account_id")?,
                        row.get::<_, Option<String>>("summary_json")?,
                    ))
                })?
                .collect::<Result<Vec<(String, String, Option<String>)>, rusqlite::Error>>()?;
            collected
        };
        let has_more = rows.len() > effective_page_size as usize;
        let page_rows: Vec<(String, String, Option<String>)> = rows
            .into_iter()
            .take(effective_page_size as usize)
            .collect();
        let summary_keys: Vec<(String, String, Option<String>)> = page_rows
            .iter()
            .map(|(thread_id, account, summary_json)| {
                (account.clone(), thread_id.clone(), summary_json.clone())
            })
            .collect();
        let summaries = self.summaries_for_threads(&summary_keys)?;
        let threads: Vec<ListedThread> = page_rows
            .into_iter()
            .zip(summaries)
            .map(|((thread_id, _, _), summary)| ListedThread {
                id: thread_id,
                history_id: None,
                summary,
            })
            .collect();
        Ok(ListThreadsResponse {
            threads,
            next_page_token: has_more
                .then(|| (offset + u64::from(effective_page_size)).to_string()),
        })
    }

    /// Unified inbox page across accounts using a stable keyset cursor
    /// (E-18): one SQL query groups inbox threads per (account, thread),
    /// sorts by latest non-draft received_at DESC with deterministic
    /// tie-breaks, and pages by (sort_key, thread_id, account_id) instead
    /// of a capped per-account fetch. Deep pages keep returning rows.
    pub fn list_unified_inbox_page(
        &self,
        account_ids: &[String],
        page_size: u32,
        cursor: Option<&str>,
    ) -> StorageResult<crate::records::UnifiedInboxPage> {
        if page_size == 0 {
            return Err(StorageError::InvalidInput(
                "page size must be at least 1".into(),
            ));
        }
        if account_ids.is_empty() {
            return Ok(crate::records::UnifiedInboxPage {
                rows: Vec::new(),
                next_page_token: None,
            });
        }
        #[derive(serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct UnifiedCursor {
            received_on: String,
            thread_id: String,
            account_id: String,
        }
        let parsed_cursor = match cursor.map(str::trim).filter(|c| !c.is_empty()) {
            Some(raw) => Some(
                serde_json::from_str::<UnifiedCursor>(raw)
                    .map_err(|_| StorageError::InvalidInput("invalid cursor".into()))?,
            ),
            None => None,
        };
        let effective_page_size = page_size.min(500);
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        let account_placeholders = account_ids
            .iter()
            .map(|id| bind_param(&mut params, rusqlite::types::Value::Text(id.clone())))
            .collect::<Vec<String>>()
            .join(", ");
        let mut cursor_conditions = Vec::new();
        if let Some(cursor) = &parsed_cursor {
            let p_key = bind_param(
                &mut params,
                rusqlite::types::Value::Text(cursor.received_on.clone()),
            );
            let p_key2 = bind_param(
                &mut params,
                rusqlite::types::Value::Text(cursor.received_on.clone()),
            );
            let p_thread = bind_param(
                &mut params,
                rusqlite::types::Value::Text(cursor.thread_id.clone()),
            );
            let p_thread2 = bind_param(
                &mut params,
                rusqlite::types::Value::Text(cursor.thread_id.clone()),
            );
            let p_account = bind_param(
                &mut params,
                rusqlite::types::Value::Text(cursor.account_id.clone()),
            );
            cursor_conditions.push(format!(
                "(sort_key < {p_key} OR (sort_key = {p_key2} AND (thread_id > {p_thread} OR (thread_id = {p_thread2} AND account_id > {p_account}))))"
            ));
        }
        let limit_placeholder = bind_param(
            &mut params,
            rusqlite::types::Value::Integer(i64::from(effective_page_size + 1)),
        );
        let mut inbox_fragment = folder_fragment_aliased("inbox", "m", "mb", &mut || "?1".into());
        let saturated = String::from(
            "AND NOT EXISTS (SELECT 1 FROM snoozed_threads st WHERE st.thread_id = m.thread_id AND st.account_id = m.account_id AND st.wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now')) \
             AND NOT EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = m.thread_id AND tl.account_id = m.account_id AND tl.label_id = 'SNOOZED')",
        );
        if !saturated.is_empty() {
            inbox_fragment.push(' ');
            inbox_fragment.push_str(&saturated);
        }
        let outer_where = if cursor_conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", cursor_conditions.join(" AND "))
        };
        let sql = format!(
            "SELECT account_id, thread_id, summary_json, sort_key FROM ( \
                 SELECT m.account_id AS account_id, m.thread_id AS thread_id, \
                        MAX(t.summary_json) AS summary_json, \
                        COALESCE( \
                            (SELECT MAX(mx.received_at) FROM messages mx \
                              WHERE mx.thread_id = m.thread_id \
                                AND mx.account_id = m.account_id \
                                AND mx.draft = 0), \
                            MAX(m.received_at) \
                        ) AS sort_key \
                 FROM messages m \
                 JOIN mailboxes mb ON mb.id = m.mailbox_id \
                 LEFT JOIN threads t ON t.id = m.thread_id AND t.account_id = m.account_id \
                 WHERE m.account_id IN ({account_placeholders}) AND {inbox_fragment} \
                 GROUP BY m.account_id, m.thread_id \
             ) {outer_where} \
             ORDER BY sort_key DESC, thread_id ASC, account_id ASC \
             LIMIT {limit_placeholder}"
        );
        type UnifiedRow = (String, String, Option<String>, String);
        let rows: Vec<UnifiedRow> = {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(&sql)?;
            let collected = stmt
                .query_map(params_from_iter(params.iter().cloned()), |row| {
                    Ok((
                        row.get::<_, String>("account_id")?,
                        row.get::<_, String>("thread_id")?,
                        row.get::<_, Option<String>>("summary_json")?,
                        row.get::<_, String>("sort_key")?,
                    ))
                })?
                .collect::<Result<Vec<UnifiedRow>, rusqlite::Error>>()?;
            collected
        };
        let has_more = rows.len() > effective_page_size as usize;
        let page_rows: Vec<UnifiedRow> = rows
            .into_iter()
            .take(effective_page_size as usize)
            .collect();
        let summary_keys: Vec<(String, String, Option<String>)> = page_rows
            .iter()
            .map(|(account, thread_id, summary_json, _)| {
                (account.clone(), thread_id.clone(), summary_json.clone())
            })
            .collect();
        let summaries = self.summaries_for_threads(&summary_keys)?;
        let next_page_token = if has_more {
            if let Some((account, thread_id, _, sort_key)) = page_rows.last() {
                Some(serde_json::to_string(&UnifiedCursor {
                    received_on: sort_key.clone(),
                    thread_id: thread_id.clone(),
                    account_id: account.clone(),
                })?)
            } else {
                None
            }
        } else {
            None
        };
        let out_rows = page_rows
            .into_iter()
            .zip(summaries)
            .map(|((account, thread_id, _, _), summary)| {
                (
                    account,
                    ListedThread {
                        id: thread_id,
                        history_id: None,
                        summary,
                    },
                )
            })
            .collect();
        Ok(crate::records::UnifiedInboxPage {
            rows: out_rows,
            next_page_token,
        })
    }

    /// Full-text search over subject, body text, and sender email using
    /// FTS5 (is: operators in the query become SQL filters). Returns up to
    /// 100 parsed messages, newest first. An empty query returns no rows.
    pub fn search_messages(&self, query: &str) -> StorageResult<Vec<ParsedMessage>> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        let parsed_query = {
            let mut param = || -> String {
                params.push(rusqlite::types::Value::Text(String::new()));
                format!("?{}", params.len())
            };
            parse_query(query, &mut param)
        };
        let use_fts = !parsed_query.fts_terms.is_empty();
        let fts_placeholder = if use_fts {
            params.push(rusqlite::types::Value::Text(
                parsed_query.fts_terms.join(" AND "),
            ));
            Some(format!("?{}", params.len()))
        } else {
            None
        };
        if !use_fts && parsed_query.conditions.is_empty() {
            return Ok(Vec::new());
        }
        let mut sql = format!("SELECT {MESSAGE_COLUMNS} FROM messages m");
        if use_fts {
            sql.push_str(" JOIN message_fts fts ON fts.rowid = m.rowid");
        }
        sql.push_str(" LEFT JOIN mailboxes mb ON mb.id = m.mailbox_id");
        let mut conditions: Vec<String> = Vec::new();
        if let Some(placeholder) = &fts_placeholder {
            conditions.push(format!("fts.message_fts MATCH {placeholder}"));
        }
        conditions.extend(parsed_query.conditions.iter().cloned());
        if !conditions.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conditions.join(" AND "));
        }
        sql.push_str(" ORDER BY m.received_at DESC, m.uid DESC LIMIT 100");

        let (records, blobs) = {
            let conn = self.lock()?;
            let records: Vec<MessageRecord> = {
                let mut stmt = conn.prepare(&sql)?;
                let collected = stmt
                    .query_map(params_from_iter(params.iter().cloned()), message_from_row)?
                    .collect::<Result<Vec<MessageRecord>, rusqlite::Error>>()?;
                collected
            };
            let mut blobs: HashMap<String, MessageBlobRecord> = HashMap::new();
            for chunk in records.chunks(400) {
                let placeholders = in_placeholders(chunk.len());
                // raw_mime omitted for the same reason as in
                // load_thread_parts: search assembly never reads it.
                let blob_sql = format!(
                    "SELECT message_id, NULL AS raw_mime, processed_html, body_text \
                     FROM message_blobs WHERE message_id IN ({placeholders})"
                );
                let mut stmt = conn.prepare(&blob_sql)?;
                let ids = chunk.iter().map(|record| record.id.clone());
                let rows = stmt.query_map(params_from_iter(ids), blob_from_row)?;
                for row in rows {
                    let blob = row?;
                    blobs.insert(blob.message_id.clone(), blob);
                }
            }
            (records, blobs)
        };
        let mut out = Vec::with_capacity(records.len());
        for record in &records {
            out.push(record.to_parsed_message(blobs.get(&record.id))?);
        }
        Ok(out)
    }

    fn count_in_folder(
        conn: &Connection,
        account_id: &str,
        folder: &str,
        unread_only: bool,
    ) -> StorageResult<u64> {
        let known = matches!(
            folder.trim().to_ascii_lowercase().as_str(),
            "" | "inbox"
                | "sent"
                | "draft"
                | "drafts"
                | "trash"
                | "bin"
                | "archive"
                | "spam"
                | "junk"
                | "starred"
                | "unread"
                | "important"
                | "snoozed"
                | "snooze"
                | "all"
                | "all mail"
                | "allmail"
        );
        let mut sql = String::from(
            "SELECT COUNT(DISTINCT m.thread_id) FROM messages m JOIN mailboxes mb ON mb.id = m.mailbox_id \
             WHERE m.account_id = ?1",
        );
        let mut params: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(account_id.to_string())];
        if unread_only {
            sql.push_str(" AND m.unread = 1");
        }
        {
            let folder_lower = folder.trim().to_ascii_lowercase();
            if folder_lower != "snoozed" && folder_lower != "snooze" {
                sql.push_str(
                    " AND NOT EXISTS (SELECT 1 FROM snoozed_threads st WHERE st.thread_id = m.thread_id AND st.account_id = m.account_id AND st.wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now')) \
                     AND NOT EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = m.thread_id AND tl.account_id = m.account_id AND tl.label_id = 'SNOOZED')",
                );
            }
        }
        if known {
            let mut no_param = || "?1".to_string();
            sql.push_str(" AND ");
            sql.push_str(&folder_fragment(folder, &mut no_param));
        } else {
            params.push(rusqlite::types::Value::Text(folder.to_string()));
            let p = format!("?{}", params.len());
            let mut iter = [p.clone(), p.clone(), p].into_iter();
            sql.push_str(" AND ");
            sql.push_str(&folder_fragment(folder, &mut || {
                iter.next().unwrap_or_else(|| "?1".to_string())
            }));
        }
        let count: i64 = conn.query_row(&sql, params_from_iter(params.iter().cloned()), |row| {
            row.get(0)
        })?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Counts unread messages in one folder (folder ids as in
    /// ListThreadsRequest; empty means inbox).
    pub fn unread_count(&self, account_id: &str, folder: &str) -> StorageResult<u64> {
        let conn = self.lock()?;
        Self::count_in_folder(&conn, account_id, folder, true)
    }

    /// Sidebar-badge counts per canonical folder for an account, in the
    /// order inbox, sent, draft, trash, archive, spam, starred.
    /// Semantics follow usual mail clients: UNREAD counts, so a fully
    /// read inbox carries no badge. Two deliberate exceptions: DRAFT
    /// counts drafts-in-progress (drafts are never "unread"), and
    /// TRASH/BIN never carries a badge (count pinned to 0) — trash size
    /// is not actionable in the sidebar. Zero-count folders are
    /// included; draft/starred counts overlap other folders.
    pub fn count_by_folder(&self, account_id: &str) -> StorageResult<Vec<(String, u64)>> {
        // Single scan with one COUNT(DISTINCT CASE …) per badge folder
        // instead of one full account scan per folder. Semantics are
        // exactly count_in_folder's per folder: unread-only everywhere
        // except DRAFT, snoozed threads excluded from every badge
        // (shared WHERE predicate — no badge folder is the snoozed
        // folder itself), TRASH pinned to 0.
        let conn = self.lock()?;
        let mut no_param = || "?1".to_string();
        let mut case_for = |folder: &str, unread_only: bool| {
            let fragment = folder_fragment(folder, &mut no_param);
            if unread_only {
                format!(
                    "COUNT(DISTINCT CASE WHEN m.unread = 1 AND {fragment} THEN m.thread_id END)"
                )
            } else {
                format!("COUNT(DISTINCT CASE WHEN {fragment} THEN m.thread_id END)")
            }
        };
        let sql = format!(
            "SELECT {}, {}, {}, 0, {}, {}, {} \
             FROM messages m JOIN mailboxes mb ON mb.id = m.mailbox_id \
             WHERE m.account_id = ?1 \
               AND NOT EXISTS (SELECT 1 FROM snoozed_threads st WHERE st.thread_id = m.thread_id AND st.account_id = m.account_id AND st.wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now')) \
               AND NOT EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = m.thread_id AND tl.account_id = m.account_id AND tl.label_id = 'SNOOZED')",
            case_for("inbox", true),
            case_for("sent", true),
            case_for("draft", false),
            case_for("archive", true),
            case_for("spam", true),
            case_for("starred", true),
        );
        let folders = ["inbox", "sent", "draft", "archive", "spam", "starred"];
        let mut counts: HashMap<String, u64> = HashMap::new();
        conn.query_row(&sql, params![account_id], |row| {
            for (i, folder) in folders.iter().enumerate() {
                let idx = if i < 3 { i } else { i + 1 };
                counts.insert(
                    folder.to_string(),
                    u64::try_from(row.get::<_, i64>(idx)?).unwrap_or(0),
                );
            }
            Ok(())
        })?;
        Ok([
            "inbox", "sent", "draft", "trash", "archive", "spam", "starred",
        ]
        .iter()
        .map(|folder| {
            (
                folder.to_string(),
                counts.get(*folder).copied().unwrap_or(0),
            )
        })
        .collect())
    }

    /// Fetches one message row by id scoped to an account, or None when it
    /// does not exist for that account.
    pub fn get_message_for_account(
        &self,
        account_id: &str,
        message_id: &str,
    ) -> StorageResult<Option<MessageRecord>> {
        let conn = self.lock()?;
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m WHERE m.id = ?1 AND m.account_id = ?2"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(params![message_id, account_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(message_from_row(row)?)),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_identity_lists_are_noops() {
        let storage = Storage::open_in_memory().expect("open");
        assert_eq!(storage.mark_read(&[]).expect("mark_read empty"), 0);
        assert_eq!(storage.mark_unread(&[]).expect("mark_unread empty"), 0);
        assert_eq!(storage.set_flagged(&[], true).expect("flag empty"), 0);
        assert_eq!(storage.delete_messages(&[]).expect("delete empty"), 0);
        assert!(storage
            .search_messages("")
            .expect("empty search")
            .is_empty());
        assert!(storage
            .search_messages("   ")
            .expect("blank search")
            .is_empty());
    }

    #[test]
    fn query_tokenizer_builds_and_terms() {
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        let parsed = parse_query("zebra \"quoted\" is:unread", &mut || {
            params.push(rusqlite::types::Value::Null);
            format!("?{}", params.len())
        });
        assert_eq!(parsed.fts_terms.len(), 2);
        assert_eq!(parsed.conditions, vec!["m.unread = 1".to_string()]);
    }
    #[test]
    fn control_characters_are_stripped_from_query_terms() {
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        let parsed = parse_query("ze\u{0000}bra and\u{0007} is:unread", &mut || {
            params.push(rusqlite::types::Value::Null);
            format!("?{}", params.len())
        });
        assert_eq!(
            parsed.fts_terms,
            vec!["\"zebra\"".to_string(), "\"and\"".to_string()]
        );
        assert!(parsed
            .fts_terms
            .iter()
            .all(|term| !term.chars().any(char::is_control)));
    }

    #[test]
    fn escape_like_escapes_all_metacharacters() {
        assert_eq!(escape_like("a%b_c\\d"), "a\\%b\\_c\\\\d");
        assert_eq!(escape_like("plain"), "plain");
    }
    #[test]
    fn lightweight_summaries_match_full_assembly_for_fixture() {
        use crate::records::{AccountRecord, StoredThreadSummary};
        use mail_core::{Attachment, HeaderPair, Mailbox, Participant, Tag};

        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc", "me@example.com", "imap"))
            .expect("account");
        let mut inbox = Mailbox::new("mb-in", "acc", "INBOX", 1);
        inbox.special_use = Some("\\Inbox".to_string());
        storage.upsert_mailbox(&inbox).expect("inbox");
        let mut draft_mb = Mailbox::new("mb-draft", "acc", "Drafts", 1);
        draft_mb.special_use = Some("\\Drafts".to_string());
        storage.upsert_mailbox(&draft_mb).expect("drafts");
        let label = crate::records::LabelRecord::new("LabelTravel", "acc", "Travel");
        storage.upsert_label(&label).expect("label");

        let seed = |uid: u64,
                    id: &str,
                    thread: &str,
                    mailbox: &str,
                    received: &str,
                    subject: &str,
                    unread: bool,
                    body: &str,
                    tags: Vec<Tag>|
         -> ParsedMessage {
            let parsed = ParsedMessage {
                id: id.to_string(),
                title: "Sender".to_string(),
                subject: subject.to_string(),
                tags,
                sender: Participant::new("Sender", "sender@example.com"),
                to: vec![Participant::from_email("me@example.com")],
                cc: Some(vec![Participant::from_email("cc@example.com")]),
                received_on: received.to_string(),
                unread,
                body: body.to_string(),
                processed_html: format!("<p>{body}</p>"),
                decoded_body: Some(body.to_string()),
                ..ParsedMessage::default()
            };
            storage
                .upsert_parsed_message("acc", mailbox, thread, uid, &parsed)
                .expect("upsert");
            storage
                .upsert_body(id, None, Some(&parsed.processed_html), Some(body))
                .expect("body");
            parsed
        };

        // Thread a: multi-message with draft, attachments, moved flag, and a
        // stored ThreadListSummary snapshot.
        let mut first = seed(
            1,
            "m-a1",
            "thread-a",
            "mb-in",
            "2026-01-01T10:00:00Z",
            "First",
            true,
            "body a1",
            vec![
                Tag::system("INBOX", "Inbox"),
                Tag::label("LabelTravel", "Travel"),
            ],
        );
        first.attachments = Some(vec![Attachment {
            attachment_id: "att".to_string(),
            filename: "a.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size: 5,
            body: "aGk=".to_string(),
            headers: vec![HeaderPair {
                name: Some("Content-Type".to_string()),
                value: Some("application/pdf".to_string()),
            }],
        }]);
        // Re-upsert with attachment metadata present in parsed_json.
        storage
            .upsert_parsed_message("acc", "mb-in", "thread-a", 1, &first)
            .expect("re-upsert");
        seed(
            2,
            "m-a2",
            "thread-a",
            "mb-in",
            "2026-01-02T10:00:00Z",
            "Re: First",
            false,
            "body a2",
            vec![Tag::system("INBOX", "Inbox")],
        );
        let draft = seed(
            3,
            "m-a3",
            "thread-a",
            "mb-draft",
            "2026-01-03T10:00:00Z",
            "Draft",
            false,
            "draft body",
            vec![Tag::system("DRAFT", "Draft")],
        );
        let _ = draft;
        storage
            .set_thread_label("acc", "thread-a", "LabelTravel", true)
            .expect("label membership");
        // Build and store the snapshot from the current live thread.
        let thread_a = storage.get_thread("acc", "thread-a").expect("thread a");
        let snapshot = ThreadListSummary::from_thread(&thread_a).expect("snapshot a");
        storage
            .upsert_thread_summary("acc", "thread-a", &snapshot)
            .expect("store summary");

        // Thread b: no stored summary, flagged + important overlays.
        seed(
            4,
            "m-b1",
            "thread-b",
            "mb-in",
            "2026-01-04T10:00:00Z",
            "Second",
            true,
            "body b1",
            vec![Tag::system("INBOX", "Inbox")],
        );
        storage
            .set_thread_flagged("acc", "thread-b", true)
            .expect("flag");
        storage
            .set_thread_important("acc", "thread-b", true)
            .expect("important");

        // Thread c: stored snapshot whose latest message was deleted.
        seed(
            5,
            "m-c1",
            "thread-c",
            "mb-in",
            "2026-01-05T10:00:00Z",
            "Old",
            false,
            "body c1",
            vec![Tag::system("INBOX", "Inbox")],
        );
        seed(
            6,
            "m-c2",
            "thread-c",
            "mb-in",
            "2026-01-06T10:00:00Z",
            "New",
            true,
            "body c2",
            vec![Tag::system("INBOX", "Inbox")],
        );
        let thread_c = storage.get_thread("acc", "thread-c").expect("thread c");
        let stale = ThreadListSummary::from_thread(&thread_c).expect("snapshot c");
        storage
            .upsert_thread_summary("acc", "thread-c", &stale)
            .expect("store c");
        storage
            .delete_messages(&["m-c2".to_string()])
            .expect("delete latest");

        // Thread d: stored documented StoredThreadSummary v1 shape.
        seed(
            7,
            "m-d1",
            "thread-d",
            "mb-in",
            "2026-01-07T10:00:00Z",
            "V1 subject",
            false,
            "body d1",
            vec![Tag::system("INBOX", "Inbox")],
        );
        let thread_d = storage.get_thread("acc", "thread-d").expect("thread d");
        let v1 = StoredThreadSummary::from_thread(&thread_d).expect("v1");
        storage
            .upsert_thread_summary_json("acc", "thread-d", &serde_json::to_string(&v1).unwrap())
            .expect("store v1");

        // Thread e: moved to archive (moved_to overlay replaces folder tag).
        seed(
            8,
            "m-e1",
            "thread-e",
            "mb-in",
            "2026-01-08T10:00:00Z",
            "Moved",
            false,
            "body e1",
            vec![Tag::system("INBOX", "Inbox")],
        );
        storage
            .move_thread("acc", "thread-e", "ARCHIVE")
            .expect("move");

        let request = ListThreadsRequest {
            folder: "all".to_string(),
            ..ListThreadsRequest::default()
        };
        let listed = storage
            .list_threads_for_account("acc", &request, 50, None)
            .expect("list");
        assert_eq!(listed.threads.len(), 5, "threads: {:?}", listed.threads);
        let stored: Vec<(String, Option<String>)> = listed
            .threads
            .iter()
            .map(|thread| {
                (
                    thread.id.clone(),
                    storage
                        .get_stored_summary_json("acc", &thread.id)
                        .expect("stored"),
                )
            })
            .collect();
        let conn = storage.lock().expect("lock");
        for (thread, (_, stored_json)) in listed.threads.iter().zip(&stored) {
            let legacy =
                Storage::summary_for_legacy(&conn, "acc", &thread.id, stored_json.as_deref())
                    .expect("legacy");
            assert_eq!(
                thread.summary, legacy,
                "fast summary differs from full assembly for {}",
                thread.id
            );
        }
    }

    #[test]
    fn search_page_pushes_folder_label_and_paging_into_sql() {
        use crate::records::AccountRecord;
        use mail_core::{Mailbox, Participant, Tag};
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc", "me@example.com", "imap"))
            .expect("account");
        let mut inbox = Mailbox::new("mb-in", "acc", "INBOX", 1);
        inbox.special_use = Some("\\Inbox".to_string());
        storage.upsert_mailbox(&inbox).expect("inbox");
        let mut sent = Mailbox::new("mb-sent", "acc", "Sent", 1);
        sent.special_use = Some("\\Sent".to_string());
        storage.upsert_mailbox(&sent).expect("sent");
        // thread-1 has the zebra subject in Sent and an unlabeled INBOX
        // message; thread-2 has zebra + INBOX + label; thread-3 only INBOX.
        for (uid, id, thread, mailbox, subject, received) in [
            (
                1u64,
                "m1",
                "thread-1",
                "mb-sent",
                "zebra sent",
                "2026-01-03T00:00:00Z",
            ),
            (
                2,
                "m2",
                "thread-1",
                "mb-in",
                "reply",
                "2026-01-02T00:00:00Z",
            ),
            (
                3,
                "m3",
                "thread-2",
                "mb-in",
                "zebra inbox",
                "2026-01-04T00:00:00Z",
            ),
            (
                4,
                "m4",
                "thread-3",
                "mb-in",
                "other",
                "2026-01-05T00:00:00Z",
            ),
        ] {
            let parsed = ParsedMessage {
                id: id.to_string(),
                title: "Sender".to_string(),
                subject: subject.to_string(),
                tags: vec![if mailbox == "mb-sent" {
                    Tag::system("SENT", "Sent")
                } else {
                    Tag::system("INBOX", "Inbox")
                }],
                sender: Participant::new("Sender", "s@example.com"),
                to: vec![Participant::from_email("me@example.com")],
                received_on: received.to_string(),
                unread: true,
                body: "body".to_string(),
                ..ParsedMessage::default()
            };
            storage
                .upsert_parsed_message("acc", mailbox, thread, uid, &parsed)
                .expect("seed");
        }
        storage
            .set_thread_label("acc", "thread-2", "LabelZebra", true)
            .expect("label");
        // Clause matches only the Sent message of thread-1; folder=inbox
        // must still see thread-1 (thread-level scope), and label filter
        // must keep only thread-2.
        let clause = "lower(coalesce(m.subject, '')) LIKE '%zebra%'";
        let all = storage
            .search_threads_page("acc", &[], clause, &[], "inbox", None, 1, 0)
            .expect("page1");
        assert_eq!(all.threads.len(), 1);
        assert_eq!(all.threads[0].id, "thread-2");
        assert!(all.next_page_token.is_some());
        let page2 = storage
            .search_threads_page("acc", &[], clause, &[], "inbox", None, 1, 1)
            .expect("page2");
        assert_eq!(page2.threads.len(), 1);
        assert_eq!(page2.threads[0].id, "thread-1");
        assert!(page2.next_page_token.is_none());
        let labeled = storage
            .search_threads_page(
                "acc",
                &[],
                clause,
                &[],
                "inbox",
                Some(&["LabelZebra".to_string()]),
                50,
                0,
            )
            .expect("labeled");
        assert_eq!(
            labeled
                .threads
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec!["thread-2"]
        );
    }

    #[test]
    fn unified_inbox_keyset_pages_deep_without_cap_and_is_stable() {
        use crate::records::AccountRecord;
        use mail_core::{Mailbox, Participant, Tag};
        let storage = Storage::open_in_memory().expect("open");
        for (ai, account) in ["acc-1", "acc-2"].iter().enumerate() {
            storage
                .upsert_account(&AccountRecord::new(
                    *account,
                    format!("u{ai}@example.com"),
                    "imap",
                ))
                .expect("account");
            let mut inbox = Mailbox::new(format!("{account}-in"), *account, "INBOX", 1);
            inbox.special_use = Some("\\Inbox".to_string());
            storage.upsert_mailbox(&inbox).expect("inbox");
            for i in 0..5u64 {
                let parsed = ParsedMessage {
                    id: format!("{account}-m{i}"),
                    title: "Sender".to_string(),
                    subject: format!("s{i}"),
                    tags: vec![Tag::system("INBOX", "Inbox")],
                    sender: Participant::new("Sender", "s@example.com"),
                    to: vec![Participant::from_email("me@example.com")],
                    received_on: crate::format_iso8601_utc(
                        1_767_225_600 + (ai as i64) * 100 + i as i64,
                    ),
                    unread: true,
                    body: "body".to_string(),
                    ..ParsedMessage::default()
                };
                storage
                    .upsert_parsed_message(
                        account,
                        &format!("{account}-in"),
                        &format!("{account}-t{i}"),
                        i + 1,
                        &parsed,
                    )
                    .expect("seed");
            }
        }
        let account_ids = vec!["acc-1".to_string(), "acc-2".to_string()];
        let mut seen = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0;
        loop {
            let page = storage
                .list_unified_inbox_page(&account_ids, 2, cursor.as_deref())
                .expect("page");
            pages += 1;
            if page.rows.is_empty() {
                break;
            }
            for (connection, thread) in &page.rows {
                seen.push((connection.clone(), thread.id.clone()));
            }
            cursor = page.next_page_token;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(pages, 5, "10 rows at page size 2 = 5 pages");
        let unique: std::collections::HashSet<_> = seen.iter().cloned().collect();
        assert_eq!(unique.len(), 10);
        assert_eq!(seen.len(), 10);
        // Invalid opaque cursor is rejected cleanly.
        assert!(matches!(
            storage.list_unified_inbox_page(&account_ids, 2, Some("not-a-cursor")),
            Err(StorageError::InvalidInput(_))
        ));
    }

    #[test]
    fn blob_codec_round_trips_and_passes_legacy_plain_through() {
        // Small payloads stay plain.
        assert_eq!(encode_blob(b"tiny"), b"tiny".to_vec());
        assert_eq!(decode_blob(b"tiny"), b"tiny".to_vec());
        // Compressible payloads round-trip through the magic format.
        let text = "quarterly zebra invoice ".repeat(400);
        let encoded = encode_blob(text.as_bytes());
        assert!(encoded.starts_with(BLOB_MAGIC), "expected compressed");
        assert!(encoded.len() < text.len() / 4);
        assert_eq!(decode_blob(&encoded), text.as_bytes());
        // Incompressible payloads stay plain (no magic) and read back.
        let mut state = 0x1234_5678u64;
        let random: Vec<u8> = (0..4096)
            .map(|_| {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                (state >> 33) as u8
            })
            .collect();
        let encoded = encode_blob(&random);
        assert!(!encoded.starts_with(BLOB_MAGIC));
        assert_eq!(decode_blob(&encoded), random);
        // Legacy plain payload that happens to start with the magic
        // bytes but is not a valid zlib stream passes through intact.
        let mut fake = BLOB_MAGIC.to_vec();
        fake.extend_from_slice(b"not a zlib stream at all, just text");
        assert_eq!(decode_blob(&fake), fake);
        // Oversized payloads are never compressed.
        let huge = vec![b'a'; MAX_COMPRESS_BYTES + 1];
        assert_eq!(encode_blob(&huge), huge);
        // Text helper: compressed payloads decode, plain TEXT passes through.
        assert_eq!(decode_text(encode_blob(text.as_bytes())), text);
        assert_eq!(decode_text(text.as_bytes().to_vec()), text);
    }

    #[test]
    fn strip_parsed_json_blob_dupes_only_clears_exact_matches() {
        let json =
            r#"{"processedHtml":"<p>hi</p>","decodedBody":"hi","body":"<p>hi</p>","subject":"s"}"#;
        let stripped =
            strip_parsed_json_blob_dupes(json, Some("<p>hi</p>"), Some("hi")).expect("stripped");
        let value: serde_json::Value = serde_json::from_str(&stripped).expect("json");
        assert_eq!(value["processedHtml"], "");
        assert_eq!(value["decodedBody"], serde_json::Value::Null);
        // body is never stripped (read-back cannot reconstruct it).
        assert_eq!(value["body"], "<p>hi</p>");
        assert_eq!(value["subject"], "s");
        // Non-matching blob values leave the payload untouched.
        assert!(strip_parsed_json_blob_dupes(json, Some("<p>other</p>"), Some("hi")).is_some());
        assert!(strip_parsed_json_blob_dupes(json, Some("<p>other</p>"), Some("nope")).is_none());
        assert!(strip_parsed_json_blob_dupes("not json", Some("x"), Some("y")).is_none());
        assert!(strip_parsed_json_blob_dupes(json, None, None).is_none());
    }

    /// Seeds one legacy-format message directly in SQL: plain raw MIME,
    /// plain blob text, and a parsed_json envelope carrying duplicated
    /// bodies — exactly what pre-compression builds wrote.
    fn seed_legacy_message(storage: &Storage) -> (Vec<u8>, String, String) {
        use crate::records::AccountRecord;
        use mail_core::{Mailbox, Participant};
        storage
            .upsert_account(&AccountRecord::new("acc", "me@example.com", "imap"))
            .expect("account");
        let mut inbox = Mailbox::new("mb-in", "acc", "INBOX", 1);
        inbox.special_use = Some("\\Inbox".to_string());
        storage.upsert_mailbox(&inbox).expect("inbox");
        let text = "quarterly zebra invoice ".repeat(300);
        let html = format!("<p>{text}</p>");
        let raw =
            format!("From: Sender <s@example.com>\r\nSubject: Legacy\r\n\r\n{text}").into_bytes();
        let parsed = ParsedMessage {
            id: "m-legacy".to_string(),
            title: "Sender".to_string(),
            subject: "Legacy".to_string(),
            sender: Participant::new("Sender", "s@example.com"),
            to: vec![Participant::from_email("me@example.com")],
            received_on: "2026-01-01T10:00:00Z".to_string(),
            unread: true,
            body: html.clone(),
            processed_html: html.clone(),
            decoded_body: Some(text.clone()),
            ..ParsedMessage::default()
        };
        let parsed_json = serde_json::to_string(&parsed).expect("json");
        {
            let conn = storage.lock().expect("lock");
            conn.execute(
                "INSERT INTO messages(id, account_id, mailbox_id, uid, thread_id, subject, \
                 sender_name, sender_email, received_at, unread, body_text, parsed_json) \
                 VALUES ('m-legacy', 'acc', 'mb-in', 1, 't-legacy', 'Legacy', 'Sender', \
                 's@example.com', '2026-01-01T10:00:00Z', 1, ?1, ?2)",
                params![text, parsed_json],
            )
            .expect("legacy message");
            conn.execute(
                "INSERT INTO message_blobs(message_id, raw_mime, processed_html, body_text) \
                 VALUES ('m-legacy', ?1, ?2, ?3)",
                params![raw, html, text],
            )
            .expect("legacy blob");
        }
        (raw, html, text)
    }

    #[test]
    fn legacy_rows_read_identically_before_and_after_blob_migration() {
        let storage = Storage::open_in_memory().expect("open");
        let (raw, html, text) = seed_legacy_message(&storage);

        // Old-format reads: get_blob and get_thread see plain values.
        let blob = storage.get_blob("m-legacy").expect("blob").expect("row");
        assert_eq!(blob.raw_mime.as_deref(), Some(raw.as_slice()));
        assert_eq!(blob.processed_html.as_deref(), Some(html.as_str()));
        assert_eq!(blob.body_text.as_deref(), Some(text.as_str()));
        let before = storage.get_thread("acc", "t-legacy").expect("thread");
        let before_msg = &before.messages[0];
        assert_eq!(before_msg.processed_html, html);
        assert_eq!(before_msg.decoded_body.as_deref(), Some(text.as_str()));
        assert_eq!(before_msg.body, html);

        // Migrate in tiny chunks (exercises the persisted cursor).
        let mut chunks = 0;
        while !storage.migrate_blob_storage_chunk(1).expect("chunk") {
            chunks += 1;
            assert!(chunks < 10, "migration must terminate");
        }

        // Stored bytes are now compressed / deduped…
        let conn = storage.lock().expect("lock");
        let stored_raw: Vec<u8> = conn
            .query_row(
                "SELECT raw_mime FROM message_blobs WHERE message_id = 'm-legacy'",
                [],
                |row| row.get(0),
            )
            .expect("stored raw");
        assert!(stored_raw.starts_with(BLOB_MAGIC));
        assert!(stored_raw.len() < raw.len() / 4);
        let stored_parsed: String = conn
            .query_row(
                "SELECT parsed_json FROM messages WHERE id = 'm-legacy'",
                [],
                |row| row.get(0),
            )
            .expect("stored parsed");
        let value: serde_json::Value = serde_json::from_str(&stored_parsed).expect("json");
        assert_eq!(value["processedHtml"], "");
        assert_eq!(value["decodedBody"], serde_json::Value::Null);
        drop(conn);

        // …and every read is byte-identical to the legacy read.
        let blob = storage.get_blob("m-legacy").expect("blob").expect("row");
        assert_eq!(blob.raw_mime.as_deref(), Some(raw.as_slice()));
        assert_eq!(blob.processed_html.as_deref(), Some(html.as_str()));
        assert_eq!(blob.body_text.as_deref(), Some(text.as_str()));
        let after = storage.get_thread("acc", "t-legacy").expect("thread");
        assert_eq!(after.messages, before.messages);
        // Migration is idempotently done.
        assert!(storage.migrate_blob_storage_chunk(10).expect("done"));
    }

    #[test]
    fn ingest_batch_stores_compressed_blobs_and_deduped_envelope() {
        use crate::records::{AccountRecord, IngestMessage, MessageRecord};
        use mail_core::{Mailbox, Participant};
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc", "me@example.com", "imap"))
            .expect("account");
        let mut inbox = Mailbox::new("mb-in", "acc", "INBOX", 1);
        inbox.special_use = Some("\\Inbox".to_string());
        storage.upsert_mailbox(&inbox).expect("inbox");

        let text = "harbor lantern vector meadow ".repeat(600);
        let html = format!("<p>{text}</p>");
        let raw = format!("From: S <s@example.com>\r\n\r\n{text}\r\n{html}").into_bytes();
        let parsed = ParsedMessage {
            id: "m-new".to_string(),
            title: "Sender".to_string(),
            subject: "New".to_string(),
            sender: Participant::new("Sender", "s@example.com"),
            to: vec![Participant::from_email("me@example.com")],
            received_on: "2026-01-02T10:00:00Z".to_string(),
            unread: true,
            body: html.clone(),
            processed_html: html.clone(),
            decoded_body: Some(text.clone()),
            ..ParsedMessage::default()
        };
        let record =
            MessageRecord::from_parsed("acc", "mb-in", "t-new", 7, &parsed).expect("record");
        storage
            .ingest_batch(&[IngestMessage {
                record,
                raw_mime: Some(raw.clone()),
                processed_html: Some(html.clone()),
                body_text: Some(text.clone()),
                queue_new_mail: false,
            }])
            .expect("ingest");

        let conn = storage.lock().expect("lock");
        let stored_raw: Vec<u8> = conn
            .query_row(
                "SELECT raw_mime FROM message_blobs WHERE message_id = 'm-new'",
                [],
                |row| row.get(0),
            )
            .expect("stored raw");
        assert!(stored_raw.starts_with(BLOB_MAGIC));
        let stored_parsed: String = conn
            .query_row(
                "SELECT parsed_json FROM messages WHERE id = 'm-new'",
                [],
                |row| row.get(0),
            )
            .expect("stored parsed");
        let value: serde_json::Value = serde_json::from_str(&stored_parsed).expect("json");
        assert_eq!(value["processedHtml"], "");
        assert_eq!(value["decodedBody"], serde_json::Value::Null);
        assert_eq!(value["body"], html);
        drop(conn);

        // Reads reconstruct the exact ingest-time bodies.
        let blob = storage.get_blob("m-new").expect("blob").expect("row");
        assert_eq!(blob.raw_mime.as_deref(), Some(raw.as_slice()));
        assert_eq!(blob.body_text.as_deref(), Some(text.as_str()));
        let thread = storage.get_thread("acc", "t-new").expect("thread");
        let msg = &thread.messages[0];
        assert_eq!(msg.processed_html, html);
        assert_eq!(msg.decoded_body.as_deref(), Some(text.as_str()));
        assert_eq!(msg.body, html);
    }

    #[test]
    fn count_by_folder_matches_per_folder_counts() {
        use crate::records::AccountRecord;
        use mail_core::{Mailbox, Participant};
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc", "me@example.com", "imap"))
            .expect("account");
        for (id, name, special) in [
            ("mb-in", "INBOX", Some("\\Inbox")),
            ("mb-sent", "Sent", Some("\\Sent")),
            ("mb-arch", "Archive", Some("\\Archive")),
            ("mb-spam", "Junk", Some("\\Junk")),
            ("mb-trash", "Trash", Some("\\Trash")),
            ("mb-drafts", "Drafts", Some("\\Drafts")),
        ] {
            let mut mb = Mailbox::new(id, "acc", name, 1);
            mb.special_use = special.map(str::to_string);
            storage.upsert_mailbox(&mb).expect("mailbox");
        }
        let seed = |uid: u64,
                    id: &str,
                    thread: &str,
                    mailbox: &str,
                    unread: bool,
                    draft: bool,
                    flagged: bool| {
            let parsed = ParsedMessage {
                id: id.to_string(),
                title: "S".to_string(),
                subject: id.to_string(),
                sender: Participant::new("S", "s@example.com"),
                to: vec![Participant::from_email("me@example.com")],
                received_on: "2026-01-01T10:00:00Z".to_string(),
                unread,
                is_draft: Some(draft),
                ..ParsedMessage::default()
            };
            let mut record =
                MessageRecord::from_parsed("acc", mailbox, thread, uid, &parsed).expect("record");
            record.flagged = flagged;
            storage.upsert_message(&record).expect("message");
        };
        seed(1, "m1", "t-inbox-unread", "mb-in", true, false, false);
        seed(2, "m2", "t-inbox-unread-2", "mb-in", true, false, false);
        seed(3, "m3", "t-inbox-read", "mb-in", false, false, false);
        seed(4, "m4", "t-sent", "mb-sent", true, false, false);
        seed(5, "m5", "t-draft", "mb-drafts", false, true, false);
        seed(6, "m6", "t-arch", "mb-arch", true, false, false);
        seed(7, "m7", "t-spam", "mb-spam", true, false, false);
        seed(8, "m8", "t-trash", "mb-trash", true, false, false);
        seed(9, "m9", "t-starred", "mb-in", true, false, true);
        seed(10, "m10", "t-arch-read", "mb-arch", false, false, false);
        // Same thread, second unread message: DISTINCT thread counting.
        seed(11, "m11", "t-inbox-unread", "mb-in", true, false, false);
        // Starred mail in Trash is not listed under Starred.
        seed(13, "m13", "t-starred-trash", "mb-trash", true, false, true);
        // Snoozed unread inbox thread: excluded from every badge.
        seed(12, "m12", "t-snoozed", "mb-in", true, false, false);
        {
            let conn = storage.lock().expect("lock");
            conn.execute(
                "INSERT INTO snoozed_threads(account_id, thread_id, wake_at) \
                 VALUES ('acc', 't-snoozed', '2999-01-01T00:00:00Z')",
                [],
            )
            .expect("snooze");
        }

        let expected: Vec<(String, u64)> = vec![
            ("inbox".into(), 3),
            ("sent".into(), 1),
            ("draft".into(), 1),
            ("trash".into(), 0),
            ("archive".into(), 1),
            ("spam".into(), 1),
            ("starred".into(), 1),
        ];
        assert_eq!(storage.count_by_folder("acc").expect("counts"), expected);

        // Parity against the per-folder counter for every badge folder.
        let conn = storage.lock().expect("lock");
        for (folder, want) in &expected {
            if folder == "trash" {
                continue;
            }
            let via_single =
                Storage::count_in_folder(&conn, "acc", folder, folder != "draft").expect("single");
            assert_eq!(via_single, *want, "folder {folder}");
        }
    }
}
