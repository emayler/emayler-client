//! Typed Tauri IPC surface for OpenMayl.
//!
//! The frontend's tRPC-shaped client (packages/contract `tauriLink`) invokes a single
//! command, `trpc_invoke`, with `(path, input)`. This module routes each procedure path
//! to a typed handler that deserializes input, calls the engine, and serializes output —
//! mirroring the upstream tRPC procedure surface (see docs/DATA_CONTRACTS.md).
//!
//! Rules (docs/SECURITY_MODEL.md): every input is deserialized into a typed struct first
//! (no raw JSON reaches SQL), handlers are thin (engine calls only), and anything not yet
//! wired returns an explicit `NotReady` error — never a fake success.

use std::sync::Arc;
use std::time::Duration;

use mail_core::{ListThreadsRequest, ListThreadsResponse, ThreadResponse};
use mail_security::secrets::SecretStore;
use mail_storage::Storage;
use mail_sync::SyncManager;

/// Errors mapped to tRPC-shaped payloads the link understands.
#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("unknown procedure: {0}")]
    UnknownProcedure(String),
    #[error("invalid input for {procedure}: {message}")]
    InvalidInput { procedure: String, message: String },
    #[error("engine not ready for {procedure} yet (feature in development)")]
    NotReady { procedure: String },
    #[error("engine error in {procedure}: {message}")]
    Engine { procedure: String, message: String },
}

impl serde::Serialize for IpcError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(3))?;
        let (code, message) = match self {
            IpcError::UnknownProcedure(p) => ("NOT_FOUND", format!("unknown procedure: {p}")),
            IpcError::InvalidInput { procedure, message } => (
                "BAD_REQUEST",
                format!("invalid input for {procedure}: {message}"),
            ),
            IpcError::NotReady { procedure } => (
                "NOT_IMPLEMENTED",
                format!("{procedure} is not wired to the engine yet (in development)"),
            ),
            IpcError::Engine { procedure, message } => (
                "INTERNAL_SERVER_ERROR",
                format!("engine error in {procedure}: {message}"),
            ),
        };
        map.serialize_entry("code", code)?;
        map.serialize_entry("message", &message)?;
        map.end()
    }
}

/// Validates candidate IMAP credentials before they are stored: a real
/// IMAP connect + login in production, a synthetic fake in tests (unit
/// tests must never touch a real mailbox). Arguments are
/// (host, port, security, username, password); the password is held only
/// for the duration of the login attempt and never logged.
pub type ImapLoginValidator = Arc<
    dyn Fn(
            String,
            u16,
            String,
            String,
            String,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>>
        + Send
        + Sync,
>;

/// Maps a wire security string to the protocol TLS mode (shared by the
/// create-path login validation and `connections.imap.test`).
fn imap_tls_mode(security: &str) -> mail_protocol::imap::TlsMode {
    match security {
        "starttls" => mail_protocol::imap::TlsMode::StartTls,
        #[cfg(feature = "dev-greenmail")]
        "plain" => {
            tracing::warn!("plaintext IMAP allowed via dev feature");
            mail_protocol::imap::TlsMode::PlainAllowedForTests
        }
        _ => mail_protocol::imap::TlsMode::Tls,
    }
}

/// Bound for the create-path IMAP login validation. The create unit
/// holds the create lock, so a server that accepts TCP but then stalls
/// the greeting or LOGIN must not wedge every subsequent create until
/// an app restart.
const IMAP_LOGIN_VALIDATION_TIMEOUT: Duration = Duration::from_secs(20);

/// Real IMAP connect + login bounded by `timeout` (a parameter so the
/// stall path is testable quickly). Error text is bounded and
/// redacted; the timeout message carries no secret or host detail.
pub(crate) async fn validate_imap_login(
    host: &str,
    port: u16,
    security: &str,
    username: &str,
    password: String,
    timeout: Duration,
) -> Result<(), String> {
    let secret = mail_protocol::imap::AuthSecret::Password(password);
    let connect = mail_protocol::imap::ImapConnection::connect(
        host,
        port,
        imap_tls_mode(security),
        username,
        &secret,
    );
    match tokio::time::timeout(timeout, connect).await {
        Ok(result) => result
            .map(|_| ())
            .map_err(|e| redact_transport(&e.to_string())),
        Err(_) => Err(format!(
            "the IMAP server did not complete the login within {} seconds",
            timeout.as_secs()
        )),
    }
}

/// Production `ImapLoginValidator`: real IMAP connect + login with the
/// candidate credential, bounded by `IMAP_LOGIN_VALIDATION_TIMEOUT`;
/// error text is bounded and redacted.
pub fn real_imap_login_validator() -> ImapLoginValidator {
    Arc::new(|host, port, security, username, password| {
        Box::pin(async move {
            validate_imap_login(
                &host,
                port,
                &security,
                &username,
                password,
                IMAP_LOGIN_VALIDATION_TIMEOUT,
            )
            .await
        })
    })
}

/// Application state: the engine handles.
pub struct AppState {
    pub storage: Arc<Storage>,
    pub sync: Arc<SyncManager>,
    pub secrets: Arc<dyn SecretStore>,
    /// Pre-write IMAP login validation for `connections.imap.create`.
    pub imap_validator: ImapLoginValidator,
    /// Serializes `connections.imap.create` end to end (login, credential
    /// write, settings persist, rollback) so concurrent creates can never
    /// interleave into a mismatched (settings, password) pairing.
    pub create_lock: tokio::sync::Mutex<()>,
}

impl AppState {
    /// Resolve the "active connection" the upstream tRPC context provided.
    /// v1: the default account, else the first account.
    pub(crate) fn active_account(&self) -> Result<String, IpcError> {
        resolve_active_account(&self.storage)
    }
}

fn resolve_active_account(storage: &Storage) -> Result<String, IpcError> {
    let accounts = storage
        .list_accounts()
        .map_err(|e| engine("connections.getDefault", e))?;
    let default = accounts
        .iter()
        .find(|a| a.is_default)
        .or_else(|| accounts.first());
    default
        .map(|a| a.id.clone())
        .ok_or_else(|| IpcError::Engine {
            procedure: "connections.getDefault".into(),
            message: "no accounts configured; complete onboarding first".into(),
        })
}

fn engine<E: std::fmt::Display>(procedure: &str, e: E) -> IpcError {
    IpcError::Engine {
        procedure: procedure.into(),
        message: e.to_string(),
    }
}

fn invalid<E: std::fmt::Display>(procedure: &str, e: E) -> IpcError {
    IpcError::InvalidInput {
        procedure: procedure.into(),
        message: e.to_string(),
    }
}

/// Cheap unique id without pulling a uuid dependency (nanos + a process-local counter).
fn unique_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}{seq:x}")
}

/// Upstream defaultUserSettings (packages/contract/src/shared/schemas.ts),
/// mirrored byte-for-byte as JSON so settings.get parity holds before the
/// user saves anything.
fn default_user_settings() -> serde_json::Value {
    serde_json::json!({
        "language": "en",
        "timezone": "auto",
        "dynamicContent": false,
        "externalImages": false,
        "customPrompt": "",
        "trustedSenders": [],
        "isOnboarded": false,
        "colorTheme": "system",
        "emaylSignature": false,
        "autoRead": true,
        "defaultEmailAlias": "",
        "categories": [
            { "id": "Important",  "name": "Important",  "searchValue": "is:important NOT is:sent NOT is:draft", "order": 0, "icon": "Lightning", "isDefault": false },
            { "id": "All Mail",   "name": "All Mail",   "searchValue": "NOT is:draft (is:inbox OR (is:sent AND to:me))", "order": 1, "icon": "Mail", "isDefault": true },
            { "id": "Personal",   "name": "Personal",   "searchValue": "is:personal NOT is:sent NOT is:draft", "order": 2, "icon": "User", "isDefault": false },
            { "id": "Promotions", "name": "Promotions", "searchValue": "is:promotions NOT is:sent NOT is:draft", "order": 3, "icon": "Tag", "isDefault": false },
            { "id": "Updates",    "name": "Updates",    "searchValue": "is:updates NOT is:sent NOT is:draft", "order": 4, "icon": "Bell", "isDefault": false },
            { "id": "Unread",     "name": "Unread",      "searchValue": "is:unread NOT is:sent NOT is:draft", "order": 5, "icon": "ScanEye", "isDefault": false }
        ],
        "imageCompression": "medium",
        "animations": true,
        "sidebarOpacity": 50,
        "newMailNotifications": "all",
        "ai": { "disabled": true }
    })
}

/// Shared connection-input validation (upstream settingsSchema parity):
/// used by both imap.create and imap.test so the test button rejects the
/// same malformed input the create path would, with the same messages.
/// Returns the normalized (trimmed, lowercased) email.
fn validate_connection_inputs(
    procedure: &str,
    email_raw: &str,
    password: Option<&str>,
    servers: &[(&str, &str, u16, &str, &str)],
) -> Result<String, IpcError> {
    let email = email_raw.trim().to_lowercase();
    if !email.contains('@') || email.len() > 320 {
        return Err(IpcError::InvalidInput {
            procedure: procedure.into(),
            message: "invalid email".into(),
        });
    }
    if password.is_some_and(|p| p.is_empty() || p.len() > 1024) {
        return Err(IpcError::InvalidInput {
            procedure: procedure.into(),
            message: "invalid password".into(),
        });
    }
    for &(label, host, port, security, username) in servers {
        let host = host.trim().to_lowercase();
        if host.len() < 3
            || host.len() > 253
            || !host
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
        {
            return Err(IpcError::InvalidInput {
                procedure: procedure.into(),
                message: format!("invalid {label} host"),
            });
        }
        if port == 25 {
            return Err(IpcError::InvalidInput {
                procedure: procedure.into(),
                message: "port 25 is not supported; use 465 or 587 for SMTP".into(),
            });
        }
        let security_ok = security == "tls"
            || security == "starttls"
            || (cfg!(feature = "dev-greenmail") && security == "plain");
        if !security_ok {
            return Err(IpcError::InvalidInput {
                procedure: procedure.into(),
                message: format!("invalid {label} security"),
            });
        }
        if username.is_empty() || username.len() > 320 {
            return Err(IpcError::InvalidInput {
                procedure: procedure.into(),
                message: format!("invalid {label} username"),
            });
        }
    }
    Ok(email)
}

/// Bounds error text from transport layers and strips anything that looks
/// like embedded credentials (docs/SECURITY_MODEL.md T11).
fn redact_transport(message: &str) -> String {
    let mut bounded: String = message.chars().take(300).collect();
    if message.chars().count() > 300 {
        bounded.push('…');
    }
    if bounded.to_lowercase().contains("password") {
        bounded = bounded
            .split_whitespace()
            .map(|word| {
                if word.to_lowercase().contains("password") {
                    "[redacted]"
                } else {
                    word
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    bounded
}

/// Wire projection for one account, exactly the mock/contract connection
/// shape: {id, email, name, picture, createdAt, providerId}. Name and
/// picture are explicit JSON nulls upstream (never omitted), and createdAt
/// comes from the stored account row (filled on upsert).
fn connection_wire(account: &mail_storage::AccountRecord) -> serde_json::Value {
    serde_json::json!({
        "id": account.id,
        "email": account.email,
        "name": account.name,
        "picture": null,
        "createdAt": if account.created_at.is_empty() {
            "1970-01-01T00:00:00.000Z".to_string()
        } else {
            account.created_at.clone()
        },
        "providerId": account.provider_id,
    })
}

/// Connection projection inside mail.listUnifiedInbox: upstream omits
/// createdAt there ({id, email, name, picture, providerId}).
fn connection_wire_unified(account: &mail_storage::AccountRecord) -> serde_json::Value {
    serde_json::json!({
        "id": account.id,
        "email": account.email,
        "name": account.name,
        "picture": null,
        "providerId": account.provider_id,
    })
}

/// Wire shape for one persisted label, matching the labels.list item
/// shape in the mock contract: {id, name, color{...}, type}. A label
/// stored without a color still renders its chip with empty color
/// strings, exactly like the mock mailbox-derived labels.
fn label_wire(label: &mail_storage::LabelRecord) -> serde_json::Value {
    let color = match &label.color {
        Some(color) => serde_json::json!({
            "backgroundColor": color.background_color,
            "textColor": color.text_color,
        }),
        None => serde_json::json!({ "backgroundColor": "", "textColor": "" }),
    };
    serde_json::json!({
        "id": label.id,
        "name": label.name,
        "color": color,
        "type": label.r#type,
    })
}

/// Wire shape for one persisted note, matching the mock contract and
/// the frontend Note type exactly: {id, userId, threadId, content,
/// color, isPinned, order, createdAt, updatedAt}. The account id rides
/// as userId, as it does upstream (the session user owned the note).
fn note_wire(note: &mail_storage::NoteRecord) -> serde_json::Value {
    serde_json::json!({
        "id": note.id,
        "userId": note.account_id,
        "threadId": note.thread_id,
        "content": note.content,
        "color": note.color,
        "isPinned": note.is_pinned,
        "order": note.sort_order,
        "createdAt": note.created_at,
        "updatedAt": note.updated_at,
    })
}

/// Wire shape for one persisted template, matching the mock contract:
/// {id, userId, name, subject, body, to, cc, bcc, createdAt, updatedAt}
/// with unset subject/body/recipients as explicit JSON nulls.
fn template_wire(template: &mail_storage::TemplateRecord) -> serde_json::Value {
    serde_json::json!({
        "id": template.id,
        "userId": template.account_id,
        "name": template.name,
        "subject": template.subject,
        "body": template.body,
        "to": template.to,
        "cc": template.cc,
        "bcc": template.bcc,
        "createdAt": template.created_at,
        "updatedAt": template.updated_at,
    })
}

/// Normalizes a thread-id input that may be a single string or an array
/// (modifyLabels takes {threadId} as string[] upstream and the UI sends
/// the array form). The upstream "thread:" queue prefix is stripped,
/// mirroring the IMAP driver's normalizeIds.
fn thread_ids_from(value: &serde_json::Value, procedure: &str) -> Result<Vec<String>, IpcError> {
    let raw: Vec<String> = match value {
        serde_json::Value::String(single) => vec![single.clone()],
        serde_json::Value::Array(list) => {
            let mut out = Vec::with_capacity(list.len());
            for item in list {
                match item.as_str() {
                    Some(text) => out.push(text.to_string()),
                    None => {
                        return Err(IpcError::InvalidInput {
                            procedure: procedure.to_string(),
                            message: "thread ids must be strings".to_string(),
                        })
                    }
                }
            }
            out
        }
        _ => {
            return Err(IpcError::InvalidInput {
                procedure: procedure.to_string(),
                message: "expected a thread id string or array of strings".to_string(),
            })
        }
    };
    Ok(raw
        .into_iter()
        .map(|id| id.strip_prefix("thread:").unwrap_or(&id).to_string())
        .filter(|id| !id.trim().is_empty())
        .collect())
}

fn split_addresses(value: &str) -> Vec<String> {
    // Split on commas that are not inside quotes or angle brackets, so a
    // display name like `"Doe, Jane" <jane@x>` stays one address.
    let mut parts: Vec<String> = Vec::new();
    let mut depth_angle: i32 = 0;
    let mut in_quote = false;
    let mut buf = String::new();
    for ch in value.chars() {
        match ch {
            '"' => in_quote = !in_quote,
            '<' if !in_quote => depth_angle += 1,
            '>' if !in_quote => depth_angle = (depth_angle - 1).max(0),
            _ => {}
        }
        if ch == ',' && !in_quote && depth_angle == 0 {
            parts.push(buf);
            buf = String::new();
        } else {
            buf.push(ch);
        }
    }
    parts.push(buf);
    parts
        .into_iter()
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

/// ParsedDraft projection (contract parsedDraftSchema / mock drafts.get):
/// flat {id, fromEmail?, threadId?, inReplyTo?, references?, to[], cc[],
/// bcc[], subject, content, attachments[{filename, mimeType, size, body,
/// headers}]}. The stored CreateDraftData payload is never exposed raw.
fn parsed_draft_wire(record: &mail_storage::DraftRecord) -> serde_json::Value {
    let payload = &record.payload;
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), serde_json::json!(record.id));
    if let Some(from_email) = &payload.from_email {
        obj.insert("fromEmail".into(), serde_json::json!(from_email));
    }
    if let Some(thread_id) = record
        .thread_id
        .clone()
        .or_else(|| payload.thread_id.clone())
    {
        obj.insert("threadId".into(), serde_json::json!(thread_id));
    }
    if let Some(in_reply_to) = &payload.in_reply_to {
        obj.insert("inReplyTo".into(), serde_json::json!(in_reply_to));
    }
    if let Some(references) = &payload.references {
        obj.insert("references".into(), serde_json::json!(references));
    }
    obj.insert("to".into(), serde_json::json!(split_addresses(&payload.to)));
    obj.insert(
        "cc".into(),
        serde_json::json!(payload
            .cc
            .as_deref()
            .map(split_addresses)
            .unwrap_or_default()),
    );
    obj.insert(
        "bcc".into(),
        serde_json::json!(payload
            .bcc
            .as_deref()
            .map(split_addresses)
            .unwrap_or_default()),
    );
    obj.insert("subject".into(), serde_json::json!(payload.subject));
    obj.insert("content".into(), serde_json::json!(payload.message));
    let attachments: Vec<serde_json::Value> = payload
        .attachments
        .as_ref()
        .map(|list| {
            list.iter()
                .map(|a| {
                    serde_json::json!({
                        "filename": a.name,
                        "mimeType": a.r#type,
                        "size": a.size,
                        "body": a.base64,
                        "headers": [],
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    obj.insert("attachments".into(), serde_json::json!(attachments));
    serde_json::Value::Object(obj)
}

/// Parses a comma-separated address string ("Name <a@b>, c@d") into
/// participants for MIME building.
fn participants_from_addresses(value: &str) -> Vec<mail_core::Participant> {
    split_addresses(value)
        .into_iter()
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                return None;
            }
            if let Some((name, email)) = part
                .strip_suffix('>')
                .and_then(|s| s.rsplit_once('<'))
                .map(|(name, email)| (name.trim().trim_matches('"'), email.trim()))
                .filter(|(_, email)| !email.is_empty())
            {
                Some(mail_core::Participant::new(name, email))
            } else {
                Some(mail_core::Participant::from_email(part))
            }
        })
        .collect()
}

/// ParsedDraft wire projection for a synced server draft message
/// (drafts.get fallback): the stored message becomes an editable
/// draft with the same shape local drafts use.
fn parsed_draft_wire_from_message(
    storage: &Storage,
    record: &mail_storage::MessageRecord,
) -> Result<serde_json::Value, String> {
    let blob = storage.get_blob(&record.id).ok().flatten();
    let parsed = record
        .to_parsed_message(blob.as_ref())
        .map_err(|e| e.to_string())?;
    let emails_of = |list: &[mail_core::Participant]| -> Vec<String> {
        list.iter()
            .map(|p| p.email.clone())
            .filter(|email| !email.trim().is_empty())
            .collect()
    };
    let emails_opt = |list: &Option<Vec<mail_core::Participant>>| -> Vec<String> {
        list.as_ref().map(|l| emails_of(l)).unwrap_or_default()
    };
    let content = if !parsed.processed_html.is_empty() {
        parsed.processed_html.clone()
    } else if let Some(decoded) = &parsed.decoded_body {
        decoded.clone()
    } else {
        parsed.body.clone()
    };
    let attachments: Vec<serde_json::Value> = parsed
        .attachments
        .as_ref()
        .map(|list| {
            list.iter()
                .map(|a| {
                    serde_json::json!({
                        "filename": a.filename,
                        "mimeType": a.mime_type,
                        "size": a.size,
                        "body": a.body,
                        "headers": [],
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), serde_json::json!(record.id));
    if !parsed.sender.email.trim().is_empty() {
        obj.insert(
            "fromEmail".into(),
            serde_json::json!(parsed.sender.email.clone()),
        );
    }
    if let Some(thread_id) = parsed.thread_id.clone().or(Some(record.thread_id.clone())) {
        if !thread_id.trim().is_empty() {
            obj.insert("threadId".into(), serde_json::json!(thread_id));
        }
    }
    if let Some(in_reply_to) = &parsed.in_reply_to {
        obj.insert("inReplyTo".into(), serde_json::json!(in_reply_to));
    }
    if let Some(references) = &parsed.references {
        obj.insert("references".into(), serde_json::json!(references));
    }
    // Contract shape (ParsedDraft): address lists are arrays, never a
    // joined string — the client calls .map on them.
    obj.insert("to".into(), serde_json::json!(emails_of(&parsed.to)));
    obj.insert("cc".into(), serde_json::json!(emails_opt(&parsed.cc)));
    obj.insert("bcc".into(), serde_json::json!(emails_opt(&parsed.bcc)));
    obj.insert("subject".into(), serde_json::json!(parsed.subject));
    obj.insert("content".into(), serde_json::json!(content));
    obj.insert("attachments".into(), serde_json::json!(attachments));
    Ok(serde_json::Value::Object(obj))
}

/// Synthesizes a mail.listThreads row for a local-only draft from its
/// stored payload (native3: rows previously carried `summary: null`,
/// so a just-created draft rendered subject-less until its server
/// copy synced back — and its row id was the only link back to the
/// draft). `latest.id` IS the local draft id, which the Drafts row
/// also uses as the direct `drafts.get` fallback.
fn local_draft_thread_value(
    record: &mail_storage::DraftRecord,
    account_email: &str,
) -> serde_json::Value {
    let payload = &record.payload;
    let sender_email = payload
        .from_email
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| account_email.to_string());
    let opt = |value: &Option<String>| -> Option<Vec<mail_core::Participant>> {
        let parts = participants_from_addresses(value.as_deref().unwrap_or_default());
        if parts.is_empty() {
            None
        } else {
            Some(parts)
        }
    };
    let to = participants_from_addresses(&payload.to);
    let summary = mail_core::ThreadListSummary {
        latest: mail_core::ParsedMessage {
            id: record.id.clone(),
            title: sender_email.clone(),
            subject: payload.subject.clone(),
            sender: mail_core::Participant::from_email(sender_email),
            to: to.clone(),
            cc: opt(&payload.cc),
            bcc: opt(&payload.bcc),
            received_on: record.updated_at.clone(),
            thread_id: record
                .thread_id
                .clone()
                .or_else(|| payload.thread_id.clone()),
            message_id: record.server_message_id.clone(),
            is_draft: Some(true),
            ..Default::default()
        },
        labels: vec![],
        has_unread: false,
        total_replies: 0,
        has_draft: true,
        is_group_thread: to.len() > 1,
    };
    serde_json::json!({
        "id": record.thread_id.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| record.id.clone()),
        "historyId": null,
        "summary": serde_json::to_value(summary).unwrap_or(serde_json::Value::Null),
    })
}

/// Upper bound for the undo-send window (settings offer at most 20 s).
const MAX_SEND_DELAY_SECONDS: u64 = 60;
/// Furthest ahead a send can be scheduled.
const MAX_SCHEDULE_AHEAD_SECONDS: i64 = 366 * 24 * 3600;

/// `Date:` header for a freshly enqueued message: stamped now for an
/// immediate send, left empty for a scheduled one so the worker stamps the
/// real delivery time on the first attempt.
fn enqueue_date(scheduled: bool) -> Option<String> {
    (!scheduled).then(mail_protocol::mime::now_rfc5322_date)
}

/// Validates a scheduled send time and returns it in canonical UTC form. A
/// fractional second rounds UP, so the message can never go out early.
fn scheduled_send_time(raw: &str, now_secs: i64) -> Result<String, String> {
    let mut secs = mail_storage::parse_iso8601_seconds(raw)
        .map_err(|_| "scheduled time is not a valid timestamp".to_string())?;
    let fractional = raw
        .split_once('.')
        .map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).any(|c| c != '0'))
        .unwrap_or(false);
    if fractional {
        secs += 1;
    }
    if secs <= now_secs {
        return Err("scheduled time must be in the future".to_string());
    }
    if secs - now_secs > MAX_SCHEDULE_AHEAD_SECONDS {
        return Err("scheduled time is more than a year away".to_string());
    }
    Ok(mail_storage::format_iso8601_utc(secs))
}

/// Removes every copy of a draft: all linked local rows, the server copy (a
/// durable `deleteDraft` by the stable Message-ID, which expunges every copy the
/// server holds), and every synced mirror row of it in `messages`, right away,
/// so no card, row or badge lingers until the next Drafts-folder reconcile.
/// Shared by discard (`drafts.delete`, thread card, Drafts folder single and bulk
/// delete) and by a send that consumed the draft.
///
/// The mirror rows are only dropped once the removal is queued: if it could not
/// be queued the server copy stays, so the draft stays visible as the server
/// draft instead of disappearing from the UI while still on the server.
fn remove_draft_everywhere(
    state: &AppState,
    account: &str,
    draft_id: &str,
    path: &str,
) -> Result<(), IpcError> {
    let storage = &*state.storage;
    let family = storage
        .draft_family(account, draft_id)
        .map_err(|e| engine(path, e))?;
    for local_id in &family.local_draft_ids {
        storage
            .delete_draft(account, local_id)
            .map_err(|e| engine(path, e))?;
    }
    remove_draft_server_copy(state, account, draft_id, &family, path)
}

/// The non-local half of `remove_draft_everywhere`: queue the server-copy
/// removal and drop the synced mirror rows. Split out so a send can delete the
/// local rows inside its enqueue transaction and run this afterwards.
/// Local rows a send may consume at enqueue: the exact draft plus rows that
/// carry the same server Message-ID or restored snapshots naming it. The
/// `draft_restored_*` subject+recipient heuristic of `draft_family` is for discard only; here it could delete an
/// unrelated draft that shares a subject and recipient.
fn send_consumable_drafts(
    state: &AppState,
    account: &str,
    draft_id: &str,
    family: &mail_storage::DraftFamily,
) -> Vec<String> {
    let rfc_key = family
        .server_rfc_id
        .as_deref()
        .map(mail_storage::normalize_rfc_id)
        .filter(|k| !k.is_empty());
    family
        .local_draft_ids
        .iter()
        .filter(|id| {
            if id.as_str() == draft_id {
                return true;
            }
            let Some(row) = state.storage.get_draft(account, id).ok().flatten() else {
                return false;
            };
            // A restored snapshot that names this very draft (or its synced row).
            let names_it = id.starts_with("draft_restored_")
                && row.payload.id.as_deref().is_some_and(|own| {
                    own == draft_id || family.server_message_row_id.as_deref() == Some(own)
                });
            names_it
                || rfc_key.as_deref().is_some_and(|key| {
                    row.server_message_id
                        .as_deref()
                        .is_some_and(|own| mail_storage::normalize_rfc_id(own) == key)
                })
        })
        .cloned()
        .collect()
}

fn remove_draft_server_copy(
    state: &AppState,
    account: &str,
    draft_id: &str,
    family: &mail_storage::DraftFamily,
    path: &str,
) -> Result<(), IpcError> {
    let storage = &*state.storage;
    let Some(rfc_id) = family.server_rfc_id.clone() else {
        return Ok(());
    };
    let op = mail_sync::DeleteDraftOp {
        kind: mail_sync::DELETE_DRAFT_KIND.to_string(),
        account_id: account.to_string(),
        draft_id: Some(draft_id.to_string()),
        message_id: rfc_id.clone(),
        mailbox: storage
            .system_mailbox_for_label(account, "DRAFT")
            .unwrap_or_default(),
    };
    let queued = match serde_json::to_string(&op) {
        Ok(payload_json) => {
            let meta = mail_storage::EnqueueMeta {
                account_id: Some(account.to_string()),
                kind: Some(mail_sync::DELETE_DRAFT_KIND.to_string()),
                source_draft_id: Some(draft_id.to_string()),
                message_id: Some(rfc_id.clone()),
                ..mail_storage::EnqueueMeta::default()
            };
            storage.enqueue_with_meta(&payload_json, "", &meta).is_ok()
        }
        Err(_) => false,
    };
    if queued {
        storage
            .delete_draft_mirror_rows(account, &rfc_id)
            .map_err(|e| engine(path, e))?;
        // A mirror row the family resolved without a matching header value.
        storage
            .delete_messages(&family.server_message_row_ids)
            .map_err(|e| engine(path, e))?;
    }
    Ok(())
}

/// A local draft as a thread message: the thread view renders drafts from
/// `mail.get`, so a draft that exists only locally (just saved, or the upload is
/// still queued offline) must appear there at once instead of after the server
/// copy syncs back. `id` is the local draft id, which is also what
/// `drafts.forThread` / `drafts.get` resolve.
fn local_draft_thread_message(
    record: &mail_storage::DraftRecord,
    account_email: &str,
) -> mail_core::ParsedMessage {
    let payload = &record.payload;
    let sender_email = payload
        .from_email
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| account_email.to_string());
    let opt = |value: &Option<String>| -> Option<Vec<mail_core::Participant>> {
        let parts = participants_from_addresses(value.as_deref().unwrap_or_default());
        if parts.is_empty() {
            None
        } else {
            Some(parts)
        }
    };
    mail_core::ParsedMessage {
        id: record.id.clone(),
        connection_id: Some(record.account_id.clone()),
        title: sender_email.clone(),
        subject: payload.subject.clone(),
        sender: mail_core::Participant::from_email(sender_email),
        to: participants_from_addresses(&payload.to),
        cc: opt(&payload.cc),
        bcc: opt(&payload.bcc),
        received_on: record.updated_at.clone(),
        body: payload.message.clone(),
        processed_html: payload.message.clone(),
        decoded_body: Some(payload.message.clone()),
        in_reply_to: payload.in_reply_to.clone(),
        references: payload.references.clone(),
        message_id: record.server_message_id.clone(),
        thread_id: record
            .thread_id
            .clone()
            .or_else(|| payload.thread_id.clone()),
        is_draft: Some(true),
        is_emayl_suggestion: payload.is_emayl_suggestion,
        ..Default::default()
    }
}

/// Reconciles a thread's stored messages with the draft state so each draft
/// renders exactly once and instantly:
/// - a synced server draft whose removal is queued (discarded or sent) is hidden;
/// - a synced server draft paired with a local draft (same Message-ID, or the
///   local row IS that server row) is replaced by the local draft, which is
///   always the freshest copy and carries the body even before the upload lands;
/// - local drafts of the thread with no synced copy are added.
///
/// `latest`, reply counts and unread state are about real messages and stay as
/// stored; only `is_latest_draft` follows the merged list.
fn merge_drafts_into_thread(
    storage: &Storage,
    account: &str,
    thread_id: &str,
    thread: &mut ThreadResponse,
) -> Result<(), mail_storage::StorageError> {
    let locals = storage.list_thread_drafts(account, thread_id)?;
    let hidden = storage.pending_draft_delete_rfcs(account)?;
    let refs: Vec<mail_storage::ServerDraftRef> = storage
        .list_server_drafts(account)?
        .into_iter()
        .filter(|r| r.thread_id == thread_id)
        .collect();
    if locals.is_empty() && refs.is_empty() {
        return Ok(());
    }
    let is_hidden = |r: &mail_storage::ServerDraftRef| {
        r.rfc_message_id
            .as_deref()
            .is_some_and(|rfc| hidden.contains(&mail_storage::normalize_rfc_id(rfc)))
    };
    let drop_ids: std::collections::HashSet<&str> = refs
        .iter()
        .filter(|r| {
            is_hidden(r)
                || locals
                    .iter()
                    .any(|l| mail_storage::draft_matches_server_ref(l, r))
        })
        .map(|r| r.message_id.as_str())
        .collect();
    thread
        .messages
        .retain(|m| !(m.is_draft_message() && drop_ids.contains(m.id.as_str())));
    if !locals.is_empty() {
        let account_email = storage
            .get_account(account)
            .ok()
            .flatten()
            .map(|a| a.email)
            .unwrap_or_default();
        // list_thread_drafts is newest first; the thread lists oldest first.
        for record in locals.iter().rev() {
            thread
                .messages
                .push(local_draft_thread_message(record, &account_email));
        }
    }
    thread.is_latest_draft = thread.messages.last().map(|m| m.is_draft_message());
    Ok(())
}

/// Builds the raw RFC 5322 bytes for a local draft's server copy
/// (stable Message-ID supplied by the caller).
fn build_draft_raw(
    payload: &mail_core::CreateDraftData,
    from_email: &str,
    message_id: &str,
) -> Vec<u8> {
    let body_html = payload.message.clone();
    let body_text = mail_protocol::mime::build_plain_text_body(&payload.message, None, false);
    let message = mail_core::OutgoingMessage {
        from_email: Some(from_email.to_string()),
        to: participants_from_addresses(&payload.to),
        cc: payload
            .cc
            .as_deref()
            .map(participants_from_addresses)
            .filter(|list| !list.is_empty()),
        bcc: payload
            .bcc
            .as_deref()
            .map(participants_from_addresses)
            .filter(|list| !list.is_empty()),
        subject: payload.subject.clone(),
        body_html,
        body_text,
        attachments: payload.attachments.clone().unwrap_or_default(),
        in_reply_to: payload.in_reply_to.clone(),
        references: payload.references.clone(),
        thread_id: payload.thread_id.clone(),
        message_id: Some(message_id.to_string()),
        date: Some(mail_protocol::mime::now_rfc5322_date()),
    };
    let from = mail_core::Participant::from_email(from_email);
    mail_protocol::mime::build_outgoing_with_identity(
        &message,
        &from,
        message_id,
        message.date.as_deref().unwrap_or(""),
    )
}

/// Best-effort IMAP fallback for attachment bodies: header-only ingested
/// messages (oversized, see engine size cap) store attachment metadata
/// without bodies, so opening one yields empty downloads. Fetches the raw
/// message by (origin mailbox, UID), parses it, and returns its
/// attachments. Any failure (offline, auth, moved server-side) yields
/// None and the caller falls back to the stored metadata.
async fn fetch_attachments_via_imap(
    state: &AppState,
    record: &mail_storage::MessageRecord,
) -> Result<Option<Vec<mail_core::Attachment>>, String> {
    fetch_attachments_via_imap_bounded(state, record, ATTACHMENT_FETCH_TIMEOUT).await
}

async fn fetch_attachments_via_imap_bounded(
    state: &AppState,
    record: &mail_storage::MessageRecord,
    timeout: Duration,
) -> Result<Option<Vec<mail_core::Attachment>>, String> {
    let raw = fetch_raw_via_imap(state, record, timeout).await?;
    Ok(raw.map(|raw| mail_protocol::mime::parse(&raw, &record.account_id).attachments))
}

/// The message as the server holds it, for mail whose local copy was too
/// large to keep or was cleared to free space.
async fn fetch_raw_via_imap(
    state: &AppState,
    record: &mail_storage::MessageRecord,
    timeout: Duration,
) -> Result<Option<Vec<u8>>, String> {
    let Some(settings) = state
        .storage
        .get_imap_settings(&record.account_id)
        .ok()
        .flatten()
    else {
        return Ok(None);
    };
    let Some(mailbox) = state.storage.get_mailbox(&record.mailbox_id).ok().flatten() else {
        return Ok(None);
    };
    let Some(secret) = state.secrets.get(&record.account_id).ok().flatten() else {
        return Ok(None);
    };
    let Ok(auth) = mail_sync::manager::secret_to_auth(&secret, &settings).await else {
        return Ok(None);
    };
    let mode = match settings.imap_security.as_str() {
        "starttls" => mail_protocol::imap::TlsMode::StartTls,
        #[cfg(feature = "dev-greenmail")]
        "plain" => mail_protocol::imap::TlsMode::PlainAllowedForTests,
        _ => mail_protocol::imap::TlsMode::Tls,
    };
    // Bounded end-to-end: protocol operations have deadlines and the
    // whole fetch runs inside a user-facing IPC request.
    let fetch = async {
        let mut conn = mail_protocol::imap::ImapConnection::connect(
            &settings.imap_host,
            settings.imap_port,
            mode,
            &settings.imap_username,
            &auth,
        )
        .await
        .ok()?;
        let info = conn.select(&mailbox.name, true, None).await.ok()?;
        // A UID is only meaningful under the UIDVALIDITY it was synced
        // with; after a reset it may name a different message, whose
        // attachments must not be shown as this one's.
        if mailbox.uidvalidity != 0 && info.uidvalidity != mailbox.uidvalidity {
            let _ = conn.logout().await;
            return None;
        }
        let fetched = conn.uid_fetch_raw(&[record.uid as u32]).await.ok()?;
        let _ = conn.logout().await;
        fetched.into_iter().next()?.body
    };
    match tokio::time::timeout(timeout, fetch).await {
        Ok(fetched) => Ok(fetched),
        Err(_) => Err(format!(
            "download timed out after {} seconds",
            timeout.as_secs()
        )),
    }
}

/// Upper bound for the on-demand attachment fetch over IMAP.
const ATTACHMENT_FETCH_TIMEOUT: Duration = Duration::from_secs(60);

/// Queues IMAP STORE pushes for local flag changes (durable outbox:
/// survives offline, retries with backoff, delivered by the same worker
/// as outgoing mail). Grouped by origin mailbox; no-op when there is
/// nothing to add/remove or no locations resolve.
fn enqueue_flag_ops(
    storage: &Storage,
    account_id: &str,
    thread_ids: &[String],
    add: &[String],
    remove: &[String],
) -> Result<(), IpcError> {
    if thread_ids.is_empty() || (add.is_empty() && remove.is_empty()) {
        return Ok(());
    }
    let locations = storage
        .thread_locations(account_id, thread_ids)
        .map_err(|e| engine("mail.flagStore", e))?;
    let mut by_mailbox: std::collections::HashMap<(String, u64), Vec<u32>> =
        std::collections::HashMap::new();
    for (mailbox, validity, uid) in locations {
        by_mailbox.entry((mailbox, validity)).or_default().push(uid);
    }
    for ((mailbox, validity), uids) in by_mailbox {
        let payload = serde_json::json!({
            "kind": "flagStore",
            "accountId": account_id,
            "mailbox": mailbox,
            "uidValidity": validity,
            "uids": uids,
            "add": add,
            "remove": remove,
        });
        storage
            .enqueue(&payload.to_string(), "")
            .map_err(|e| engine("mail.flagStore", e))?;
    }
    Ok(())
}

/// Parses an outbox entry id from input (JSON number, or a numeric
/// string for callers that round-tripped the list wire shape).
fn outbox_id_from(value: &serde_json::Value, procedure: &str) -> Result<i64, IpcError> {
    if let Some(n) = value.as_i64() {
        return Ok(n);
    }
    if let Some(s) = value.as_str() {
        if let Ok(n) = s.trim().parse::<i64>() {
            return Ok(n);
        }
    }
    Err(IpcError::InvalidInput {
        procedure: procedure.to_string(),
        message: "outbox id must be a number".to_string(),
    })
}

/// Resolves the account scope for outbox.* procedures: the explicit
/// accountId when present (storage enforces ownership), else the
/// active account. A nonexistent account id simply scopes to no rows.
fn outbox_account(
    state: &AppState,
    input: &serde_json::Value,
    procedure: &str,
) -> Result<String, IpcError> {
    #[derive(serde::Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct In {
        account_id: Option<String>,
    }
    let in_: In = serde_json::from_value(input.clone()).map_err(|e| invalid(procedure, e))?;
    match in_.account_id.as_deref().map(str::trim) {
        Some(id) if !id.is_empty() => Ok(id.to_string()),
        _ => state.active_account(),
    }
}

/// Account for a draft procedure: an explicit `accountId` (trimmed, and it must
/// exist) wins over the active account, so a draft restored by undo keeps
/// opening and saving under the account it was sent from after a switch.
fn draft_account(
    state: &AppState,
    input: &serde_json::Value,
    path: &str,
) -> Result<String, IpcError> {
    match input
        .get("accountId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(id) => {
            state
                .storage
                .get_account(id)
                .map_err(|e| engine(path, e))?
                .ok_or_else(|| IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "draft account no longer exists".into(),
                })?;
            Ok(id.to_string())
        }
        None => state.active_account(),
    }
}

/// Wire shape for one recovery-list entry: {id, kind, status, subject,
/// error, canRetry, canRestoreDraft}. Dead entries report as failed
/// (retryable, definite); sent/restored never reach this list.
fn outbox_wire(entry: &mail_storage::OutboxEntry) -> serde_json::Value {
    let status = match entry.state.as_str() {
        "queued" | "held" => "queued",
        "sending" => "sending",
        "uncertain" => "uncertain",
        _ => "failed",
    };
    let can_retry = matches!(entry.state.as_str(), "failed" | "dead" | "uncertain");
    let kind = entry.kind.clone().unwrap_or_else(|| "send".to_string());
    let can_restore = kind == "send" && matches!(entry.state.as_str(), "failed" | "dead");
    let subject = serde_json::from_str::<serde_json::Value>(&entry.payload_json)
        .ok()
        .and_then(|v| {
            v.get("message")
                .and_then(|m| m.get("subject"))
                .or_else(|| v.get("subject"))
                .and_then(|s| s.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    serde_json::json!({
        "id": entry.id,
        "kind": kind,
        "status": status,
        "subject": subject,
        "error": if entry.error.as_deref() == Some(mail_storage::SCHEDULED_MARK) {
            None
        } else {
            entry.error.clone()
        },
        "canRetry": can_retry,
        "nextAttemptAt": entry.next_attempt_at,
        "canRestoreDraft": can_restore,
        "held": entry.state == "held",
        // A user-scheduled send (send later), not an undo window.
        "scheduled": entry.state == "held"
            && entry.error.as_deref() == Some(mail_storage::SCHEDULED_MARK),
    })
}

/// Maps an account-scoped outbox storage error to IPC: wrong-account
/// and missing ids are indistinguishable NotFound engine errors;
/// state refusals are caller-visible invalid input.
fn outbox_storage_error(procedure: &str, err: mail_storage::StorageError) -> IpcError {
    match err {
        mail_storage::StorageError::NotFound(_) => IpcError::Engine {
            procedure: procedure.to_string(),
            message: "outbox entry not found for this account".to_string(),
        },
        mail_storage::StorageError::InvalidInput(message) => IpcError::InvalidInput {
            procedure: procedure.to_string(),
            message,
        },
        other => engine(procedure, other),
    }
}

/// The single command the frontend contract link calls.
#[tauri::command]
pub async fn trpc_invoke(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    path: String,
    input: Option<serde_json::Value>,
) -> Result<serde_json::Value, IpcError> {
    if window.label() != "main" {
        return Err(engine(&path, "Unavailable outside OpenMayl"));
    }
    let input = input.unwrap_or(serde_json::Value::Null);
    if path == "user.delete" {
        crate::ai::clear(&app, true)
            .await
            .map_err(|e| engine(&path, e))?;
    }
    dispatch(&state, &path, input).await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerIn {
    host: String,
    port: u16,
    security: String,
    username: String,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImapInput {
    email: String,
    name: Option<String>,
    password: String,
    imap: ServerIn,
    smtp: ServerIn,
    server_saves_sent: Option<bool>,
}

fn current_grant(state: &AppState, id: &str) -> Option<(mail_security::secrets::Secret, String)> {
    let s = state.storage.get_imap_settings(id).ok()??;
    if s.auth_method != "xoauth2" {
        return None;
    }
    Some((state.secrets.get(id).ok()??, s.imap_username))
}
async fn detach_grant(state: &AppState, id: &str) {
    if let Some((secret, address)) = current_grant(state, id) {
        if mail_sync::oauth::disconnect_retrying(&secret, &address)
            .await
            .is_err()
        {
            tracing::warn!("OAuth credential cleanup failed")
        }
    }
}
pub(crate) async fn save_emayler(
    state: &AppState,
    email: String,
    display_name: Option<&str>,
    grant: mail_security::secrets::Secret,
    cancelled: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<String, IpcError> {
    let server = |host: &str, port| ServerIn {
        host: host.into(),
        port,
        username: email.clone(),
        security: "tls".into(),
    };
    let name = state
        .storage
        .list_accounts()
        .map_err(|e| engine("emayler_login", e))?
        .into_iter()
        .find(|a| a.email == email)
        .and_then(|a| a.name);
    let input = ImapInput {
        imap: server("imap.emayler.com", 993),
        smtp: server("smtp.emayler.com", 465),
        name: display_name.map(str::to_owned).or(name),
        email,
        password: String::new(),
        server_saves_sent: Some(false),
    };
    let result = save_imap(state, "emayler_login", input, Some(grant), cancelled).await?;
    Ok(result["id"].as_str().unwrap().to_owned())
}
async fn save_imap(
    state: &AppState,
    path: &str,
    in_: ImapInput,
    oauth: Option<mail_security::secrets::Secret>,
    cancelled: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<serde_json::Value, IpcError> {
    let email = validate_connection_inputs(
        path,
        &in_.email,
        oauth.is_none().then_some(in_.password.as_str()),
        &[
            (
                "imap",
                &in_.imap.host,
                in_.imap.port,
                &in_.imap.security,
                &in_.imap.username,
            ),
            (
                "smtp",
                &in_.smtp.host,
                in_.smtp.port,
                &in_.smtp.security,
                &in_.smtp.username,
            ),
        ],
    )?;

    // Serialize the whole create/reconnect unit (account lookup,
    // login validation, credential write, settings persist,
    // rollback): concurrent creates must never interleave into a
    // mismatched (settings, password) pairing.
    // Bounded: a stuck holder (keychain, vault) must fail this save, not wedge
    // the sign-in that is waiting on it.
    let _create_guard = tokio::time::timeout(CREATE_LOCK_WAIT, state.create_lock.lock())
        .await
        .map_err(|_| IpcError::Engine {
            procedure: path.into(),
            message: "another account change is taking too long; try again".into(),
        })?;
    // A background sign-in save whose mailbox was removed meanwhile must not
    // recreate it; checked under the same lock `connections.delete` holds.
    if cancelled.is_some_and(|c| c()) {
        return Err(IpcError::Engine {
            procedure: path.into(),
            message: "the mailbox was removed before it finished connecting".into(),
        });
    }

    // Find an existing IMAP account for this address (reconnect semantics) or create one.
    let storage = &*state.storage;
    let accounts = storage.list_accounts().map_err(|e| engine(path, e))?;
    let existing = accounts
        .iter()
        .find(|a| a.email == email)
        .map(|a| (a.id.clone(), a.provider_id.clone(), a.is_default));
    if let Some((_, provider, _)) = &existing {
        if provider != "imap" {
            return Err(IpcError::Engine {
                procedure: path.into(),
                message: "this address is already connected with another provider".into(),
            });
        }
    }
    let was_default = existing.as_ref().map(|(_, _, d)| *d).unwrap_or(false);
    let is_new_account = existing.is_none();
    let account_id = existing.map(|(id, _, _)| id).unwrap_or_else(unique_id);
    let first_account = accounts.is_empty();

    // Credential FIRST: if the keychain write fails, nothing is
    // persisted (no active account without a secret). Reconnect
    // (existing account) replaces via a FRESH versioned slot whose
    // pointer flips only after the write succeeds, so a failure
    // leaves the existing credential — and all local mail under
    // the same account id — untouched.
    // Validate the candidate credential with a real IMAP login
    // BEFORE any write: a typo'd password/host must never flip
    // the pointer onto a bad credential (the previously stored
    // slot would stay physical but become unreachable, and the
    // account would otherwise be marked active on settings that
    // were never verified).
    let old_grant = current_grant(state, &account_id);
    let is_oauth = oauth.is_some();
    let credential = if let Some(grant) = oauth {
        grant
    } else {
        (state.imap_validator)(
            in_.imap.host.clone(),
            in_.imap.port,
            in_.imap.security.clone(),
            in_.imap.username.clone(),
            in_.password.clone(),
        )
        .await
        .map_err(|e| IpcError::Engine {
            procedure: path.into(),
            message: format!("IMAP login failed for the supplied credentials: {e}"),
        })?;

        mail_security::secrets::Secret::Password(in_.password.clone())
    };
    let stored = if is_new_account {
        state.secrets.put(&account_id, &credential)
    } else {
        state.secrets.replace(&account_id, &credential)
    };
    let receipt = match stored {
        Ok(receipt) => receipt,
        Err(e) => {
            return Err(IpcError::Engine {
                procedure: path.into(),
                message: format!("could not store credentials in the OS keychain: {e}"),
            });
        }
    };
    let persist = |storage: &mail_storage::Storage| {
        storage.upsert_account(&mail_storage::AccountRecord {
            id: account_id.clone(),
            email: email.clone(),
            name: in_.name.clone().filter(|n| !n.trim().is_empty()),
            provider_id: "imap".into(),
            status: "active".into(),
            // Reconnect preserves the existing default flag (audit R2 P2-20).
            is_default: was_default || first_account,
            created_at: String::new(),
            updated_at: String::new(),
        })?;
        storage.upsert_imap_settings(&mail_storage::ImapSettings {
            account_id: account_id.clone(),
            imap_host: in_.imap.host.trim().to_lowercase(),
            imap_port: in_.imap.port,
            imap_security: in_.imap.security.clone(),
            imap_username: in_.imap.username.clone(),
            smtp_host: in_.smtp.host.trim().to_lowercase(),
            smtp_port: in_.smtp.port,
            smtp_security: in_.smtp.security.clone(),
            smtp_username: in_.smtp.username.clone(),
            auth_method: if is_oauth { "xoauth2" } else { "password" }.into(),
            server_saves_sent: in_.server_saves_sent.unwrap_or(false),
        })
    };
    if let Err(e) = persist(storage) {
        // Roll back the credential (and the fresh account row) so a
        // failed create leaves no half-registered account behind.
        // For a reconnect, flip the pointer back to the version
        // that was current before this write instead, keeping the
        // old password paired with the still-persisted old
        // settings (and the still-running watcher consistent).
        if is_new_account {
            if let Err(e) = state.secrets.delete(&account_id) {
                tracing::warn!(error = %e, "keychain rollback delete failed");
            }
            let _ = storage.delete_account(&account_id);
        } else if let Err(e) = state
            .secrets
            .restore_version(&account_id, receipt.previous_version)
        {
            tracing::warn!(error = %e, account_id = %account_id, "credential pointer rollback failed after persist failure");
        }
        return Err(engine(path, e));
    }

    if is_new_account {
        // Start the sync watcher (IDLE + outbox loop).
        state.sync.add_account(&account_id);
    } else {
        // Reconnect: drop the cached credential and restart the
        // watcher so sync re-resolves the fresh slot via the
        // pointer (add_account alone is a no-op for a running
        // watcher). Account id — and with it messages, drafts,
        // outbox and folders — is unchanged.
        state.secrets.invalidate_cache(&account_id);
        // Bounded: a watcher stuck in an unbounded network op
        // must not wedge the create unit while it holds the
        // create lock; the stuck task already received
        // shutdown and exits on its own.
        state
            .sync
            .remove_account_bounded(&account_id, Duration::from_secs(10))
            .await;
        state.sync.add_account(&account_id);
    }

    if let Some((old, addr)) = old_grant {
        if mail_sync::oauth::disconnect_retrying(&old, &addr).await.is_err() {
            tracing::warn!("old OAuth grant cleanup failed after reconnect");
        }
    }
    Ok(serde_json::json!({ "id": account_id, "created": true }))
}

fn add_previews(storage: &Storage, rows: &mut [serde_json::Value]) {
    let ids = rows.iter().filter_map(|row| row.pointer("/summary/latest/id")?.as_str().map(str::to_owned)).collect::<Vec<_>>();
    if ids.is_empty() { return; }
    if let Ok(previews) = storage.list_previews(&ids) {
        for row in rows {
            if let Some(latest) = row.pointer_mut("/summary/latest") {
                if let Some((snippet, attached)) = latest["id"].as_str().and_then(|id| previews.get(id)) {
                    latest["snippet"] = serde_json::json!(snippet);
                    latest["hasAttachment"] = serde_json::json!(attached);
                }
            }
        }
    }
}

/// Settings stored per mailbox (`mailPrefs:{account}`) instead of globally.
const ACCOUNT_PREF_KEYS: [&str; 6] = ["defaultEmailAlias", "newMailNotifications", "personalSignature", "mailboxColor", "mailboxName", "mailboxAiOff"];

/// Serializes the read-modify-write of `mailPrefs:{account}` so concurrent
/// saves cannot drop each other's fields.
#[cfg(not(test))]
const CREATE_LOCK_WAIT: Duration = Duration::from_secs(120);
#[cfg(test)]
const CREATE_LOCK_WAIT: Duration = Duration::from_millis(300);
static PREFS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Type and size check for one per-mailbox preference (`null` clears it).
fn valid_pref(key: &str, value: &serde_json::Value) -> bool {
    use serde_json::Value::*;
    match (key, value) {
        (_, Null) => true,
        ("mailboxAiOff", Bool(_)) => true,
        ("newMailNotifications", String(s)) => matches!(s.as_str(), "none" | "important" | "all"),
        ("personalSignature", String(s)) => s.len() <= 20_000,
        ("mailboxName" | "mailboxColor" | "defaultEmailAlias", String(s)) => s.len() <= 320,
        _ => false,
    }
}

/// Routes one procedure call. Public for the integration tests, which drive
/// the same path the webview takes.
pub async fn dispatch(
    state: &AppState,
    path: &str,
    input: serde_json::Value,
) -> Result<serde_json::Value, IpcError> {
    match path {
        // ---------------------------------------------------------- mail
        "mail.listThreads" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase", default)]
            struct In {
                folder: String,
                q: String,
                max_results: Option<u32>,
                cursor: Option<String>,
                label_ids: Vec<String>,
            }
            impl Default for In {
                fn default() -> Self {
                    In {
                        folder: "inbox".into(),
                        q: String::new(),
                        max_results: None,
                        cursor: None,
                        label_ids: vec![],
                    }
                }
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let folder = mail_core::Folder::parse(&in_.folder)
                .unwrap_or_else(|_| mail_core::Folder::Custom(in_.folder.clone()));
            let folder_str = folder.as_str().to_string();
            let request = ListThreadsRequest {
                folder: folder_str.clone(),
                query: (!in_.q.is_empty()).then(|| in_.q.clone()),
                max_results: in_.max_results,
                label_ids: (!in_.label_ids.is_empty()).then(|| in_.label_ids.clone()),
                page_token: in_.cursor.clone(),
            };
            let page_size = in_.max_results.unwrap_or(50).clamp(1, 100) as u32;
            let plan = (!in_.q.is_empty()).then(|| mail_search::parse_query(&in_.q));
            let cursor = in_.cursor.clone();
            let storage = state.storage.clone();
            let procedure = path.to_string();
            // Heavy SQLite work (search, filtering, paging, summary
            // derivation) runs on a blocking thread so Tokio workers never
            // stall on the single connection mutex (E-20, E-18, E-19).
            let response: ListThreadsResponse =
                tokio::task::spawn_blocking(move || -> Result<ListThreadsResponse, IpcError> {
                    let account = resolve_active_account(&storage)?;
                    if let Some(plan) = plan {
                        let query = mail_search::to_sql_search_query(&plan);
                        let offset: u64 = match cursor.as_deref() {
                            None | Some("") => 0,
                            Some(c) => c.trim().parse().map_err(|_| IpcError::InvalidInput {
                                procedure: procedure.clone(),
                                message: "invalid cursor".into(),
                            })?,
                        };
                        storage
                            .search_threads_page(
                                &account,
                                &query.joins,
                                &query.clause,
                                &query.params,
                                &folder_str,
                                request.label_ids.as_deref(),
                                page_size,
                                offset,
                            )
                            .map_err(|e| match e {
                                mail_storage::StorageError::InvalidInput(message) => {
                                    invalid(&procedure, message)
                                }
                                other => engine(&procedure, other),
                            })
                    } else {
                        storage
                            .list_threads_for_account(&account, &request, page_size, None)
                            .map_err(|e| engine(&procedure, e))
                    }
                })
                .await
                .map_err(|e| engine(path, e))??;
            let mut value = serde_json::to_value(response).map_err(|e| invalid(path, e))?;
            // Mock/upstream always carry an explicit (nullable) summary key.
            if let Some(threads) = value.get_mut("threads").and_then(|t| t.as_array_mut()) {
                for thread in threads.iter_mut() {
                    if thread.get("summary").is_none() {
                        if let Some(obj) = thread.as_object_mut() {
                            obj.insert("summary".into(), serde_json::Value::Null);
                        }
                    }
                }
            }
            // Drafts folder merges local-only drafts (composer saves
            // live in the drafts table, not as message rows) with the
            // synced server drafts, deduped by stable Message-ID once
            // uploaded. Server rows keep their storage order; local
            // rows lead (just-saved work first). First page only: the
            // local set is prepended there and never re-emitted.
            let is_draft_folder =
                matches!(in_.folder.to_ascii_lowercase().as_str(), "draft" | "drafts");
            let cursor_empty = in_.cursor.as_deref().is_none_or(|c| c.trim().is_empty());
            if is_draft_folder && cursor_empty && in_.label_ids.is_empty() {
                if let Ok(account) = state.active_account() {
                    let mut local = state
                        .storage
                        .list_drafts(&account)
                        .map_err(|e| engine(path, e))?;
                    if !in_.q.is_empty() {
                        let needle = in_.q.to_lowercase();
                        local.retain(|d| {
                            d.payload.subject.to_lowercase().contains(&needle)
                                || d.payload.to.to_lowercase().contains(&needle)
                        });
                    }
                    // Synced copies of discarded/sent drafts whose server removal
                    // is still queued stay out of the folder (and its count).
                    let hidden = state
                        .storage
                        .pending_draft_delete_rfcs(&account)
                        .map_err(|e| engine(path, e))?;
                    let all_refs = state
                        .storage
                        .list_server_drafts(&account)
                        .map_err(|e| engine(path, e))?;
                    let server_refs: Vec<mail_storage::ServerDraftRef> = all_refs
                        .iter()
                        .filter(|r| {
                            !r.rfc_message_id.as_deref().is_some_and(|rfc| {
                                hidden.contains(&mail_storage::normalize_rfc_id(rfc))
                            })
                        })
                        .cloned()
                        .collect();
                    let visible_threads: std::collections::HashSet<&str> =
                        server_refs.iter().map(|r| r.thread_id.as_str()).collect();
                    let hidden_threads: std::collections::HashSet<&str> = all_refs
                        .iter()
                        .map(|r| r.thread_id.as_str())
                        .filter(|t| !visible_threads.contains(t))
                        .collect();
                    let stored_rows = value
                        .get("threads")
                        .and_then(|t| t.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let existing: Vec<serde_json::Value> = stored_rows
                        .iter()
                        .filter(|t| {
                            !t.get("id")
                                .and_then(|v| v.as_str())
                                .is_some_and(|id| hidden_threads.contains(id))
                        })
                        .cloned()
                        .collect();
                    let dropped_hidden = existing.len() != stored_rows.len();
                    let server_ids: Vec<String> = existing
                        .iter()
                        .filter_map(|t| t.get("id").and_then(|v| v.as_str()).map(str::to_string))
                        .collect();
                    let merged_ids =
                        mail_storage::merge_draft_folder_rows(&local, &server_ids, &server_refs);
                    if dropped_hidden
                        || merged_ids.len() != server_ids.len()
                        || merged_ids
                            .iter()
                            .zip(server_ids.iter())
                            .any(|(a, b)| a != b)
                    {
                        let by_id: std::collections::HashMap<String, serde_json::Value> = existing
                            .into_iter()
                            .filter_map(|t| {
                                t.get("id")
                                    .and_then(|v| v.as_str())
                                    .map(|id| (id.to_string(), t.clone()))
                            })
                            .collect();
                        // Local-only rows carry a payload-derived summary
                        // (subject/recipients/date) so the row is correct
                        // immediately, before any per-row fetch resolves.
                        let account_email = state
                            .storage
                            .get_account(&account)
                            .ok()
                            .flatten()
                            .map(|a| a.email)
                            .unwrap_or_default();
                        let local_by_list_id: std::collections::HashMap<String, serde_json::Value> =
                            local
                                .iter()
                                .map(|d| {
                                    let value = local_draft_thread_value(d, &account_email);
                                    (value["id"].as_str().unwrap_or_default().to_string(), value)
                                })
                                .collect();
                        let threads: Vec<serde_json::Value> = merged_ids
                            .into_iter()
                            .map(|id| {
                                by_id.get(&id).cloned().unwrap_or_else(|| {
                                    local_by_list_id.get(&id).cloned().unwrap_or_else(|| {
                                        serde_json::json!({
                                            "id": id,
                                            "historyId": null,
                                            "summary": null,
                                        })
                                    })
                                })
                            })
                            .collect();
                        if let Some(obj) = value.as_object_mut() {
                            obj.insert("threads".into(), serde_json::Value::Array(threads));
                        }
                    }
                }
            }
            let db = state.storage.clone();
            tokio::task::spawn_blocking(move || {
                if let Some(rows) = value["threads"].as_array_mut() { add_previews(&db, rows); }
                value
            }).await.map_err(|e| engine(path, e))
        }
        "mail.listUnifiedInbox" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase", default)]
            #[derive(Default)]
            struct In {
                max_results: Option<u32>,
                cursor: Option<String>,
            }

            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let page_size = in_.max_results.unwrap_or(50).clamp(1, 50);
            let cursor = in_.cursor;
            let storage = state.storage.clone();
            let procedure = path.to_string();
            tokio::task::spawn_blocking(move || -> Result<serde_json::Value, IpcError> {
                let accounts = storage.list_accounts().map_err(|e| engine(&procedure, e))?;
                let account_ids: Vec<String> =
                    accounts.iter().map(|account| account.id.clone()).collect();
                let page = storage
                    .list_unified_inbox_page(&account_ids, page_size, cursor.as_deref())
                    .map_err(|e| match e {
                        mail_storage::StorageError::InvalidInput(message) => {
                            invalid(&procedure, message)
                        }
                        other => engine(&procedure, other),
                    })?;
                let mut threads: Vec<serde_json::Value> = page
                    .rows
                    .iter()
                    .map(|(connection_id, thread)| {
                        serde_json::json!({
                            "id": thread.id,
                            "historyId": thread.history_id,
                            "summary": thread.summary,
                            "connectionId": connection_id,
                        })
                    })
                    .collect();
                add_previews(&storage, &mut threads);
                Ok(serde_json::json!({
                    "threads": threads,
                    "connections": accounts.iter().map(connection_wire_unified).collect::<Vec<_>>(),
                    "failedConnectionIds": Vec::<String>::new(),
                    "nextPageToken": page.next_page_token,
                }))
            })
            .await
            .map_err(|e| engine(path, e))?
        }
        "mail.get" => {
            #[derive(serde::Deserialize)]
            struct In {
                id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let storage = state.storage.clone();
            let procedure = path.to_string();
            tokio::task::spawn_blocking(move || -> Result<serde_json::Value, IpcError> {
                let account = resolve_active_account(&storage)?;
                let mut thread: ThreadResponse = storage
                    .get_thread(&account, &in_.id)
                    .map_err(|e| engine(&procedure, e))?;
                merge_drafts_into_thread(&storage, &account, &in_.id, &mut thread)
                    .map_err(|e| engine(&procedure, e))?;
                // Wire parity with upstream: decodedBody carries the processed
                // HTML the renderer expects (upstream's processor emits HTML
                // there). Storage keeps plain text in decoded_body/body_text
                // for FTS, so swap at the boundary — this also repairs legacy
                // rows whose stored decodedBody is pre-fix plain text.
                //
                // E-29: the client renders decodedBody, so keep it as the single
                // HTML copy and clear the duplicate processedHtml field (kept as
                // a contract-required empty string). Attachment base64 bodies are
                // omitted too; downloads fetch them on demand through
                // mail.getMessageAttachments.
                let strip_for_wire = |message: &mut mail_core::ParsedMessage| {
                    if !message.processed_html.is_empty() {
                        message.decoded_body = Some(message.processed_html.clone());
                    }
                    message.processed_html.clear();
                    if let Some(attachments) = message.attachments.as_mut() {
                        for attachment in attachments.iter_mut() {
                            attachment.body.clear();
                        }
                    }
                };
                for message in thread.messages.iter_mut() {
                    strip_for_wire(message);
                }
                if let Some(latest) = thread.latest.as_mut() {
                    strip_for_wire(latest);
                }
                serde_json::to_value(thread).map_err(|e| invalid(&procedure, e))
            })
            .await
            .map_err(|e| engine(path, e))?
        }
        "mail.count" => {
            let account = state.active_account()?;
            let storage = &*state.storage;
            let counts = storage
                .count_by_folder(&account)
                .map_err(|e| engine(path, e))?;
            let mut by_folder: std::collections::HashMap<String, u64> =
                counts.into_iter().collect();
            // The DRAFT badge counts the merged folder (local drafts
            // included), matching what the Drafts list renders.
            if let Ok(draft_count) = storage.draft_folder_count(&account) {
                by_folder.insert("draft".to_string(), draft_count);
            }
            let snoozed = storage
                .snoozed_count(&account)
                .map_err(|e| engine(path, e))?;
            let important = storage
                .important_count(&account)
                .map_err(|e| engine(path, e))?;
            // Mock/upstream labels are the UPPERCASE system names; the UI
            // matches them case-insensitively, but the label set itself
            // (incl. BIN/SNOOZED/IMPORTANT) is part of the contract.
            // BIN mirrors TRASH (the same underlying folder upstream).
            let wire: Vec<serde_json::Value> = [
                "INBOX",
                "SENT",
                "DRAFT",
                "SPAM",
                "BIN",
                "TRASH",
                "ARCHIVE",
                "SNOOZED",
                "IMPORTANT",
                "STARRED",
            ]
            .iter()
            .map(|label| {
                let key = match *label {
                    "INBOX" => "inbox",
                    "SENT" => "sent",
                    "DRAFT" => "draft",
                    "SPAM" => "spam",
                    "BIN" | "TRASH" => "trash",
                    "ARCHIVE" => "archive",
                    "STARRED" => "starred",
                    _ => "",
                };
                let count = match *label {
                    "SNOOZED" => snoozed,
                    "IMPORTANT" => important,
                    _ => by_folder.get(key).copied().unwrap_or(0),
                };
                serde_json::json!({ "label": *label, "count": count })
            })
            .collect();
            Ok(serde_json::to_value(wire).map_err(|e| invalid(path, e))?)
        }
        "mail.markAsRead" | "mail.markAsUnread" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "threadIds")]
                ids: Vec<String>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let read = path == "mail.markAsRead";
            let storage = state.storage.clone();
            let procedure = path.to_string();
            tokio::task::spawn_blocking(move || -> Result<serde_json::Value, IpcError> {
                let account = resolve_active_account(&storage)?;
                if read {
                    storage
                        .mark_read_for_account(&account, &in_.ids)
                        .map_err(|e| engine(&procedure, e))?;
                    enqueue_flag_ops(&storage, &account, &in_.ids, &["\\Seen".to_string()], &[])?;
                } else {
                    storage
                        .mark_unread_for_account(&account, &in_.ids)
                        .map_err(|e| engine(&procedure, e))?;
                    enqueue_flag_ops(&storage, &account, &in_.ids, &[], &["\\Seen".to_string()])?;
                }
                Ok(serde_json::Value::Null)
            })
            .await
            .map_err(|e| engine(path, e))?
        }
        "mail.toggleStar" => {
            // Frontend sends { ids: threadIds, starred?: boolean }
            // (hooks/use-optimistic-actions.ts). Without starred, each
            // thread toggles from its current latest-message STARRED tag.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "threadIds")]
                ids: Vec<String>,
                starred: Option<bool>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let storage = state.storage.clone();
            let procedure = path.to_string();
            tokio::task::spawn_blocking(move || -> Result<serde_json::Value, IpcError> {
                // STARRED goes through modify_thread_labels so the flagged
                // column, the STARRED thread_label, and envelope tags move
                // together (a bare set_thread_flagged would leave the other
                // two stale after a modifyLabels-driven star).
                let account = resolve_active_account(&storage)?;
                match in_.starred {
                    Some(true) => {
                        storage
                            .modify_thread_labels(&account, &in_.ids, &["STARRED".to_string()], &[])
                            .map_err(|e| engine(&procedure, e))?;
                        enqueue_flag_ops(
                            &storage,
                            &account,
                            &in_.ids,
                            &["\\Flagged".to_string()],
                            &[],
                        )?;
                    }
                    Some(false) => {
                        storage
                            .modify_thread_labels(&account, &in_.ids, &[], &["STARRED".to_string()])
                            .map_err(|e| engine(&procedure, e))?;
                        enqueue_flag_ops(
                            &storage,
                            &account,
                            &in_.ids,
                            &[],
                            &["\\Flagged".to_string()],
                        )?;
                    }
                    None => {
                        for id in &in_.ids {
                            let current = storage
                                .get_thread(&account, id)
                                .map(|thread| {
                                    thread
                                        .messages
                                        .iter()
                                        .rev()
                                        .find(|m| m.is_draft != Some(true))
                                        .map(|m| m.tags.iter().any(|t| t.id == "STARRED"))
                                        .unwrap_or(false)
                                })
                                .unwrap_or(false);
                            let (add_s, remove_s): (Vec<String>, Vec<String>) = if current {
                                (Vec::new(), vec!["STARRED".to_string()])
                            } else {
                                (vec!["STARRED".to_string()], Vec::new())
                            };
                            storage
                                .modify_thread_labels(
                                    &account,
                                    std::slice::from_ref(id),
                                    &add_s,
                                    &remove_s,
                                )
                                .map_err(|e| engine(&procedure, e))?;
                            // Push the same change to the server (IMAP STORE \Flagged).
                            if current {
                                enqueue_flag_ops(
                                    &storage,
                                    &account,
                                    std::slice::from_ref(id),
                                    &[],
                                    &["\\Flagged".to_string()],
                                )?;
                            } else {
                                enqueue_flag_ops(
                                    &storage,
                                    &account,
                                    std::slice::from_ref(id),
                                    &["\\Flagged".to_string()],
                                    &[],
                                )?;
                            }
                        }
                    }
                }
                Ok(serde_json::Value::Null)
            })
            .await
            .map_err(|e| engine(path, e))?
        }
        "mail.delete" => {
            // Frontend sends a single thread id: { id }
            // (hooks/driver/use-delete.ts, components/context/thread-context.tsx).
            #[derive(serde::Deserialize)]
            struct In {
                id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            // Delete = move to Trash (recoverable), never a hard local delete:
            // the server copy lives on until a future MOVE push reconciles it.
            storage
                .move_thread(&account, &in_.id, "TRASH")
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::Value::Null)
        }
        "mail.bulkDelete" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "threadIds")]
                ids: Vec<String>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            // Bulk delete = move every thread to Trash (see mail.delete).
            for thread_id in &in_.ids {
                storage
                    .move_thread(&account, thread_id, "TRASH")
                    .map_err(|e| engine(path, e))?;
            }
            Ok(serde_json::Value::Null)
        }
        "mail.deletePermanent" => {
            // Mail already in the bin. { ids } of thread ids. Refuses
            // anything that is not in the bin; the server expunge is queued.
            #[derive(serde::Deserialize)]
            struct In {
                ids: Vec<String>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            if in_.ids.is_empty() {
                return Err(invalid(path, "ids is empty"));
            }
            let account = state.active_account()?;
            let storage = &*state.storage;
            for thread_id in &in_.ids {
                storage
                    .expunge_thread(&account, thread_id)
                    .map_err(|e| engine(path, e))?;
            }
            Ok(serde_json::json!({ "success": true }))
        }
        "mail.emptyTrash" => {
            let account = state.active_account()?;
            let count = state
                .storage
                .empty_trash(&account)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "count": count }))
        }
        "mail.syncStatus" => {
            // Mock/upstream shape read by lib/mailbox-sync-view.ts. The
            // engine report (stage/complete/fetched/...) carries none of
            // these fields, so project: stored thread-bearing messages are
            // the imported count, and an incomplete pass is reconciling.
            let account = state.active_account()?;
            let report = state.sync.sync_status(&account);
            let storage = &*state.storage;
            let imported = storage
                .count_threads(&account)
                .map_err(|e| engine(path, e))?;
            let account_status = storage
                .get_account(&account)
                .map_err(|e| engine(path, e))?
                .map(|a| a.status)
                .unwrap_or_default();
            let auth_failed = account_status == "auth_failed";
            let dead_count = storage
                .list_outbox_for_account(&account)
                .map(|rows| rows.iter().filter(|r| r.state == "dead").count() as u64)
                .map_err(|e| engine(path, e))?;
            let reason_value = if auth_failed {
                serde_json::json!("reauth_required")
            } else {
                serde_json::Value::Null
            };
            // Folders whose first download is still running, so an empty list
            // is not called empty. "*": the folders are not even known yet.
            let folders = storage
                .list_folder_sync_states(&account)
                .map_err(|e| engine(path, e))?;
            let downloading: Vec<String> = if auth_failed {
                Vec::new()
            } else if folders.is_empty() {
                vec!["*".into()]
            } else {
                folders
                    .into_iter()
                    .filter(|f| !f.skip && !f.backfill_done)
                    .filter_map(|f| f.system_label)
                    .collect()
            };
            let mut wire = serde_json::json!({
                "downloading": downloading,
                "importedThreads": imported,
                "remainingThreads": 0,
                "pendingImports": 0,
                "blockedImports": 0,
                "queuedChanges": report.queued_outbox,
                "confirmingChanges": 0,
                "blockedChanges": dead_count,
                "paused": auth_failed,
                "reason": reason_value,
                "retryAt": 0,
                "reconciling": !report.complete,
                "quota": null,
            });
            // Superset: keep the engine report fields too
            // (stage/complete/fetched/queuedOutbox/foldersChanged/
            // initialSync) — the GreenMail slice asserts them and the
            // frontend ignores unknown keys. Key sets are disjoint.
            if let (Some(dst), Ok(src)) = (wire.as_object_mut(), serde_json::to_value(&report)) {
                if let Some(src_obj) = src.as_object() {
                    for (k, v) in src_obj {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
            Ok(wire)
        }

        // ---------------------------------------------------------- drafts
        "drafts.list" => {
            #[derive(serde::Deserialize, Default)]
            #[serde(rename_all = "camelCase", default)]
            struct In {
                q: Option<String>,
                max_results: Option<u32>,
                #[serde(alias = "cursor")]
                page_token: Option<String>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            let mut drafts = storage.list_drafts(&account).map_err(|e| engine(path, e))?;
            if let Some(q) = &in_.q {
                let needle = q.to_lowercase();
                drafts.retain(|d| {
                    d.payload.subject.to_lowercase().contains(&needle)
                        || d.payload.to.to_lowercase().contains(&needle)
                });
            }
            if let Some(max) = in_.max_results {
                drafts.truncate(max as usize);
            }
            // Mock/contract shape: { threads: [{id, historyId, $raw}], nextPageToken }
            let threads: Vec<serde_json::Value> = drafts
                .iter()
                .map(|d| serde_json::json!({ "id": d.id, "historyId": null, "$raw": null }))
                .collect();
            Ok(serde_json::json!({ "threads": threads, "nextPageToken": null }))
        }
        "drafts.get" => {
            #[derive(serde::Deserialize)]
            struct In {
                id: String,
            }
            let in_: In = serde_json::from_value(input.clone()).map_err(|e| invalid(path, e))?;
            let account = draft_account(state, &input, path)?;
            let storage = &*state.storage;
            let draft = storage
                .get_draft(&account, &in_.id)
                .map_err(|e| engine(path, e))?;
            match draft {
                Some(record) => Ok(parsed_draft_wire(&record)),
                None => {
                    // Server draft fallback: the id is a synced Drafts
                    // message row. Open it as an editable draft built
                    // from the stored message instead of erroring, so
                    // seeded/other-client drafts are never dead ends.
                    let server = storage
                        .get_message_for_account(&account, &in_.id)
                        .map_err(|e| engine(path, e))?;
                    match server {
                        Some(record)
                            if record.draft || record.moved_to.as_deref() == Some("DRAFT") =>
                        {
                            parsed_draft_wire_from_message(storage, &record)
                                .map_err(|e| engine(path, e))
                        }
                        _ => Err(engine(path, format!("draft not found: {}", in_.id))),
                    }
                }
            }
        }
        "drafts.forThread" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                thread_id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            let locals = storage
                .list_thread_drafts(&account, &in_.thread_id)
                .map_err(|e| engine(path, e))?;
            let hidden = storage
                .pending_draft_delete_rfcs(&account)
                .map_err(|e| engine(path, e))?;
            let refs: Vec<mail_storage::ServerDraftRef> = storage
                .list_server_drafts(&account)
                .map_err(|e| engine(path, e))?
                .into_iter()
                .filter(|r| r.thread_id == in_.thread_id)
                .filter(|r| {
                    !r.rfc_message_id
                        .as_deref()
                        .is_some_and(|rfc| hidden.contains(&mail_storage::normalize_rfc_id(rfc)))
                })
                .collect();
            if locals.is_empty() && refs.is_empty() {
                // The Drafts list uses the draft's own id as its row id for
                // thread-less local drafts: resolve that directly.
                if let Some(draft) = storage
                    .get_draft(&account, &in_.thread_id)
                    .map_err(|e| engine(path, e))?
                {
                    return Ok(serde_json::json!([
                        { "draftId": draft.id, "messageId": draft.id }
                    ]));
                }
                return Ok(serde_json::json!([]));
            }
            // One entry per draft message the thread view can show (see
            // `merge_drafts_into_thread`): the local draft under its own id; a
            // synced copy that pairs with a local draft resolves to that local
            // draft (so a card opened from stale thread data still edits the
            // one draft); an unpaired synced copy resolves to itself.
            let mut mapped: Vec<serde_json::Value> = locals
                .iter()
                .map(|d| serde_json::json!({ "draftId": d.id, "messageId": d.id }))
                .collect();
            for r in &refs {
                let pair = locals
                    .iter()
                    .find(|l| mail_storage::draft_matches_server_ref(l, r));
                let draft_id = pair.map_or(r.message_id.as_str(), |l| l.id.as_str());
                if pair.is_none() || pair.is_some_and(|l| l.id != r.message_id) {
                    mapped.push(
                        serde_json::json!({ "draftId": draft_id, "messageId": r.message_id }),
                    );
                }
            }
            Ok(serde_json::json!(mapped))
        }
        "drafts.create" => {
            let account = draft_account(state, &input, path)?;
            let mut payload: mail_core::CreateDraftData =
                serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let storage = &*state.storage;
            let requested_id = payload
                .id
                .clone()
                .filter(|existing| !existing.trim().is_empty());
            // A draft opened from its synced server copy arrives under that
            // mirror row's id. The mirror row is replaced whenever the copy is
            // re-uploaded (new UID, new id), so it cannot be the draft's durable
            // identity: resolve it to the local draft already paired with that
            // Message-ID, else mint one. The upload then replaces the server
            // copy (same Message-ID) and the caller switches to the returned id.
            let mut id = requested_id
                .clone()
                .unwrap_or_else(|| format!("draft_{}", unique_id()));
            let mut adopted: Option<mail_storage::MessageRecord> = None;
            if let Some(requested) = requested_id.as_deref() {
                if storage
                    .get_draft(&account, requested)
                    .map_err(|e| engine(path, e))?
                    .is_none()
                {
                    if let Ok(Some(server_row)) =
                        storage.get_message_for_account(&account, requested)
                    {
                        if server_row.draft || server_row.moved_to.as_deref() == Some("DRAFT") {
                            let paired = server_row.message_id.as_deref().and_then(|rfc| {
                                let key = mail_storage::normalize_rfc_id(rfc);
                                storage.list_drafts(&account).ok()?.into_iter().find(|d| {
                                    d.server_message_id.as_deref().is_some_and(|own| {
                                        mail_storage::normalize_rfc_id(own) == key
                                    })
                                })
                            });
                            id = match paired {
                                Some(local) => local.id,
                                None => format!("draft_{}", unique_id()),
                            };
                            adopted = Some(server_row);
                        }
                    }
                }
            }
            payload.id = Some(id.clone());
            // A send for this draft is already queued (e.g. SMTP down,
            // awaiting retry): mail.send consumed the draft row at
            // enqueue time and the enqueue snapshot keeps the message
            // restorable from Outbox. A late autosave or unmount flush
            // from the closing composer must not resurrect the row
            // (or its server copy) — that left a ghost draft the user
            // could resend, duplicating delivered mail (native4).
            // Recovery stays available via outbox.restoreDraft, which
            // mints a fresh draft id from the snapshot.
            if storage
                .find_live_entry_for_draft(&account, &id)
                .map_err(|e| engine(path, e))?
                .is_some()
                || requested_id.as_deref().is_some_and(|requested| {
                    storage
                        .find_live_entry_for_draft(&account, requested)
                        .ok()
                        .flatten()
                        .is_some()
                })
            {
                // Explicitly not saved: the caller must not treat its edits
                // as persisted (they live only in that composer).
                return Ok(serde_json::json!({ "id": id, "saved": false }));
            }
            // Stable server-copy identity: keep the existing one, adopt
            // a server draft's own Message-ID when a synced draft is
            // being edited (so its upload replaces that copy), else
            // mint one once. upsert also preserves it across updates
            // that omit it; resolving here keeps the upload op exact.
            let existing = storage
                .get_draft(&account, &id)
                .map_err(|e| engine(path, e))?;
            let mut server_message_id = existing.as_ref().and_then(|d| d.server_message_id.clone());
            if let Some(server_row) = adopted.as_ref() {
                if server_message_id.is_none() {
                    server_message_id = server_row.message_id.clone();
                }
                if payload.thread_id.is_none() {
                    payload.thread_id = Some(server_row.thread_id.clone());
                }
            }
            let from_email = payload
                .from_email
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    storage
                        .get_account(&account)
                        .ok()
                        .flatten()
                        .map(|a| a.email)
                })
                .unwrap_or_default();
            let server_message_id = Some(
                server_message_id
                    .unwrap_or_else(|| mail_protocol::mime::generate_message_id(&from_email)),
            );
            let record = mail_storage::DraftRecord {
                id: id.clone(),
                account_id: account.clone(),
                thread_id: payload.thread_id.clone(),
                payload: payload.clone(),
                updated_at: String::new(),
                server_message_id: server_message_id.clone(),
            };
            storage.upsert_draft(&record).map_err(|e| engine(path, e))?;
            // Upload/replace the server copy durably: the outbox op
            // expunges any previous copy by the stable Message-ID and
            // APPENDs with \Draft, retrying with backoff. The local
            // row stays authoritative while offline.
            if let Some(rfc_id) = &server_message_id {
                let raw = build_draft_raw(&payload, &from_email, rfc_id);
                let op = mail_sync::AppendDraftOp {
                    kind: mail_sync::APPEND_DRAFT_KIND.to_string(),
                    account_id: account.clone(),
                    draft_id: id.clone(),
                    message_id: rfc_id.clone(),
                    mailbox: storage
                        .system_mailbox_for_label(&account, "DRAFT")
                        .unwrap_or_default(),
                    raw: String::from_utf8_lossy(&raw).into_owned(),
                    subject: Some(payload.subject.clone()),
                };
                if let Ok(payload_json) = serde_json::to_string(&op) {
                    let meta = mail_storage::EnqueueMeta {
                        account_id: Some(account.clone()),
                        kind: Some(mail_sync::APPEND_DRAFT_KIND.to_string()),
                        source_draft_id: Some(id.clone()),
                        message_id: Some(rfc_id.clone()),
                        ..mail_storage::EnqueueMeta::default()
                    };
                    // Best-effort enqueue: the local draft is saved
                    // either way; a failed enqueue must not lose the
                    // user's autosave (the next save re-enqueues).
                    let _ = storage.enqueue_with_meta(&payload_json, "", &meta);
                }
            }
            Ok(serde_json::json!({ "id": id }))
        }
        "drafts.delete" => {
            #[derive(serde::Deserialize)]
            struct In {
                id: String,
            }
            let in_: In = serde_json::from_value(input.clone()).map_err(|e| invalid(path, e))?;
            let account = draft_account(state, &input, path)?;
            // Resolves the whole draft family (linked local rows, restored
            // snapshots, the server copy and every synced mirror row) so
            // discarding by either the local or the server row id removes
            // all of them.
            remove_draft_everywhere(state, &account, &in_.id, path)?;
            Ok(serde_json::json!({ "success": true }))
        }

        "drafts.deleteRows" => {
            // Drafts-folder single and bulk delete. Rows are thread ids (reply
            // drafts) or a draft's own id (new mail). Deleting a row discards its
            // drafts, local and synced; it must never move the conversation the
            // draft replies to (`mail.delete` is a thread move to the bin).
            #[derive(serde::Deserialize)]
            struct In {
                ids: Vec<String>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            let all_refs = storage
                .list_server_drafts(&account)
                .map_err(|e| engine(path, e))?;
            let mut targets: Vec<String> = Vec::new();
            for row in &in_.ids {
                let mut locals = storage
                    .list_thread_drafts(&account, row)
                    .map_err(|e| engine(path, e))?;
                if let Some(own) = storage
                    .get_draft(&account, row)
                    .map_err(|e| engine(path, e))?
                {
                    if !locals.iter().any(|l| l.id == own.id) {
                        locals.push(own);
                    }
                }
                for r in all_refs
                    .iter()
                    .filter(|r| &r.thread_id == row || &r.message_id == row)
                {
                    if !locals
                        .iter()
                        .any(|l| mail_storage::draft_matches_server_ref(l, r))
                    {
                        targets.push(r.message_id.clone());
                    }
                }
                targets.extend(locals.into_iter().map(|l| l.id));
            }
            targets.sort();
            targets.dedup();
            for id in &targets {
                remove_draft_everywhere(state, &account, id, path)?;
            }
            Ok(serde_json::json!({ "success": true, "count": targets.len(), "ids": targets }))
        }

        // ---------------------------------------------------------- settings
        "settings.get" => {
            // Upstream wraps: every return path is { settings: <UserSettings> }.
            let stored = state
                .storage
                .get_setting("userSettings")
                .map_err(|e| engine(path, e))?;
            let has_stored = stored.is_some();
            let mut settings = stored.unwrap_or_else(default_user_settings);
            // The signature-default marker lives in its own settings key so
            // the frontend settings schema (which strips unknown keys on
            // save) can never drop it.
            let signature_migrated = state
                .storage
                .get_setting("signatureDefaultMigrated")
                .map_err(|e| engine(path, e))?
                .is_some();
            // Legacy-key compat: pre-rename databases stored the signature
            // toggle under the old key; surface it under the current name.
            if let Some(obj) = settings.as_object_mut() {
                if !obj.contains_key("emaylSignature") {
                    if let Some(legacy) = obj.remove("zeroSignature") {
                        obj.insert("emaylSignature".to_string(), legacy);
                    }
                } else {
                    obj.remove("zeroSignature");
                }
                // One-time reset: older builds defaulted the Emayler
                // signature on and persisted `true`, so existing users
                // still carry it. Until the marker exists, force it off
                // once; afterwards never touch the user's choice again.
                if !signature_migrated {
                    obj.insert("emaylSignature".to_string(), serde_json::json!(false));
                }
                // The legacy hosted AI transport stays off. Device AI uses local_ai.
                if let Some(ai) = obj.get_mut("ai").and_then(|v| v.as_object_mut()) {
                    ai.insert("disabled".to_string(), serde_json::json!(true));
                }
            }
            if !signature_migrated {
                state
                    .storage
                    .set_setting("signatureDefaultMigrated", &serde_json::json!(true))
                    .map_err(|e| engine(path, e))?;
                if has_stored {
                    state
                        .storage
                        .set_setting("userSettings", &settings)
                        .map_err(|e| engine(path, e))?;
                }
            }
            if let Ok(id) = state.active_account() {
                let prefs = state.storage.get_setting(&format!("mailPrefs:{id}")).map_err(|e| engine(path, e))?;
                if let Some(prefs) = prefs {
                    for key in ACCOUNT_PREF_KEYS {
                        if let Some(value) = prefs.get(key) {
                            settings[key] = value.clone();
                        }
                    }
                }
            }
            Ok(serde_json::json!({ "settings": settings }))
        }
        "settings.save" => {
            let object @ serde_json::Value::Object(_) = input else {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "expected settings object".into(),
                });
            };
            let _prefs_guard = PREFS_LOCK.lock().await;
            let storage = &*state.storage;
            if let Some(map) = object.as_object() {
                for field in ACCOUNT_PREF_KEYS {
                    if map.get(field).is_some_and(|v| !valid_pref(field, v)) {
                        return Err(IpcError::InvalidInput {
                            procedure: path.into(),
                            message: format!("invalid value for {field}"),
                        });
                    }
                }
            }
            let mut current = storage
                .get_setting("userSettings")
                .map_err(|e| engine(path, e))?
                .unwrap_or_else(default_user_settings);
            let mut object = object;
            if let Ok(id) = state.active_account() {
                let key = format!("mailPrefs:{id}");
                let mut prefs = storage.get_setting(&key).map_err(|e| engine(path, e))?.unwrap_or_else(|| serde_json::json!({}));
                let mut changed = false;
                for field in ACCOUNT_PREF_KEYS {
                    if let Some(value) = object.as_object_mut().and_then(|o| o.remove(field)) {
                        prefs[field] = value;
                        changed = true;
                    }
                }
                if changed {
                    storage.set_setting(&key, &prefs).map_err(|e| engine(path, e))?;
                }
            }
            if let (Some(c), Some(n)) = (current.as_object_mut(), object.as_object()) {
                for (k, v) in n {
                    c.insert(k.clone(), v.clone());
                }
            }
            // This flag controls the old hosted agent, separate from local_ai.
            if let Some(ai) = current.get_mut("ai").and_then(|v| v.as_object_mut()) {
                ai.insert("disabled".to_string(), serde_json::json!(true));
            }
            storage
                .set_setting("userSettings", &current)
                .map_err(|e| engine(path, e))?;
            // An explicit signature choice is the user's, permanently:
            // record the one-time default migration as done so a later
            // settings.get never resets a deliberate opt-in (e.g. when a
            // save lands before any get).
            if object
                .as_object()
                .is_some_and(|o| o.contains_key("emaylSignature"))
            {
                storage
                    .set_setting("signatureDefaultMigrated", &serde_json::json!(true))
                    .map_err(|e| engine(path, e))?;
            }
            Ok(serde_json::json!({ "success": true }))
        }

        // ---------------------------------------------------------- connections
        "connections.list" => {
            let storage = &*state.storage;
            let accounts = storage.list_accounts().map_err(|e| engine(path, e))?;
            // Mock/contract shape: { connections: [...], disconnectedIds: [] }
            // (nav-user.tsx and the connections settings page read .connections).
            Ok(serde_json::json!({
                "connections": accounts.iter().map(connection_wire).collect::<Vec<_>>(),
                "disconnectedIds": accounts
                    .iter()
                    // Only auth/disabled health states count as disconnected.
                    // Transient or per-entry states such as "outbox_degraded"
                    // keep the account connected.
                    .filter(|a| matches!(a.status.as_str(), "auth_failed" | "disabled"))
                    .map(|a| a.id.clone())
                    .collect::<Vec<_>>(),
            }))
        }
        "connections.getDefault" => {
            // Mock returns the wire connection or null when none exists;
            // components gate on data?.id instead of an error state.
            let storage = &*state.storage;
            let accounts = storage.list_accounts().map_err(|e| engine(path, e))?;
            let picked = accounts
                .iter()
                .find(|a| a.is_default)
                .or_else(|| accounts.first());
            Ok(picked
                .map(connection_wire)
                .unwrap_or(serde_json::Value::Null))
        }
        "connections.setDefault" => {
            // Frontend sends { connectionId } (nav-user.tsx, unified-inbox.tsx).
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "id")]
                connection_id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let storage = &*state.storage;
            storage
                .set_default_account(&in_.connection_id)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::Value::Null)
        }
        "connections.syncNow" => {
            let id = input["accountId"].as_str().ok_or_else(|| invalid(path, "Missing account"))?;
            if state.storage.get_account(id).map_err(|e| engine(path, e))?.is_none() {
                return Err(invalid(path, "Unknown account"));
            }
            let result = state.sync.sync_now(id).await.map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({"complete":result.complete}))
        }
        "connections.prefs" => {
            // Per-account preferences for any account, not just the default one.
            let id = input.get("accountId").and_then(|v| v.as_str()).ok_or_else(|| IpcError::InvalidInput {
                procedure: path.into(),
                message: "accountId required".into(),
            })?;
            if !state.storage.list_accounts().map_err(|e| engine(path, e))?.iter().any(|a| a.id == id) {
                return Err(IpcError::InvalidInput { procedure: path.into(), message: "unknown account".into() });
            }
            let prefs = state.storage.get_setting(&format!("mailPrefs:{id}")).map_err(|e| engine(path, e))?.unwrap_or_else(|| serde_json::json!({}));
            let mut out = serde_json::Map::new();
            for key in ACCOUNT_PREF_KEYS {
                if let Some(value) = prefs.get(key) {
                    out.insert(key.to_string(), value.clone());
                }
            }
            Ok(serde_json::Value::Object(out))
        }
        "connections.savePrefs" => {
            let id = input.get("accountId").and_then(|v| v.as_str()).ok_or_else(|| IpcError::InvalidInput {
                procedure: path.into(),
                message: "accountId required".into(),
            })?;
            for field in ACCOUNT_PREF_KEYS {
                if input.get(field).is_some_and(|v| !valid_pref(field, v)) {
                    return Err(IpcError::InvalidInput { procedure: path.into(), message: format!("invalid value for {field}") });
                }
            }
            // Existence is checked inside the lock: a delete that wins the
            // race must not be followed by a write for the dead account.
            let _prefs_guard = PREFS_LOCK.lock().await;
            if !state.storage.list_accounts().map_err(|e| engine(path, e))?.iter().any(|a| a.id == id) {
                return Err(IpcError::InvalidInput { procedure: path.into(), message: "unknown account".into() });
            }
            let key = format!("mailPrefs:{id}");
            let mut prefs = state.storage.get_setting(&key).map_err(|e| engine(path, e))?.unwrap_or_else(|| serde_json::json!({}));
            let mut changed = false;
            for field in ACCOUNT_PREF_KEYS {
                if let Some(value) = input.get(field) {
                    prefs[field] = value.clone();
                    changed = true;
                }
            }
            if changed {
                state.storage.set_setting(&key, &prefs).map_err(|e| engine(path, e))?;
            }
            Ok(serde_json::json!({ "success": true }))
        }
        "connections.details" => {
            let mut details = serde_json::Map::new();
            let mut grants: std::collections::HashMap<String, Vec<String>> = Default::default();
            for account in state.storage.list_accounts().map_err(|e| engine(path, e))? {
                let id = account.id;
                let config = state.storage.get_imap_settings(&id).map_err(|e| engine(path, e))?;
                let host = config.as_ref().map(|c| c.imap_host.as_str()).unwrap_or("IMAP");
                let oauth = config.as_ref().is_some_and(|c| c.auth_method == "xoauth2");
                if oauth {
                    if let Ok(Some(mail_security::secrets::Secret::OAuthRefresh { provider, token })) = state.secrets.get(&id) {
                        if provider == "emayler-grant" {
                            grants.entry(token).or_default().push(id.clone());
                        }
                    }
                }
                let prefs = state.storage.get_setting(&format!("mailPrefs:{id}")).map_err(|e| engine(path, e))?.unwrap_or_default();
                let last = state.storage.get_setting(&format!("lastSync:{id}")).map_err(|e| engine(path, e))?;
                let volume = state.storage.mailbox_volume(&id).ok();
                details.insert(id, serde_json::json!({
                    "volume":volume,
                    "host":host, "oauth":oauth, "lastSync":last, "active": account.is_default,
                    "color":prefs.get("mailboxColor"), "name":prefs.get("mailboxName"),
                    "status": account.status
                }));
            }
            for ids in grants.values().filter(|ids| ids.len() > 1) {
                for id in ids { details[id]["shared"] = serde_json::json!(ids); }
            }
            Ok(serde_json::Value::Object(details))
        }
        "connections.storage" => {
            // Real stored bytes per account (cheap enough for a settings page,
            // but it scans message rows, so it runs off the async threads).
            let storage = state.storage.clone();
            let procedure = path.to_string();
            tokio::task::spawn_blocking(move || -> Result<serde_json::Value, IpcError> {
                let mut out = serde_json::Map::new();
                for account in storage.list_accounts().map_err(|e| engine(&procedure, e))? {
                    let usage = storage.storage_usage(&account.id).map_err(|e| engine(&procedure, e))?;
                    out.insert(account.id, serde_json::json!(usage));
                }
                Ok(serde_json::Value::Object(out))
            })
            .await
            .map_err(|e| engine(path, e))?
        }
        "connections.clearCache" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                account_id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let storage = state.storage.clone();
            let procedure = path.to_string();
            tokio::task::spawn_blocking(move || -> Result<serde_json::Value, IpcError> {
                if storage.get_account(&in_.account_id).map_err(|e| engine(&procedure, e))?.is_none() {
                    return Err(invalid(&procedure, "unknown account"));
                }
                let freed = storage.clear_account_cache(&in_.account_id).map_err(|e| engine(&procedure, e))?;
                Ok(serde_json::json!({ "freedBytes": freed }))
            })
            .await
            .map_err(|e| engine(path, e))?
        }
        "connections.removalSummary" => {
            let account = input.get("accountId").and_then(|id| id.as_str());
            let (accounts, drafts, sends) = state.storage.removal_summary(account)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "accounts": accounts, "drafts": drafts, "sends": sends }))
        }
        "connections.delete" => {
            // Frontend sends { connectionId } (settings connections page).
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "id")]
                connection_id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            // Serialize with the create unit: a delete racing an
            // in-flight reconnect must not be undone by the reconnect's
            // persist (an account row resurrected over a secret that
            // was just deleted).
            let _create_guard = state.create_lock.lock().await;
            if let Ok(Some(account)) = state.storage.get_account(&in_.connection_id) {
                crate::emayler::note_removed(&account.email);
            }
            // Stop the watcher and erase the credential BEFORE dropping rows,
            // so no live loop or orphan secret survives the account.
            state.sync.remove_account_bounded(&in_.connection_id, Duration::from_secs(10)).await;
            detach_grant(state, &in_.connection_id).await;
            if let Err(e) = state.secrets.delete(&in_.connection_id) {
                tracing::warn!(error = %e, "keychain delete failed for removed connection");
            }
            crate::dav::forget(state, &in_.connection_id);
            let _prefs_guard = PREFS_LOCK.lock().await;
            let storage = &*state.storage;
            storage
                .delete_account(&in_.connection_id)
                .map_err(|e| engine(path, e))?;
            if storage.list_accounts().is_ok_and(|a| a.is_empty()) {
                crate::emayler::note_all_removed();
            }
            Ok(serde_json::Value::Null)
        }

        // ---------------------------------------------------------- static defaults
        "categories.defaults" => Ok(serde_json::json!([
            { "id": "Important",  "name": "Important",  "searchValue": "is:important NOT is:sent NOT is:draft", "order": 0, "icon": "Lightning", "isDefault": false },
            { "id": "All Mail",   "name": "All Mail",   "searchValue": "NOT is:draft (is:inbox OR (is:sent AND to:me))", "order": 1, "icon": "Mail", "isDefault": true },
            { "id": "Personal",   "name": "Personal",   "searchValue": "is:personal NOT is:sent NOT is:draft", "order": 2, "icon": "User", "isDefault": false },
            { "id": "Promotions", "name": "Promotions", "searchValue": "is:promotions NOT is:sent NOT is:draft", "order": 3, "icon": "Tag", "isDefault": false },
            { "id": "Updates",    "name": "Updates",    "searchValue": "is:updates NOT is:sent NOT is:draft", "order": 4, "icon": "Bell", "isDefault": false },
            { "id": "Unread",     "name": "Unread",      "searchValue": "is:unread NOT is:sent NOT is:draft", "order": 5, "icon": "ScanEye", "isDefault": false }
        ])),
        "labels.create" => {
            // UI/mock input { name, color? } (label-dialog.tsx,
            // settings labels page). Mock returns undefined after
            // pushing {id: "label-…", type: "user"}; the engine returns
            // the persisted label in labels.list item shape, which the
            // UI ignores (it refetches labels.list on success).
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ColorIn {
                background_color: String,
                text_color: String,
            }
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                name: String,
                #[serde(default)]
                color: Option<ColorIn>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let name = in_.name.trim().to_string();
            if name.is_empty() {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "label name must not be empty".into(),
                });
            }
            let account = state.active_account()?;
            let storage = &*state.storage;
            // Idempotent by (account, name), like upstream keyword
            // creation: re-creating an existing name returns it instead
            // of violating the UNIQUE(account_id, name) constraint.
            let existing = storage
                .list_labels(&account)
                .map_err(|e| engine(path, e))?
                .into_iter()
                .find(|label| label.name.eq_ignore_ascii_case(&name));
            if existing.is_some() {
                return Ok(serde_json::Value::Null);
            }
            storage
                .upsert_label(&mail_storage::LabelRecord {
                    // Local-first labels: deliberately NOT an IMAP CREATE.
                    // Server-side labels in this engine are keyword-backed
                    // (K_ ids discovered at sync); creating a mailbox here
                    // would resurrect it as a folder (F_) at the next sync.
                    // User labels organize locally via thread_labels.
                    id: format!("label-{}", unique_id()),
                    account_id: account,
                    name,
                    color: in_.color.map(|color| mail_core::LabelColor {
                        background_color: color.background_color,
                        text_color: color.text_color,
                    }),
                    r#type: "user".to_string(),
                    created_at: String::new(),
                    updated_at: String::new(),
                })
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::Value::Null)
        }
        "labels.update" => {
            // UI/mock input { id, name, color?, type? } (settings page
            // sends {id, name, color}). Rename + recolor persist through
            // upsert_label. Mailbox-derived F_ labels have no persistent
            // row yet; updating one creates a persistent shadow row with
            // the same id, which labels.list then prefers over the
            // mailbox fallback.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ColorIn {
                background_color: String,
                text_color: String,
            }
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                id: String,
                name: String,
                #[serde(default, alias = "type")]
                label_type: Option<String>,
                #[serde(default)]
                color: Option<ColorIn>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            let mut record = match storage
                .get_label(&in_.id)
                .map_err(|e| engine(path, e))?
                .filter(|label| label.account_id == account)
            {
                Some(existing) => existing,
                None => {
                    let mailbox_record = in_.id.strip_prefix("F_").and_then(|mailbox_id| {
                        storage
                            .get_mailbox(mailbox_id)
                            .ok()
                            .flatten()
                            .filter(|mailbox| mailbox.account_id == account)
                    });
                    match mailbox_record {
                        Some(mailbox) => mail_storage::LabelRecord {
                            id: in_.id.clone(),
                            account_id: account.clone(),
                            name: mailbox.name.clone(),
                            color: None,
                            r#type: "user".to_string(),
                            created_at: String::new(),
                            updated_at: String::new(),
                        },
                        None => return Err(engine(path, format!("label not found: {}", in_.id))),
                    }
                }
            };
            let name = in_.name.trim().to_string();
            if name.is_empty() {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "label name must not be empty".into(),
                });
            }
            record.name = name;
            if let Some(color) = in_.color {
                record.color = Some(mail_core::LabelColor {
                    background_color: color.background_color,
                    text_color: color.text_color,
                });
            }
            if let Some(label_type) = &in_.label_type {
                let lowered = label_type.trim().to_ascii_lowercase();
                if lowered != "user" && lowered != "system" {
                    return Err(IpcError::InvalidInput {
                        procedure: path.into(),
                        message: format!("unsupported label type {label_type:?}"),
                    });
                }
                record.r#type = lowered;
            }
            storage.upsert_label(&record).map_err(|e| engine(path, e))?;
            Ok(serde_json::Value::Null)
        }
        "labels.delete" => {
            // UI/mock input { id }. Deleting also drops every
            // thread_labels membership for the label (storage layer).
            // Unknown ids are an idempotent no-op, like the mock.
            #[derive(serde::Deserialize)]
            struct In {
                id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            storage
                .delete_label(&account, &in_.id)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::Value::Null)
        }
        "labels.list" => {
            // Mock/contract shape: system labels are {id, name: id, type:
            // "system"} (hooks/use-labels.ts filters on type); non-special
            // IMAP mailboxes surface as user labels with a color object.
            let account = state.active_account()?;
            let storage = &*state.storage;
            let mailboxes = storage
                .list_mailboxes(&account)
                .map_err(|e| engine(path, e))?;
            let persistent = storage.list_labels(&account).map_err(|e| engine(path, e))?;
            let mut labels: Vec<serde_json::Value> = [
                "INBOX",
                "SENT",
                "DRAFT",
                "SPAM",
                "TRASH",
                "IMPORTANT",
                "STARRED",
                "UNREAD",
            ]
            .iter()
            .map(|id| serde_json::json!({ "id": id, "name": id, "type": "system" }))
            .collect();
            // Persistent labels (labels.create) merge after the static
            // system set, ahead of mailbox-derived fallbacks.
            for label in &persistent {
                if labels
                    .iter()
                    .any(|existing| existing["id"].as_str() == Some(label.id.as_str()))
                {
                    continue;
                }
                labels.push(label_wire(label));
            }
            for mb in &mailboxes {
                if mb.special_use.is_some() {
                    continue; // system folders already listed
                }
                let mailbox_label_id = format!("F_{}", mb.id);
                // A persistent shadow row (labels.update on an F_ label)
                // wins over the mailbox-derived entry with the same id.
                if labels
                    .iter()
                    .any(|existing| existing["id"].as_str() == Some(mailbox_label_id.as_str()))
                {
                    continue;
                }
                labels.push(serde_json::json!({
                    "id": mailbox_label_id,
                    "name": mb.name,
                    "type": "user",
                    "color": { "backgroundColor": "", "textColor": "" },
                }));
            }
            Ok(serde_json::json!(labels))
        }

        // ---------------------------------------------------------- content processing
        "mail.processEmailContent" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                html: String,
                #[allow(dead_code)]
                should_load_images: bool,
                #[allow(dead_code)]
                theme: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            // Stage-1 sanitize (docs/SECURITY_MODEL.md): runs in the engine, not the webview.
            // Stage-2 (theme remap + image blocking) remains a client-side concern by
            // upstream design; hasBlockedImages reflects remote-image presence.
            let sanitized =
                mail_security::sanitize::preprocess_email_html(&in_.html).map_err(|e| {
                    IpcError::Engine {
                        procedure: path.into(),
                        message: e.to_string(),
                    }
                })?;
            Ok(serde_json::json!({
                "processedHtml": sanitized.html,
                "hasBlockedImages": sanitized.has_remote_images && !in_.should_load_images,
            }))
        }

        // ---------------------------------------------------------- imap connections
        "connections.imap.enabled" => Ok(serde_json::json!({ "enabled": true })),
        "connections.imap.create" => {
            let in_: ImapInput = serde_json::from_value(input).map_err(|e| invalid(path, e))?;

            save_imap(state, path, in_, None, None).await
        }

        // ---------------------------------------------------------- smtp/imap connection test
        "connections.imap.test" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ServerIn {
                host: String,
                port: u16,
                security: String,
                username: String,
            }
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                /// Upstream's test input includes the email; validation
                /// mirrors imap.create (shared helper) before any connect.
                email: String,
                password: String,
                imap: ServerIn,
                smtp: ServerIn,
                #[allow(dead_code)]
                name: Option<String>,
                #[allow(dead_code)]
                server_saves_sent: Option<bool>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            validate_connection_inputs(
                path,
                &in_.email,
                Some(&in_.password),
                &[
                    (
                        "imap",
                        &in_.imap.host,
                        in_.imap.port,
                        &in_.imap.security,
                        &in_.imap.username,
                    ),
                    (
                        "smtp",
                        &in_.smtp.host,
                        in_.smtp.port,
                        &in_.smtp.security,
                        &in_.smtp.username,
                    ),
                ],
            )?;

            let tls = imap_tls_mode;

            // IMAP: real connect + login (validates credentials).
            let imap_result = mail_protocol::imap::ImapConnection::connect(
                &in_.imap.host,
                in_.imap.port,
                tls(&in_.imap.security),
                &in_.imap.username,
                &mail_protocol::imap::AuthSecret::Password(in_.password.clone()),
            )
            .await;
            let imap = match imap_result {
                Ok(_) => serde_json::json!({ "ok": true }),
                Err(e) => {
                    let mut obj = serde_json::Map::new();
                    obj.insert("ok".into(), serde_json::json!(false));
                    obj.insert(
                        "error".into(),
                        serde_json::json!(redact_transport(&e.to_string())),
                    );
                    if matches!(e, mail_protocol::error::ProtocolError::Auth(_)) {
                        obj.insert("kind".into(), serde_json::json!("auth"));
                    }
                    serde_json::Value::Object(obj)
                }
            };

            // SMTP: reachability + TLS (credentials validate at send time).
            let smtp_security = match in_.smtp.security.as_str() {
                "starttls" => mail_protocol::smtp::SmtpSecurity::StartTls,
                #[cfg(feature = "dev-greenmail")]
                "plain" => mail_protocol::smtp::SmtpSecurity::PlainAllowedForTests,
                _ => mail_protocol::smtp::SmtpSecurity::Tls,
            };
            let smtp_result =
                mail_protocol::smtp::test_connection(&in_.smtp.host, in_.smtp.port, smtp_security)
                    .await;
            let smtp = match smtp_result {
                Ok(()) => serde_json::json!({ "ok": true }),
                Err(e) => {
                    let mut obj = serde_json::Map::new();
                    obj.insert("ok".into(), serde_json::json!(false));
                    obj.insert(
                        "error".into(),
                        serde_json::json!(redact_transport(&e.to_string())),
                    );
                    if matches!(e, mail_protocol::error::ProtocolError::Auth(_)) {
                        obj.insert("kind".into(), serde_json::json!("auth"));
                    }
                    serde_json::Value::Object(obj)
                }
            };

            Ok(serde_json::json!({ "imap": imap, "smtp": smtp }))
        }

        // ---------------------------------------------------------- provider discovery
        "connections.imap.discover" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                email: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let email = in_.email.trim().to_lowercase();
            if !email.contains('@') {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "invalid email".into(),
                });
            }
            let local_part = email.split('@').next().unwrap_or_default().to_string();
            let suggestions = mail_protocol::discovery::discover(&email)
                .await
                .map_err(|e| IpcError::Engine {
                    procedure: path.into(),
                    message: redact_transport(&e.to_string()),
                })?;
            let wire_security = |s: mail_protocol::discovery::DiscoverySecurity| match s {
                mail_protocol::discovery::DiscoverySecurity::Tls => "tls",
                mail_protocol::discovery::DiscoverySecurity::StartTls => "starttls",
                mail_protocol::discovery::DiscoverySecurity::Plain => "plain",
            };
            // Contract discover output is ONE object (imap-form reads
            // result.imap/result.smtp/result.serverSavesSent directly).
            // source is limited to preset|autoconfig|srv|guess upstream.
            let source = |s: mail_protocol::discovery::SuggestionSource| match s {
                mail_protocol::discovery::SuggestionSource::Preset
                | mail_protocol::discovery::SuggestionSource::MxPreset => "preset",
                mail_protocol::discovery::SuggestionSource::Autoconfig
                | mail_protocol::discovery::SuggestionSource::MsAutodiscover => "autoconfig",
                mail_protocol::discovery::SuggestionSource::Srv => "srv",
                mail_protocol::discovery::SuggestionSource::Guess
                | mail_protocol::discovery::SuggestionSource::Manual => "guess",
            };
            // Production builds never offer plaintext endpoints (T13): pick
            // the first fully-TLS suggestion; dev-greenmail keeps upstream
            // first-hit behavior for local test servers.
            #[cfg(not(feature = "dev-greenmail"))]
            let first_secure = suggestions
                .iter()
                .find(|s| !s.imap.insecure && !s.smtp.insecure);
            #[cfg(feature = "dev-greenmail")]
            let first_secure = suggestions.first();
            match first_secure {
                Some(s) => {
                    let username = match s.username_mode {
                        mail_protocol::discovery::UsernameMode::LocalPart => local_part.clone(),
                        mail_protocol::discovery::UsernameMode::Email => email.clone(),
                    };
                    let username_mode = match s.username_mode {
                        mail_protocol::discovery::UsernameMode::LocalPart => "localpart",
                        mail_protocol::discovery::UsernameMode::Email => "email",
                    };
                    Ok(serde_json::json!({
                        "source": source(s.source),
                        "provider": s.label,
                        "imap": { "host": s.imap.host, "port": s.imap.port, "security": wire_security(s.imap.security), "username": username },
                        "smtp": { "host": s.smtp.host, "port": s.smtp.port, "security": wire_security(s.smtp.security), "username": username },
                        "username": username_mode,
                        "serverSavesSent": s.server_saves_sent,
                    }))
                }
                None => {
                    let domain = email.split('@').nth(1).unwrap_or("example.com").to_string();
                    Ok(serde_json::json!({
                        "source": "guess",
                        "imap": { "host": format!("imap.{domain}"), "port": 993, "security": "tls", "username": email },
                        "smtp": { "host": format!("smtp.{domain}"), "port": 465, "security": "tls", "username": email },
                        "username": "email",
                        "serverSavesSent": false,
                    }))
                }
            }
        }

        "connections.imap.settings" => {
            // Frontend sends { connectionId } and feeds the result straight
            // into ImapConnectionForm as its initial values.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "id")]
                connection_id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let storage = &*state.storage;
            let account = storage
                .get_account(&in_.connection_id)
                .map_err(|e| engine(path, e))?
                .ok_or_else(|| {
                    engine(path, format!("connection not found: {}", in_.connection_id))
                })?;
            let settings = storage
                .get_imap_settings(&in_.connection_id)
                .map_err(|e| engine(path, e))?
                .ok_or_else(|| {
                    engine(
                        path,
                        format!(
                            "imap settings not found for connection: {}",
                            in_.connection_id
                        ),
                    )
                })?;
            let status = if account.status == "active" {
                "connected".to_string()
            } else {
                account.status.clone()
            };
            Ok(serde_json::json!({
                "email": account.email,
                "name": account.name,
                "authMethod": settings.auth_method,
                "oauthProvider": if settings.auth_method=="xoauth2" {Some("emayler")} else {None},
                "status": status,
                "serverSavesSent": settings.server_saves_sent,
                "imap": {
                    "host": settings.imap_host,
                    "port": settings.imap_port,
                    "security": settings.imap_security,
                    "username": settings.imap_username,
                },
                "smtp": {
                    "host": settings.smtp_host,
                    "port": settings.smtp_port,
                    "security": settings.smtp_security,
                    "username": settings.smtp_username,
                },
            }))
        }
        "mail.getEmailAliases" => {
            // Defaults to the active account; the Accounts page asks per card.
            let account_id = match input.get("accountId").and_then(|v| v.as_str()) {
                Some(id) => id.to_string(),
                None => state.active_account()?,
            };
            let storage = &*state.storage;
            let account = storage
                .get_account(&account_id)
                .map_err(|e| engine(path, e))?
                .ok_or_else(|| engine(path, "active account vanished".to_string()))?;
            let mut alias = serde_json::Map::new();
            alias.insert("email".into(), serde_json::json!(account.email));
            if let Some(name) = &account.name {
                alias.insert("name".into(), serde_json::json!(name));
            }
            alias.insert("primary".into(), serde_json::json!(true));
            let mut rows = vec![];
            if let Some(provider) = storage
                .get_imap_settings(&account_id)
                .map_err(|e| engine(path, e))?
                .and_then(|s| mail_sync::aliases::provider(&s, &account.email))
            {
                alias.insert("aliasProvider".into(), serde_json::json!(provider));
                alias.insert("accountId".into(), serde_json::json!(account_id));
                for entry in mail_sync::aliases::list(storage, &account_id, &account.email)
                    .map_err(|e| engine(path, e))?
                {
                    rows.push(serde_json::json!({"email":entry.email,"primary":false,"expiresAt":entry.expires_at}));
                }
            }
            rows.insert(0, serde_json::Value::Object(alias));
            Ok(serde_json::Value::Array(rows))
        }
        "mail.getMessageAttachments" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                message_id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            let record = storage
                .get_message_for_account(&account, &in_.message_id)
                .map_err(|e| engine(path, e))?;
            match record {
                Some(record) => {
                    let blob = storage.get_blob(&record.id).map_err(|e| engine(path, e))?;
                    let parsed = record
                        .to_parsed_message(blob.as_ref())
                        .map_err(|e| engine(path, e))?;
                    let mut stored_attachments = parsed.attachments.unwrap_or_default();
                    // Header-only ingest (oversized messages) strips bodies:
                    // fall back to a live IMAP fetch so downloads still work.
                    let bodies_missing = stored_attachments
                        .iter()
                        .any(|a| a.body.is_empty() && a.size > 0);
                    if bodies_missing {
                        match fetch_attachments_via_imap(state, &record).await {
                            Ok(Some(fetched)) if !fetched.is_empty() => {
                                stored_attachments = fetched;
                            }
                            Ok(_) => {}
                            Err(message) => {
                                return Err(IpcError::Engine {
                                    procedure: path.into(),
                                    message,
                                });
                            }
                        }
                    }
                    let attachments: Vec<serde_json::Value> = stored_attachments
                        .iter()
                        .map(|a| {
                            serde_json::json!({
                                "filename": a.filename,
                                "mimeType": a.mime_type,
                                "size": a.size,
                                "attachmentId": a.attachment_id,
                                "headers": a.headers.iter().map(|h| serde_json::json!({
                                    "name": h.name.clone().unwrap_or_default(),
                                    "value": h.value.clone().unwrap_or_default(),
                                })).collect::<Vec<_>>(),
                                "body": a.body,
                            })
                        })
                        .collect();
                    Ok(serde_json::json!(attachments))
                }
                None => Ok(serde_json::json!([])),
            }
        }
        "mail.getOriginal" => {
            // { messageId } -> { raw }: the untouched message, base64, or
            // null when neither this Mac nor the server has it.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                message_id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            let record = storage
                .get_message_for_account(&account, &in_.message_id)
                .map_err(|e| engine(path, e))?;
            let Some(record) = record else {
                return Ok(serde_json::json!({ "raw": null }));
            };
            let stored = storage
                .get_blob(&record.id)
                .map_err(|e| engine(path, e))?
                .and_then(|blob| blob.raw_mime)
                .filter(|raw| !raw.is_empty());
            let raw = match stored {
                Some(raw) => Some(raw),
                None => fetch_raw_via_imap(state, &record, ATTACHMENT_FETCH_TIMEOUT)
                    .await
                    .map_err(|message| IpcError::Engine {
                        procedure: path.into(),
                        message,
                    })?,
            };
            use base64::Engine as _;
            Ok(serde_json::json!({
                "raw": raw.map(|raw| base64::engine::general_purpose::STANDARD.encode(raw)),
            }))
        }
        "bimi.getByEmail" => {
            // BimiAvatar tolerates errors via its fallback image, but the
            // mock contract is a successful empty record; returning it
            // avoids a retry storm on every list row.
            #[derive(serde::Deserialize)]
            struct In {
                email: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let domain = in_.email.split('@').nth(1).unwrap_or("").to_string();
            Ok(serde_json::json!({ "domain": domain, "bimiRecord": null, "logo": null }))
        }
        "bimi.getByDomain" => {
            #[derive(serde::Deserialize)]
            struct In {
                domain: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            Ok(serde_json::json!({ "domain": in_.domain, "bimiRecord": null, "logo": null }))
        }

        // ---------------------------------------------------------- send (offline outbox)
        "mail.send" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Recipient {
                #[allow(dead_code)]
                name: Option<String>,
                email: String,
            }
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ForwardRef {
                filename: String,
                size: Option<u64>,
            }
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                to: Vec<Recipient>,
                subject: String,
                message: String,
                cc: Option<Vec<Recipient>>,
                bcc: Option<Vec<Recipient>>,
                thread_id: Option<String>,
                reply_to_message_id: Option<String>,
                from_email: Option<String>,
                draft_id: Option<String>,
                #[allow(dead_code)]
                is_forward: Option<bool>,
                #[serde(default)]
                attachments: Vec<mail_core::DraftAttachment>,
                #[serde(default)]
                headers: std::collections::HashMap<String, String>,
                original_message: Option<String>,
                #[serde(default)]
                forward_attachments: Vec<ForwardRef>,
                /// Account the message was composed from, captured when
                /// Send was pressed. Wins over the active account, so
                /// switching the sidebar never changes who sends.
                account_id: Option<String>,
                /// Undo-send window in seconds (0/absent = send now).
                send_delay_seconds: Option<u64>,
                /// Scheduled send time (ISO 8601). Wins over the undo window.
                send_at: Option<String>,
            }

            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            if in_.to.is_empty() {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "at least one recipient required".into(),
                });
            }
            let account = match in_.account_id.as_deref().map(str::trim) {
                Some(id) if !id.is_empty() => {
                    state
                        .storage
                        .get_account(id)
                        .map_err(|e| engine(path, e))?
                        .ok_or_else(|| IpcError::InvalidInput {
                            procedure: path.into(),
                            message: "sending account no longer exists".into(),
                        })?;
                    id.to_string()
                }
                _ => state.active_account()?,
            };
            let to: Vec<mail_core::Participant> = in_
                .to
                .iter()
                .map(|r| mail_core::Participant {
                    name: r.name.clone(),
                    email: r.email.clone(),
                })
                .collect();
            let map = |rs: &Option<Vec<Recipient>>| {
                rs.as_ref().map(|v| {
                    v.iter()
                        .map(|r| mail_core::Participant {
                            name: r.name.clone(),
                            email: r.email.clone(),
                        })
                        .collect()
                })
            };

            // Reply threading: resolve In-Reply-To/References from the thread.
            // Fetch failure is logged and degrades to no threading headers
            // (never a panic, never a silent empty-thread default).
            let thread_opt: Option<ThreadResponse> = match &in_.thread_id {
                Some(thread_id) => match state.storage.get_thread(&account, thread_id) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        tracing::warn!(error = %e, thread = %thread_id, "send: thread fetch failed; sending without threading headers");
                        None
                    }
                },
                None => None,
            };
            let (in_reply_to, references) = match (&in_.thread_id, &in_.reply_to_message_id) {
                (Some(_), _) => match thread_opt.as_ref() {
                    Some(thread) => {
                        let target = if let Some(reply_id) = &in_.reply_to_message_id {
                            thread.messages.iter().find(|m| &m.id == reply_id)
                        } else {
                            thread
                                .messages
                                .iter()
                                .rev()
                                .find(|m| m.is_draft != Some(true))
                        };
                        match target {
                            Some(msg) => {
                                let msg_id = msg.message_id.clone();
                                let refs = match (&msg.references, &msg_id) {
                                    (Some(r), Some(mid)) => Some(format!("{r} {mid}")),
                                    (Some(r), None) => Some(r.clone()),
                                    (None, Some(mid)) => Some(mid.clone()),
                                    (None, None) => None,
                                };
                                (msg_id, refs)
                            }
                            None => (None, None),
                        }
                    }
                    None => (None, None),
                },
                (None, Some(reply_id)) => {
                    // Fallback: the id alone may be the provider message id.
                    (Some(reply_id.clone()), None)
                }
                _ => (None, None),
            };

            // Explicit composer headers (reply-composer sends In-Reply-To /
            // References) win over thread resolution when non-empty.
            let header_val = |keys: &[&str]| {
                keys.iter()
                    .find_map(|k| in_.headers.get(*k).filter(|v| !v.trim().is_empty()))
                    .cloned()
            };
            let in_reply_to = header_val(&["In-Reply-To", "in-reply-to"]).or(in_reply_to);
            let references = header_val(&["References", "references"]).or(references);

            // Replies/forwards carry the quoted original as its own field;
            // append it to the body so the Sent copy shows what was quoted.
            // Strip any nested full-document wrapper an older client may
            // have embedded (breaks recipients' quote detection verbatim).
            let cleaned_original = in_
                .original_message
                .as_deref()
                .map(mail_protocol::mime::strip_document_wrapper)
                .filter(|s| !s.trim().is_empty());
            let mut body_html = in_.message.clone();
            if let Some(original) = &cleaned_original {
                body_html.push_str(original);
            }
            // Plain-text alternative: replies quote the original with "> "
            // prefixes under the attribution line; forwards keep the
            // forwarded header block unquoted (Gmail parity).
            let body_text = mail_protocol::mime::build_plain_text_body(
                &in_.message,
                cleaned_original.as_deref(),
                in_.is_forward.unwrap_or(false),
            );

            // Forwarded original attachments are referenced by name/size;
            // resolve their bodies from the source thread messages.
            let mut attachments = in_.attachments.clone();
            if !in_.forward_attachments.is_empty() {
                if let Some(thread) = &thread_opt {
                    for want in &in_.forward_attachments {
                        let found = thread.messages.iter().rev().find_map(|m| {
                            m.attachments.as_ref().and_then(|list| {
                                list.iter().find(|a| {
                                    a.filename == want.filename
                                        && want.size.map(|s| s == a.size).unwrap_or(true)
                                })
                            })
                        });
                        if let Some(a) = found {
                            attachments.push(mail_core::DraftAttachment {
                                name: a.filename.clone(),
                                r#type: a.mime_type.clone(),
                                size: a.size,
                                last_modified: 0,
                                base64: a.body.clone(),
                            });
                        }
                    }
                }
            }

            // Stable identity assigned once at enqueue: every delivery
            // attempt rebuilds byte-identical mail (same Message-ID/
            // Date/boundaries), so retries after an ambiguous SMTP
            // outcome resubmit the same message, never a fresh one.
            let primary = state
                .storage
                .get_account(&account)
                .map_err(|e| engine(path, e))?
                .ok_or_else(|| engine(path, "Missing sending account"))?
                .email;
            let sender_email = mail_sync::aliases::resolve(
                &state.storage,
                &account,
                &primary,
                in_.from_email.as_deref(),
            )
            .map_err(|e| invalid(path, e))?;
            let message_id = mail_protocol::mime::generate_message_id(&sender_email);
            // A scheduled send leaves the Date header empty: the outbox worker
            // stamps it (and persists it for byte-identical retries) when the
            // message is really delivered, not when it was scheduled.
            let scheduled_requested = in_
                .send_at
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            let date = enqueue_date(scheduled_requested);
            let message = mail_core::OutgoingMessage {
                from_email: Some(sender_email),
                to,
                cc: map(&in_.cc),
                bcc: map(&in_.bcc),
                subject: in_.subject.clone(),
                body_text,
                body_html,
                attachments,
                in_reply_to,
                references,
                thread_id: in_.thread_id.clone(),
                message_id: Some(message_id.clone()),
                date,
            };

            // A retained/reopened draft must not enqueue a second live
            // send: if this draft already has a queued/sending/failed/
            // uncertain entry, the user recovers via outbox.retry /
            // outbox.restoreDraft instead of sending again.
            if let Some(draft_id) = &in_.draft_id {
                if !draft_id.trim().is_empty() {
                    let live = state
                        .storage
                        .find_live_entry_for_draft(&account, draft_id)
                        .map_err(|e| engine(path, e))?;
                    if let Some(existing) = live {
                        return Err(IpcError::InvalidInput {
                            procedure: path.into(),
                            message: format!(
                                "draft already has a {} outbox entry (id {}); \
                                 retry or restore it from Outbox instead of sending again",
                                existing.state, existing.id
                            ),
                        });
                    }
                }
            }

            // Snapshot the editable draft at enqueue (the stored draft
            // payload when present, else reconstructed from the
            // outgoing message) so a failed send can be restored with
            // attachments even if the draft row later disappears.
            let draft_snapshot_json = {
                let from_row = in_
                    .draft_id
                    .as_deref()
                    .filter(|d| !d.trim().is_empty())
                    .and_then(|d| {
                        let mut row = state.storage.get_draft(&account, d).ok().flatten()?;
                        // Forwarded originals live only in the resolved message,
                        // not in the autosaved draft row. Fold them into the row
                        // (and so the snapshot) so Edit/Cancel of a scheduled or
                        // failed forward keeps them; row and snapshot stay equal,
                        // so the enqueue still consumes the row.
                        if !in_.forward_attachments.is_empty() && !message.attachments.is_empty() {
                            row.payload.attachments = Some(message.attachments.clone());
                            state.storage.upsert_draft(&row).ok()?;
                        }
                        serde_json::to_string(&row.payload).ok()
                    });
                match from_row {
                    Some(json) => Some(json),
                    None => {
                        let join = |list: &Option<Vec<mail_core::Participant>>| {
                            list.as_ref().map(|v| {
                                v.iter()
                                    .map(|p| p.email.clone())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            })
                        };
                        let snapshot = mail_core::CreateDraftData {
                            to: message
                                .to
                                .iter()
                                .map(|p| p.email.clone())
                                .collect::<Vec<_>>()
                                .join(", "),
                            cc: join(&message.cc),
                            bcc: join(&message.bcc),
                            subject: message.subject.clone(),
                            message: message.body_html.clone(),
                            attachments: if message.attachments.is_empty() {
                                None
                            } else {
                                Some(message.attachments.clone())
                            },
                            id: in_.draft_id.clone(),
                            thread_id: message.thread_id.clone(),
                            from_email: message.from_email.clone(),
                            in_reply_to: message.in_reply_to.clone(),
                            references: message.references.clone(),
                            reply_to_message_id: in_.reply_to_message_id.clone(),
                            is_forward: in_.is_forward,
                            is_emayl_suggestion: None,
                        };
                        serde_json::to_string(&snapshot).ok()
                    }
                }
            };

            // Resolve the draft's whole family now: the local rows are deleted
            // inside the enqueue transaction, the server copy afterwards.
            let consumed_draft = in_
                .draft_id
                .as_deref()
                .filter(|d| !d.trim().is_empty())
                .map(|d| {
                    state
                        .storage
                        .draft_family(&account, d)
                        .map(|family| (d.to_string(), family))
                        .map_err(|e| engine(path, e))
                })
                .transpose()?;
            // Hold deadline, computed once and rounded UP to the next whole
            // second so the worker can never release before the countdown the
            // user sees ends; the client drives its countdown from it.
            let scheduled_at = match in_.send_at.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => Some(
                    scheduled_send_time(raw, mail_storage::parse_iso8601_seconds(&mail_storage::now_iso8601()).unwrap_or(0))
                        .map_err(|message| IpcError::InvalidInput {
                            procedure: path.into(),
                            message,
                        })?,
                ),
                None => None,
            };
            let send_delay = if scheduled_at.is_some() {
                0
            } else {
                in_.send_delay_seconds.unwrap_or(0).min(MAX_SEND_DELAY_SECONDS)
            };
            let hold_until = scheduled_at.clone().or_else(|| {
                (send_delay > 0).then(|| {
                    mail_storage::format_iso8601_utc(
                        mail_storage::parse_iso8601_seconds(&mail_storage::now_iso8601())
                            .unwrap_or(0)
                            + send_delay as i64
                            + 1,
                    )
                })
            });
            // Queue via the offline outbox; the SyncManager's outbox loop
            // delivers with retry/backoff and APPENDs to Sent.
            let payload = mail_sync::OutboxPayload {
                account_id: Some(account.clone()),
                source_draft_id: in_.draft_id.clone(),
                message,
            };
            let payload_json = serde_json::to_string(&payload).map_err(|e| invalid(path, e))?;
            // connections.delete removes the account under PREFS_LOCK; holding it
            // across the re-check and the enqueue means a send can't leave an
            // outbox row behind for an account deleted in between.
            let _prefs_guard = PREFS_LOCK.lock().await;
            if state
                .storage
                .get_account(&account)
                .map_err(|e| engine(path, e))?
                .is_none()
            {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "account no longer exists".into(),
                });
            }
            let outbox_id = state
                .storage
                .enqueue_with_meta(
                    &payload_json,
                    "",
                    &mail_storage::EnqueueMeta {
                        account_id: Some(account.clone()),
                        kind: Some("send".to_string()),
                        source_draft_id: in_.draft_id.clone(),
                        message_id: Some(message_id),
                        draft_snapshot_json,
                        // Undo window: persisted as a `held` outbox row; the
                        // outbox worker releases and delivers it.
                        hold_until: hold_until.clone(),
                        scheduled: scheduled_at.is_some(),
                        // Consumed atomically with the enqueue.
                        consume_drafts: consumed_draft
                            .as_ref()
                            .map(|(id, family)| send_consumable_drafts(state, &account, id, family))
                            .unwrap_or_default(),
                    },
                )
                .map_err(|e| match e {
                    // Authoritative transactional dedupe (concurrent
                    // submits from one draft): caller-visible refusal.
                    mail_storage::StorageError::InvalidInput(message) => IpcError::InvalidInput {
                        procedure: path.into(),
                        message,
                    },
                    other => engine(path, other),
                })?;
            // Consume the source draft at queue time (native3 ghost draft):
            // its local rows were deleted in the enqueue transaction above (the
            // enqueue snapshot keeps a failed send restorable from Outbox). The
            // server-copy removal is best-effort: the outbox row is committed and
            // owned by the worker, so a failure here must not fail the send.
            if let Some((draft_id, family)) = &consumed_draft {
                if let Err(err) = remove_draft_server_copy(state, &account, draft_id, family, path)
                {
                    tracing::warn!(error = ?err, "source draft server-copy cleanup failed after enqueue");
                }
            }
            Ok(serde_json::json!({
                "success": true,
                "outboxId": outbox_id,
                "holdUntil": hold_until,
                "sendDelaySeconds": send_delay,
                "scheduledFor": scheduled_at,
            }))
        }
        "outbox.undoSend" => {
            // Input { accountId, id } -> { draftId }. Only a send still in
            // its undo window (state held) can be undone; once the worker
            // has released it this is refused ("too late").
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                id: serde_json::Value,
            }
            let in_: In = serde_json::from_value(input.clone()).map_err(|e| invalid(path, e))?;
            let id = outbox_id_from(&in_.id, path)?;
            let account = outbox_account(state, &input, path)?;
            let draft_id = state
                .storage
                .undo_held_send(&account, id)
                .map_err(|e| outbox_storage_error(path, e))?;
            Ok(serde_json::json!({ "draftId": draft_id }))
        }
        "outbox.takeScheduledLate" => {
            // Count of scheduled sends that went out after their time since the
            // last call (OpenMayl was closed or asleep); announced once.
            // Release anything already due first, so the count is complete even if the
            // outbox worker has not ticked yet since launch.
            state.storage.release_due_held("").map_err(|e| engine(path, e))?;
            let count = state
                .storage
                .take_scheduled_late()
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "count": count }))
        }
        "outbox.sendNow" => {
            // Input { accountId, id }: ends the undo window immediately.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                id: serde_json::Value,
            }
            let in_: In = serde_json::from_value(input.clone()).map_err(|e| invalid(path, e))?;
            let id = outbox_id_from(&in_.id, path)?;
            let account = outbox_account(state, &input, path)?;
            state
                .storage
                .release_held_entry(&account, id)
                .map_err(|e| outbox_storage_error(path, e))?;
            Ok(serde_json::json!({ "success": true }))
        }

        // ---------------------------------------------------------- outbox recovery
        "outbox.list" => {
            // Input { accountId }; returns recovery-relevant entries
            // for that account only (queued/sending/failed/uncertain;
            // dead reported as failed). See outbox_wire.
            let account = outbox_account(state, &input, path)?;
            let entries = state
                .storage
                .list_outbox_for_account(&account)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!(entries
                .iter()
                .map(outbox_wire)
                .collect::<Vec<_>>()))
        }
        "outbox.retry" => {
            // Input { accountId, id, acknowledgeUncertain? }. Explicit
            // retry from failed/dead/uncertain; an uncertain entry only
            // requeues when acknowledgeUncertain is true (the panel sets
            // it solely from its duplicate-delivery confirmation), so a
            // stale failed UI cannot acknowledge a possible duplicate by
            // accident. Missing flag defaults to false; the stable
            // Message-ID is reused.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                id: serde_json::Value,
                #[serde(default)]
                acknowledge_uncertain: bool,
            }
            let in_: In = serde_json::from_value(input.clone()).map_err(|e| invalid(path, e))?;
            let id = outbox_id_from(&in_.id, path)?;
            let account = outbox_account(state, &input, path)?;
            state
                .storage
                .retry_outbox_entry(&account, id, in_.acknowledge_uncertain)
                .map_err(|e| outbox_storage_error(path, e))?;
            Ok(serde_json::json!({ "success": true }))
        }
        "outbox.restoreDraft" => {
            // Input { accountId, id } -> { draftId }. Only definite
            // failures (failed/dead sends) restore; uncertain entries
            // are refused because the message may have been delivered.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                id: serde_json::Value,
            }
            let in_: In = serde_json::from_value(input.clone()).map_err(|e| invalid(path, e))?;
            let id = outbox_id_from(&in_.id, path)?;
            let account = outbox_account(state, &input, path)?;
            let draft_id = state
                .storage
                .restore_outbox_draft(&account, id)
                .map_err(|e| outbox_storage_error(path, e))?;
            Ok(serde_json::json!({ "draftId": draft_id }))
        }

        // ---------------------------------------------------------- mail actions (labels, important, snooze)
        "mail.modifyLabels" => {
            // UI input { threadId: string[], addLabels, removeLabels }
            // (hooks/use-optimistic-actions.ts optimisticToggleLabel;
            // lib/thread-actions.ts moveThreadsTo sends folder labels
            // in the same call). Upstream returns {success:true} for
            // real work and {success:false, error} when no thread ids
            // survive normalization; semantics live in
            // Storage::modify_thread_labels (folder moves via moved_to,
            // flags, thread_labels membership).
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                thread_id: serde_json::Value,
                #[serde(default)]
                add_labels: Vec<String>,
                #[serde(default)]
                remove_labels: Vec<String>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let thread_ids = thread_ids_from(&in_.thread_id, path)?;
            if thread_ids.is_empty() {
                return Ok(serde_json::Value::Null);
            }
            let storage = state.storage.clone();
            let procedure = path.to_string();
            tokio::task::spawn_blocking(move || -> Result<serde_json::Value, IpcError> {
                let account = resolve_active_account(&storage)?;
                storage
                    .modify_thread_labels(
                        &account,
                        &thread_ids,
                        &in_.add_labels,
                        &in_.remove_labels,
                    )
                    .map_err(|e| engine(&procedure, e))?;
                // Push keyword-backed label memberships to the server (K_ labels
                // resolve to IMAP keywords). System folder labels are local
                // moves (moved_to) \— server MOVE reconciliation is a later step.
                // Flag-backed labels map to IMAP flags so label-menu toggles
                // reach the server too (audit R2 P1): STARRED -> \\Flagged,
                // IMPORTANT -> EmaylImportant keyword, UNREAD -> \\Seen inverse.
                let flag_for = |label_id: &str, add: bool| -> Option<(Vec<String>, Vec<String>)> {
                    match label_id.to_ascii_uppercase().as_str() {
                        "STARRED" => Some(if add {
                            (vec!["\\Flagged".to_string()], vec![])
                        } else {
                            (vec![], vec!["\\Flagged".to_string()])
                        }),
                        "IMPORTANT" => Some(if add {
                            (vec!["EmaylImportant".to_string()], vec![])
                        } else {
                            (vec![], vec!["EmaylImportant".to_string()])
                        }),
                        "UNREAD" => Some(if add {
                            (vec![], vec!["\\Seen".to_string()])
                        } else {
                            (vec!["\\Seen".to_string()], vec![])
                        }),
                        _ => None,
                    }
                };
                for label_id in &in_.add_labels {
                    if let Some(keyword) = mail_protocol::keywords::keyword_from_label_id(label_id)
                    {
                        enqueue_flag_ops(&storage, &account, &thread_ids, &[keyword], &[])?;
                    } else if let Some((add, remove)) = flag_for(label_id, true) {
                        enqueue_flag_ops(&storage, &account, &thread_ids, &add, &remove)?;
                    }
                }
                for label_id in &in_.remove_labels {
                    if let Some(keyword) = mail_protocol::keywords::keyword_from_label_id(label_id)
                    {
                        enqueue_flag_ops(&storage, &account, &thread_ids, &[], &[keyword])?;
                    } else if let Some((add, remove)) = flag_for(label_id, false) {
                        enqueue_flag_ops(&storage, &account, &thread_ids, &add, &remove)?;
                    }
                }
                Ok(serde_json::Value::Null)
            })
            .await
            .map_err(|e| engine(path, e))?
        }
        "mail.toggleImportant" => {
            // UI inputs { ids, important? } (use-optimistic-actions)
            // and { ids } with no flag (thread-display toggles from
            // current wire state). Without a flag, flip from the
            // thread's current IMPORTANT tag.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "threadIds")]
                ids: Vec<String>,
                important: Option<bool>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let storage = state.storage.clone();
            let procedure = path.to_string();
            tokio::task::spawn_blocking(move || -> Result<serde_json::Value, IpcError> {
                let account = resolve_active_account(&storage)?;
                for raw_id in &in_.ids {
                    let thread_id = raw_id.strip_prefix("thread:").unwrap_or(raw_id);
                    let flag = match in_.important {
                        Some(flag) => flag,
                        None => {
                            let current = storage
                                .get_thread(&account, thread_id)
                                .map(|thread| {
                                    thread
                                        .messages
                                        .iter()
                                        .rev()
                                        .find(|m| !m.is_draft_message())
                                        .map(|m| {
                                            m.tags
                                                .iter()
                                                .any(|tag| tag.id.eq_ignore_ascii_case("IMPORTANT"))
                                        })
                                        .unwrap_or(false)
                                })
                                .unwrap_or(false);
                            !current
                        }
                    };
                    storage
                        .set_thread_important(&account, thread_id, flag)
                        .map_err(|e| engine(&procedure, e))?;
                    // Push the keyword to the server so other clients agree.
                    if flag {
                        enqueue_flag_ops(
                            &storage,
                            &account,
                            &[thread_id.to_string()],
                            &["EmaylImportant".to_string()],
                            &[],
                        )?;
                    } else {
                        enqueue_flag_ops(
                            &storage,
                            &account,
                            &[thread_id.to_string()],
                            &[],
                            &["EmaylImportant".to_string()],
                        )?;
                    }
                }
                Ok(serde_json::Value::Null)
            })
            .await
            .map_err(|e| engine(path, e))?
        }
        "mail.snoozeThreads" => {
            // UI input { ids, wakeAt } (use-optimistic-actions
            // optimisticSnooze); the task brief's "until" spelling is
            // accepted as an alias. Upstream rejects past wake times
            // with {success:false}; the engine deliberately accepts any
            // valid ISO instant because snooze expiry is read-time
            // (wake_at > now in list filters), so a past instant is an
            // already-expired snooze rather than an error, matching
            // the mock transport.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "threadIds")]
                ids: Vec<String>,
                wake_at: Option<String>,
                until: Option<String>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let wake_at = in_.wake_at.clone().or_else(|| in_.until.clone());
            let Some(wake_at) = wake_at else {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "wakeAt is required".into(),
                });
            };
            mail_storage::parse_iso8601_seconds(&wake_at).map_err(|e| invalid(path, e))?;
            let ids: Vec<String> = in_
                .ids
                .iter()
                .map(|id| id.strip_prefix("thread:").unwrap_or(id).to_string())
                .filter(|id| !id.trim().is_empty())
                .collect();
            let account = state.active_account()?;
            let storage = &*state.storage;
            storage
                .snooze_threads(&account, &ids, &wake_at)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::Value::Null)
        }
        "mail.unsnoozeThreads" => {
            // UI input { ids } (optimisticUnsnooze). Deletes the wake
            // rows (and any SNOOZED label); the thread reappears in
            // whatever folder its moved_to/mailbox state says.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "threadIds")]
                ids: Vec<String>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let ids: Vec<String> = in_
                .ids
                .iter()
                .map(|id| id.strip_prefix("thread:").unwrap_or(id).to_string())
                .filter(|id| !id.trim().is_empty())
                .collect();
            let account = state.active_account()?;
            let storage = &*state.storage;
            storage
                .unsnooze_threads(&account, &ids)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::Value::Null)
        }
        "mail.markAsImportant"
        | "mail.bulkMarkImportant"
        | "mail.bulkUnmarkImportant"
        | "mail.bulkStar"
        | "mail.bulkUnstar"
        | "mail.bulkArchive"
        | "mail.bulkMute" => {
            // Bulk spellings from the mock/upstream router that the
            // hotkey/tool callers can reach; each is exactly the
            // modifyLabels op upstream implements it with.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                #[serde(alias = "threadIds")]
                ids: Vec<String>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let ids: Vec<String> = in_
                .ids
                .iter()
                .map(|id| id.strip_prefix("thread:").unwrap_or(id).to_string())
                .filter(|id| !id.trim().is_empty())
                .collect();
            let account = state.active_account()?;
            let storage = &*state.storage;
            match path {
                "mail.markAsImportant" | "mail.bulkMarkImportant" => {
                    for thread_id in &ids {
                        storage
                            .set_thread_important(&account, thread_id, true)
                            .map_err(|e| engine(path, e))?;
                    }
                    enqueue_flag_ops(
                        storage,
                        &account,
                        &ids,
                        &["EmaylImportant".to_string()],
                        &[],
                    )?;
                }
                "mail.bulkUnmarkImportant" => {
                    for thread_id in &ids {
                        storage
                            .set_thread_important(&account, thread_id, false)
                            .map_err(|e| engine(path, e))?;
                    }
                    enqueue_flag_ops(
                        storage,
                        &account,
                        &ids,
                        &[],
                        &["EmaylImportant".to_string()],
                    )?;
                }
                "mail.bulkStar" => {
                    storage
                        .modify_thread_labels(&account, &ids, &["STARRED".to_string()], &[])
                        .map_err(|e| engine(path, e))?;
                    enqueue_flag_ops(storage, &account, &ids, &["\\Flagged".to_string()], &[])?;
                }
                "mail.bulkUnstar" => {
                    storage
                        .modify_thread_labels(&account, &ids, &[], &["STARRED".to_string()])
                        .map_err(|e| engine(path, e))?;
                    enqueue_flag_ops(storage, &account, &ids, &[], &["\\Flagged".to_string()])?;
                }
                "mail.bulkArchive" => storage
                    .modify_thread_labels(&account, &ids, &[], &["INBOX".to_string()])
                    .map_err(|e| engine(path, e))?,
                _ => storage
                    .modify_thread_labels(&account, &ids, &["MUTE".to_string()], &[])
                    .map_err(|e| engine(path, e))?,
            }
            Ok(serde_json::Value::Null)
        }
        "mail.deleteAllSpam" => {
            // Mock/upstream shape { success, message, count } where
            // count is the number of spam threads moved to trash.
            let account = state.active_account()?;
            let storage = &*state.storage;
            let mut count: usize = 0;
            // Loop until the spam folder is empty (a single 500-page
            // silently left the remainder behind while reporting success).
            loop {
                let request = ListThreadsRequest {
                    folder: "spam".into(),
                    query: None,
                    max_results: Some(500),
                    label_ids: None,
                    page_token: None,
                };
                let listed = storage
                    .list_threads_for_account(&account, &request, 500, None)
                    .map_err(|e| engine(path, e))?;
                if listed.threads.is_empty() {
                    break;
                }
                for thread in &listed.threads {
                    storage
                        .move_thread(&account, &thread.id, "TRASH")
                        .map_err(|e| engine(path, e))?;
                }
                count += listed.threads.len();
            }
            Ok(serde_json::json!({
                "success": true,
                "message": "Deleted spam",
                "count": count,
            }))
        }

        // ---------------------------------------------------------- notes
        "notes.list" => {
            // UI/mock input { threadId } (hooks/use-notes.tsx); the
            // mock returns { notes } for that thread, ordered by the
            // dispatch/storage layer like upstream (pinned, order,
            // newest first).
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                thread_id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            let notes = storage
                .list_notes(&account, &in_.thread_id)
                .map_err(|e| engine(path, e))?;
            let notes: Vec<serde_json::Value> = notes.iter().map(note_wire).collect();
            Ok(serde_json::json!({ "notes": notes }))
        }
        "notes.create" => {
            // UI/mock input { threadId, content, color?, isPinned? }
            // (note-panel.tsx); returns { note }. The new sort position
            // is the account-wide highest + 1, like upstream
            // findHighestNoteOrder (mock uses per-thread length + 1;
            // only the relative order is UI-visible).
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                thread_id: String,
                content: String,
                #[serde(default)]
                color: Option<String>,
                #[serde(default)]
                is_pinned: Option<bool>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            if in_.thread_id.trim().is_empty() {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "threadId must not be empty".into(),
                });
            }
            let account = state.active_account()?;
            let storage = &*state.storage;
            let sort_order = storage
                .highest_note_order(&account)
                .map_err(|e| engine(path, e))?
                + 1;
            let stored = storage
                .upsert_note(&mail_storage::NoteRecord {
                    id: format!("note-{}", unique_id()),
                    account_id: account,
                    thread_id: in_.thread_id,
                    content: in_.content,
                    color: in_
                        .color
                        .filter(|color| !color.is_empty())
                        .unwrap_or_else(|| "default".to_string()),
                    is_pinned: in_.is_pinned.unwrap_or(false),
                    sort_order,
                    created_at: String::new(),
                    updated_at: String::new(),
                })
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "note": note_wire(&stored) }))
        }
        "notes.update" => {
            // UI/mock input { noteId, data: { content?, color?,
            // isPinned? } } (note-panel.tsx edit/pin/color actions);
            // returns { note }. data.threadId is accepted for mock
            // parity but never moves the note (upstream omits threadId
            // from the update payload). Unknown or foreign notes
            // return { note: null }, like the mock.
            #[derive(serde::Deserialize, Default)]
            #[serde(rename_all = "camelCase")]
            struct DataIn {
                #[allow(dead_code)]
                #[serde(default)]
                thread_id: Option<String>,
                #[serde(default)]
                content: Option<String>,
                #[serde(default)]
                color: Option<String>,
                #[serde(default)]
                is_pinned: Option<bool>,
            }
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                note_id: String,
                data: DataIn,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            let existing = storage
                .get_note(&in_.note_id)
                .map_err(|e| engine(path, e))?
                .filter(|note| note.account_id == account);
            let Some(mut record) = existing else {
                return Ok(serde_json::json!({ "note": serde_json::Value::Null }));
            };
            if let Some(content) = in_.data.content {
                record.content = content;
            }
            if let Some(color) = in_.data.color {
                record.color = if color.is_empty() {
                    "default".to_string()
                } else {
                    color
                };
            }
            if let Some(is_pinned) = in_.data.is_pinned {
                record.is_pinned = is_pinned;
            }
            // Bump updated_at: clear it so the storage layer fills now.
            record.updated_at = String::new();
            let stored = storage.upsert_note(&record).map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "note": note_wire(&stored) }))
        }
        "notes.delete" => {
            // UI/mock input { noteId } (note-panel.tsx); returns
            // { success: true } even for unknown ids, like the mock.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                note_id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            storage
                .delete_note(&account, &in_.note_id)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "success": true }))
        }
        "notes.reorder" => {
            // UI/mock input { notes: [{ id, order, isPinned? }] }
            // (note-panel.tsx drag end sends whole note objects; extra
            // fields are ignored). Positions are stored verbatim and a
            // null/absent isPinned leaves the flag alone. An empty
            // batch succeeds immediately, like upstream. Unknown or
            // foreign ids fail the whole batch (storage NotFound),
            // matching the upstream manager validation. The wire
            // payload carries no threadId, so entries are validated
            // account-wide.
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Entry {
                id: String,
                order: i64,
                #[serde(default)]
                is_pinned: Option<bool>,
            }
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                notes: Vec<Entry>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            if in_.notes.is_empty() {
                return Ok(serde_json::json!({ "success": true }));
            }
            let account = state.active_account()?;
            let storage = &*state.storage;
            let updates: Vec<mail_storage::NoteReorderUpdate> = in_
                .notes
                .iter()
                .map(|entry| mail_storage::NoteReorderUpdate {
                    id: entry.id.clone(),
                    order: entry.order,
                    is_pinned: entry.is_pinned,
                })
                .collect();
            storage
                .reorder_notes(&account, "", &updates)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "success": true }))
        }

        // ---------------------------------------------------------- templates
        "templates.list" => {
            // UI/mock: query with no input (hooks/use-templates.ts);
            // returns { templates } most recently updated first.
            let account = state.active_account()?;
            let storage = &*state.storage;
            let templates = storage
                .list_templates(&account)
                .map_err(|e| engine(path, e))?;
            let templates: Vec<serde_json::Value> = templates.iter().map(template_wire).collect();
            Ok(serde_json::json!({ "templates": templates }))
        }
        "templates.create" => {
            // UI/mock input { name, subject, body, to?, cc?, bcc? }
            // (template-button.tsx); returns { template }. Missing
            // subject/body default to "" like the mock/upstream zod
            // defaults. Re-saving under an existing (account, name)
            // updates that template in place and returns it with its
            // original id (storage upsert rule).
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct In {
                name: String,
                #[serde(default)]
                subject: Option<String>,
                #[serde(default)]
                body: Option<String>,
                #[serde(default)]
                to: Option<Vec<String>>,
                #[serde(default)]
                cc: Option<Vec<String>>,
                #[serde(default)]
                bcc: Option<Vec<String>>,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let name = in_.name.trim().to_string();
            if name.is_empty() {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "template name must not be empty".into(),
                });
            }
            // Upstream TemplatesManager limits, surfaced as BAD_REQUEST.
            if name.chars().count() > 100 {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "template name must be at most 100 characters".into(),
                });
            }
            if in_
                .subject
                .as_deref()
                .is_some_and(|s| s.chars().count() > 500)
            {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "template subject must be at most 500 characters".into(),
                });
            }
            if in_
                .body
                .as_deref()
                .is_some_and(|b| b.chars().count() > 50_000)
            {
                return Err(IpcError::InvalidInput {
                    procedure: path.into(),
                    message: "template body must be at most 50,000 characters".into(),
                });
            }
            let account = state.active_account()?;
            let storage = &*state.storage;
            let stored = storage
                .upsert_template(&mail_storage::TemplateRecord {
                    id: format!("template-{}", unique_id()),
                    account_id: account,
                    name,
                    subject: Some(in_.subject.unwrap_or_default()),
                    body: Some(in_.body.unwrap_or_default()),
                    to: in_.to,
                    cc: in_.cc,
                    bcc: in_.bcc,
                    created_at: String::new(),
                    updated_at: String::new(),
                })
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "template": template_wire(&stored) }))
        }
        "templates.delete" => {
            // UI/mock input { id } (template-button.tsx); returns
            // { success: true } even for unknown ids, like the mock.
            #[derive(serde::Deserialize)]
            struct In {
                id: String,
            }
            let in_: In = serde_json::from_value(input).map_err(|e| invalid(path, e))?;
            let account = state.active_account()?;
            let storage = &*state.storage;
            storage
                .delete_template(&account, &in_.id)
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "success": true }))
        }

        // ---------------------------------------------------------- user (local wipe)
        "user.delete" => {
            // Danger-zone wipe: every account, its keychain secret, and all
            // local settings. Local-first semantics: the server mailboxes are
            // untouched (nothing to delete host-side), this removes the local
            // copy + credentials so the app returns to fresh-onboarding state.
            // Serialized with the create unit so a reconnect racing the
            // wipe cannot resurrect a half-deleted account.
            let _create_guard = state.create_lock.lock().await;
            // Abandon every sign-in started so far (foreground or background):
            // their saves re-check this under the create lock, so none can bring
            // a wiped mailbox back. Deliberately not waiting on the sign-in lock,
            // which a browser wait can hold for minutes.
            crate::emayler::note_all_removed();
            let storage = &*state.storage;
            let accounts = storage.list_accounts().map_err(|e| engine(path, e))?;
            for account in &accounts {
                state
                    .sync
                    .remove_account_bounded(&account.id, Duration::from_secs(10))
                    .await;
                detach_grant(state, &account.id).await;
                if let Err(e) = state.secrets.delete(&account.id) {
                    tracing::warn!(error = %e, account = %account.id, "keychain delete failed during wipe");
                }
                crate::dav::forget(state, &account.id);
                // Same order as connections.delete (create lock, then prefs), so a
                // prefs save can't land between the account's removal and the check.
                let _prefs_guard = PREFS_LOCK.lock().await;
                storage
                    .delete_account(&account.id)
                    .map_err(|e| engine(path, e))?;
            }
            crate::files::forget_all(state);
            let _prefs_guard = PREFS_LOCK.lock().await;
            let _ = storage
                .delete_setting("userSettings")
                .map_err(|e| engine(path, e))?;
            Ok(serde_json::json!({ "success": true, "message": "" }))
        }

        // ---------------------------------------------------------- honest not-ready
        "mail.pathKey"
        | "ai.compose"
        | "ai.webSearch"
        | "ai.generateSearchQuery"
        | "ai.generateEmailSubject"
        | "brain.generateSummary"
        | "brain.getPrompts"
        | "brain.updatePrompt"
        | "cookiePreferences.setLocaleCookie" => Err(IpcError::NotReady {
            procedure: path.into(),
        }),

        _ => Err(IpcError::UnknownProcedure(path.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_security::secrets::{KeychainStore, MemoryStore, Secret};
    use mail_storage::{AccountRecord, Storage};
    use mail_sync::NoopEvents;

    /// Validator that accepts any candidate credential without touching
    /// a network (tests must never reach a real mailbox).
    fn accepting_validator() -> ImapLoginValidator {
        Arc::new(|_, _, _, _, _| Box::pin(async { Ok(()) }))
    }

    fn state() -> AppState {
        let storage = Arc::new(Storage::open_in_memory().expect("in-memory db"));
        storage
            .upsert_account(&AccountRecord::new("acc1", "alice@test.emayl", "imap"))
            .expect("seed account");
        let sync = Arc::new(SyncManager::new(
            storage.clone(),
            Arc::new(NoopEvents),
            Arc::new(MemoryStore::new()),
        ));
        AppState {
            storage,
            sync,
            secrets: Arc::new(KeychainStore::new()),
            imap_validator: accepting_validator(),
            create_lock: tokio::sync::Mutex::new(()),
        }
    }

    #[tokio::test]
    async fn delayed_send_binds_composed_account_and_undo_restores_draft() {
        let s = state();
        s.storage
            .upsert_account(&AccountRecord::new("acc2", "carol@test.emayl", "imap"))
            .expect("second account");
        // acc1 is the active (default) account; the message was composed on acc2.
        assert_eq!(s.active_account().expect("active"), "acc1");
        let sent = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }], "subject": "Delayed",
                "message": "<p>hi</p>", "accountId": "acc2", "sendDelaySeconds": 30
            }),
        )
        .await
        .expect("send");
        let outbox_id = sent["outboxId"].as_i64().expect("outbox id");
        assert!(s.storage.list_outbox_for_account("acc1").unwrap().is_empty());
        let entries = s.storage.list_outbox_for_account("acc2").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].state, "held");
        assert!(entries[0].payload_json.contains("carol@test.emayl"), "{}", entries[0].payload_json);
        // Pending sends show in Outbox as queued, and never auto-dispatch in the window.
        let listed = dispatch(&s, "outbox.list", serde_json::json!({ "accountId": "acc2" }))
            .await
            .expect("list");
        assert_eq!(listed[0]["status"], "queued");
        assert_eq!(listed[0]["held"], true);
        assert!(s.storage.dequeue_next_due("").unwrap().is_none());
        // Undo returns an editable draft on the same account and consumes the entry.
        let undone = dispatch(
            &s,
            "outbox.undoSend",
            serde_json::json!({ "accountId": "acc2", "id": outbox_id }),
        )
        .await
        .expect("undo");
        let draft_id = undone["draftId"].as_str().expect("draft id");
        let draft = s.storage.get_draft("acc2", draft_id).unwrap().expect("draft");
        assert_eq!(draft.payload.subject, "Delayed");
        // A repeated undo (lost response) is idempotent: same draft id.
        let again = dispatch(
            &s,
            "outbox.undoSend",
            serde_json::json!({ "accountId": " acc2 ", "id": outbox_id }),
        )
        .await
        .expect("repeat undo");
        assert_eq!(again["draftId"], undone["draftId"]);
        assert_eq!(s.storage.list_drafts("acc2").unwrap().len(), 1);
    }

    #[test]
    fn scheduled_time_validation_rounds_up_and_enforces_bounds() {
        let now = 1_800_000_000;
        let at = |secs: i64| mail_storage::format_iso8601_utc(secs);
        // Exactly on a second: kept; a fractional second rounds UP, never down.
        assert_eq!(scheduled_send_time(&at(now + 60), now).unwrap(), at(now + 60));
        let frac = format!("{}.250Z", at(now + 60).trim_end_matches('Z'));
        assert_eq!(scheduled_send_time(&frac, now).unwrap(), at(now + 61));
        let zero_frac = format!("{}.000Z", at(now + 60).trim_end_matches('Z'));
        assert_eq!(scheduled_send_time(&zero_frac, now).unwrap(), at(now + 60));
        // Offsets normalise to UTC.
        assert_eq!(
            scheduled_send_time("2027-01-01T01:00:00+01:00", 1_790_000_000).unwrap(),
            "2027-01-01T00:00:00Z"
        );
        // Past, now, absurd horizon and garbage are refused.
        assert!(scheduled_send_time(&at(now), now).is_err());
        assert!(scheduled_send_time(&at(now - 5), now).is_err());
        assert!(scheduled_send_time(&at(now + MAX_SCHEDULE_AHEAD_SECONDS + 1), now).is_err());
        assert!(scheduled_send_time(&at(now + MAX_SCHEDULE_AHEAD_SECONDS), now).is_ok());
        assert!(scheduled_send_time("tomorrow", now).is_err());
    }

    #[tokio::test]
    async fn scheduled_send_waits_in_outbox_and_can_be_edited_cancelled_or_sent_now() {
        let s = state();
        let when = mail_storage::format_iso8601_utc(
            mail_storage::parse_iso8601_seconds(&mail_storage::now_iso8601()).unwrap() + 3600,
        );
        let sent = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }], "subject": "Later",
                "message": "<p>hi</p>", "sendAt": when, "sendDelaySeconds": 5
            }),
        )
        .await
        .expect("schedule");
        assert_eq!(sent["scheduledFor"], when.as_str());
        let id = sent["outboxId"].as_i64().unwrap();
        let entry = s.storage.get_outbox_entry(id).unwrap().unwrap();
        let stored: serde_json::Value = serde_json::from_str(&entry.payload_json).unwrap();
        assert!(
            stored["message"]["date"].is_null(),
            "scheduled mail is dated at delivery, not at scheduling: {stored}"
        );
        assert!(stored["message"]["messageId"].is_string(), "identity still stable");
        assert_eq!(entry.state, "held");
        assert_eq!(entry.next_attempt_at.as_deref(), Some(when.as_str()));
        // Never dispatched before its time, whatever the undo delay said.
        assert_eq!(s.storage.release_due_held("").unwrap(), 0);
        assert!(s.storage.dequeue_next_due("").unwrap().is_none());
        let account = entry.account_id.clone().unwrap();
        let listed = dispatch(&s, "outbox.list", serde_json::json!({ "accountId": account }))
            .await
            .expect("list");
        assert_eq!(listed[0]["scheduled"], true);
        assert_eq!(listed[0]["held"], true);
        assert!(listed[0]["error"].is_null());
        // Cancel / edit: back to an editable draft.
        let undone = dispatch(
            &s,
            "outbox.undoSend",
            serde_json::json!({ "accountId": account, "id": id }),
        )
        .await
        .expect("cancel");
        assert!(s.storage.get_draft(&account, undone["draftId"].as_str().unwrap()).unwrap().is_some());
        // A time in the past is refused and nothing is enqueued.
        let before = s.storage.list_outbox_for_account(&account).unwrap().len();
        let past = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }], "subject": "Past",
                "message": "<p>hi</p>", "sendAt": "2020-01-01T00:00:00Z"
            }),
        )
        .await;
        assert!(past.is_err());
        assert_eq!(s.storage.list_outbox_for_account(&account).unwrap().len(), before);
        // Send now releases a scheduled message immediately.
        let again = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }], "subject": "Now",
                "message": "<p>hi</p>", "sendAt": when
            }),
        )
        .await
        .expect("schedule 2");
        let id2 = again["outboxId"].as_i64().unwrap();
        dispatch(&s, "outbox.sendNow", serde_json::json!({ "accountId": account, "id": id2 }))
            .await
            .expect("send now");
        assert_eq!(s.storage.get_outbox_entry(id2).unwrap().unwrap().state, "queued");
        // Nothing was late; the notice count is zero and stays zero.
        let late = dispatch(&s, "outbox.takeScheduledLate", serde_json::json!(null))
            .await
            .expect("late");
        assert_eq!(late["count"], 0);
    }

    #[tokio::test]
    async fn delayed_send_reports_a_rounded_up_deadline_and_clamps_the_delay() {
        let s = state();
        let before = mail_storage::parse_iso8601_seconds(&mail_storage::now_iso8601()).unwrap();
        let sent = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }], "subject": "Hold",
                "message": "<p>hi</p>", "sendDelaySeconds": 5
            }),
        )
        .await
        .expect("send");
        let until = mail_storage::parse_iso8601_seconds(sent["holdUntil"].as_str().expect("holdUntil"))
            .unwrap();
        // Never earlier than a full 5 s from the request: rounded up.
        assert!(until >= before + 6, "{until} vs {before}");
        let id = sent["outboxId"].as_i64().unwrap();
        let entry = s.storage.get_outbox_entry(id).unwrap().unwrap();
        assert_eq!(entry.next_attempt_at.as_deref(), sent["holdUntil"].as_str());
        // The window is capped, and the effective delay is reported.
        let big = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }], "subject": "Huge",
                "message": "<p>hi</p>", "sendDelaySeconds": 7200
            }),
        )
        .await
        .expect("send");
        assert_eq!(big["sendDelaySeconds"], 60);
        // No delay: no deadline, queued at once.
        let now = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }], "subject": "Now",
                "message": "<p>hi</p>"
            }),
        )
        .await
        .expect("send");
        assert!(now["holdUntil"].is_null());
    }

    #[tokio::test]
    async fn send_consumes_its_draft_with_the_enqueue_and_draft_ipc_honours_account_id() {
        let s = state();
        s.storage
            .upsert_account(&AccountRecord::new("acc2", "carol@test.emayl", "imap"))
            .expect("second account");
        // Compose on acc2 while acc1 is active.
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Mine", "message": "<p>hi</p>",
                "id": null, "threadId": null, "fromEmail": null, "accountId": "acc2"
            }),
        )
        .await
        .expect("create");
        let draft_id = created["id"].as_str().expect("id").to_string();
        assert!(s.storage.get_draft("acc2", &draft_id).unwrap().is_some());
        assert!(s.storage.get_draft("acc1", &draft_id).unwrap().is_none());
        let sent = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }], "subject": "Mine",
                "message": "<p>hi</p>", "accountId": "acc2", "draftId": draft_id,
                "sendDelaySeconds": 10
            }),
        )
        .await
        .expect("send");
        assert!(s.storage.get_draft("acc2", &draft_id).unwrap().is_none(), "consumed");
        // Undo while acc1 is still active, then open/save/delete under acc2.
        let undone = dispatch(
            &s,
            "outbox.undoSend",
            serde_json::json!({ "accountId": "acc2", "id": sent["outboxId"] }),
        )
        .await
        .expect("undo");
        let restored = undone["draftId"].as_str().unwrap().to_string();
        assert!(dispatch(&s, "drafts.get", serde_json::json!({ "id": restored }))
            .await
            .is_err());
        let got = dispatch(
            &s,
            "drafts.get",
            serde_json::json!({ "id": restored, "accountId": "acc2" }),
        )
        .await
        .expect("get under acc2");
        assert_eq!(got["subject"], "Mine");
        dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Edited", "message": "<p>hi</p>",
                "id": restored, "threadId": null, "fromEmail": null, "accountId": "acc2"
            }),
        )
        .await
        .expect("autosave under acc2");
        assert_eq!(
            s.storage.get_draft("acc2", &restored).unwrap().unwrap().payload.subject,
            "Edited"
        );
        // An unknown account is refused at the trust boundary.
        assert!(dispatch(
            &s,
            "drafts.get",
            serde_json::json!({ "id": restored, "accountId": "nope" }),
        )
        .await
        .is_err());
        dispatch(
            &s,
            "drafts.delete",
            serde_json::json!({ "id": restored, "accountId": "acc2" }),
        )
        .await
        .expect("delete under acc2");
        assert!(s.storage.get_draft("acc2", &restored).unwrap().is_none());
    }

    #[tokio::test]
    async fn settings_get_save_merge() {
        let s = state();
        // Upstream parity: every settings.get return is { settings: {...} }.
        let initial = dispatch(&s, "settings.get", serde_json::Value::Null)
            .await
            .expect("get");
        assert!(initial["settings"].is_object(), "wrapped shape: {initial}");
        assert_eq!(
            initial["settings"]["colorTheme"],
            serde_json::json!("system")
        );
        let out = dispatch(
            &s,
            "settings.save",
            serde_json::json!({
                "colorTheme": "dark",
                "sidebarOpacity": 0,
                "appearance": { "composeSide": "left", "avatars": false, "density": "compact" }
            }),
        )
        .await
        .expect("save");
        assert_eq!(out["success"], serde_json::json!(true));
        let merged = dispatch(&s, "settings.get", serde_json::Value::Null)
            .await
            .expect("get");
        assert_eq!(merged["settings"]["colorTheme"], serde_json::json!("dark"));
        // second save merges, does not replace
        dispatch(
            &s,
            "settings.save",
            serde_json::json!({ "displayName": "Alice" }),
        )
        .await
        .expect("save2");
        let again = dispatch(&s, "settings.get", serde_json::Value::Null)
            .await
            .expect("get");
        assert_eq!(again["settings"]["colorTheme"], serde_json::json!("dark"));
        assert_eq!(again["settings"]["sidebarOpacity"], 0);
        assert_eq!(again["settings"]["appearance"]["composeSide"], "left");
        assert_eq!(again["settings"]["appearance"]["avatars"], false);
        assert_eq!(again["settings"]["appearance"]["density"], "compact");
        assert_eq!(again["settings"]["displayName"], serde_json::json!("Alice"));
    }

    #[tokio::test]
    async fn settings_get_resets_legacy_signature_exactly_once() {
        let s = state();
        // Older builds defaulted the signature on and persisted `true`.
        s.storage
            .set_setting(
                "userSettings",
                &serde_json::json!({ "emaylSignature": true, "colorTheme": "dark" }),
            )
            .expect("seed legacy settings");
        let first = dispatch(&s, "settings.get", serde_json::Value::Null)
            .await
            .expect("get");
        assert_eq!(
            first["settings"]["emaylSignature"],
            serde_json::json!(false),
            "legacy persisted signature is reset once: {first}"
        );
        assert_eq!(first["settings"]["colorTheme"], serde_json::json!("dark"));
        // The reset and the marker are persisted under separate keys.
        let stored = s
            .storage
            .get_setting("userSettings")
            .expect("stored")
            .expect("stored present");
        assert_eq!(stored["emaylSignature"], serde_json::json!(false));
        assert_eq!(
            s.storage
                .get_setting("signatureDefaultMigrated")
                .expect("marker"),
            Some(serde_json::json!(true))
        );
        // A deliberate opt-in afterwards is kept forever.
        dispatch(
            &s,
            "settings.save",
            serde_json::json!({ "emaylSignature": true }),
        )
        .await
        .expect("save opt-in");
        let again = dispatch(&s, "settings.get", serde_json::Value::Null)
            .await
            .expect("get again");
        assert_eq!(again["settings"]["emaylSignature"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn settings_signature_migration_never_re_resets_opt_in() {
        // Already-migrated installs keep a stored `true` untouched.
        let s = state();
        s.storage
            .set_setting("signatureDefaultMigrated", &serde_json::json!(true))
            .expect("seed marker");
        s.storage
            .set_setting(
                "userSettings",
                &serde_json::json!({ "emaylSignature": true }),
            )
            .expect("seed settings");
        let got = dispatch(&s, "settings.get", serde_json::Value::Null)
            .await
            .expect("get");
        assert_eq!(got["settings"]["emaylSignature"], serde_json::json!(true));

        // Fresh install: an explicit save before any get is also kept
        // (the save records the migration marker).
        let fresh = state();
        dispatch(
            &fresh,
            "settings.save",
            serde_json::json!({ "emaylSignature": true }),
        )
        .await
        .expect("save before get");
        let got = dispatch(&fresh, "settings.get", serde_json::Value::Null)
            .await
            .expect("get");
        assert_eq!(got["settings"]["emaylSignature"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn drafts_roundtrip() {
        let s = state();
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Hello", "message": "hi",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create");
        let id = created["id"].as_str().expect("id").to_string();

        let listed = dispatch(&s, "drafts.list", serde_json::json!({}))
            .await
            .expect("list");
        assert!(listed["threads"]
            .as_array()
            .expect("array")
            .iter()
            .any(|d| d["id"] == id.as_str()));
        assert_eq!(listed["nextPageToken"], serde_json::Value::Null);

        let got = dispatch(&s, "drafts.get", serde_json::json!({ "id": id }))
            .await
            .expect("get");
        assert_eq!(got["subject"], serde_json::json!("Hello"));
        assert_eq!(got["content"], serde_json::json!("hi"));

        let q = dispatch(&s, "drafts.list", serde_json::json!({ "q": "no-match" }))
            .await
            .expect("list q");
        assert_eq!(q["threads"].as_array().expect("array").len(), 0);

        dispatch(&s, "drafts.delete", serde_json::json!({ "id": id }))
            .await
            .expect("delete");
        let after = dispatch(&s, "drafts.list", serde_json::json!({}))
            .await
            .expect("list after");
        assert_eq!(after["threads"].as_array().expect("array").len(), 0);
    }

    fn seed_server_draft(s: &AppState, thread_id: &str, rfc_id: &str) -> String {
        seed_server_draft_at(s, thread_id, rfc_id, 3)
    }

    /// Seeds one synced server draft with a chosen subject and
    /// returns its local message row id (the `…/DRAFT-…` shape the
    /// Drafts list hands the composer when the server row is opened).
    fn seed_server_draft_subject(
        s: &AppState,
        thread_id: &str,
        rfc_id: &str,
        subject: &str,
        uid: u64,
    ) -> String {
        let account = s.active_account().expect("account");
        let mut mb = mail_core::Mailbox::new("mb-drafts-pair", &account, "Drafts", 7);
        mb.special_use = Some("\\Drafts".to_string());
        s.storage.upsert_mailbox(&mb).expect("drafts mailbox");
        let mut message = sample_message(&format!("seeded-pair-{uid}"), thread_id, subject, false);
        message.is_draft = Some(true);
        message.message_id = Some(rfc_id.to_string());
        message.body = "pair body".to_string();
        message.decoded_body = Some("pair body".to_string());
        message.processed_html = "<p>pair body</p>".to_string();
        s.storage
            .upsert_parsed_message(&account, "mb-drafts-pair", thread_id, uid, &message)
            .expect("seeded pair draft");
        s.storage
            .list_server_drafts(&account)
            .expect("server drafts")
            .into_iter()
            .find(|r| r.thread_id == thread_id)
            .expect("seeded pair ref")
            .message_id
    }

    fn seed_local_draft_row(
        s: &AppState,
        id: &str,
        subject: &str,
        to: &str,
        payload_id: Option<&str>,
        server_message_id: Option<&str>,
    ) {
        let account = s.active_account().expect("account");
        s.storage
            .upsert_draft(&mail_storage::DraftRecord {
                id: id.to_string(),
                account_id: account,
                thread_id: None,
                payload: mail_core::CreateDraftData {
                    to: to.to_string(),
                    cc: None,
                    bcc: None,
                    subject: subject.to_string(),
                    message: "<p>pair body</p>".to_string(),
                    attachments: None,
                    id: Some(payload_id.unwrap_or(id).to_string()),
                    thread_id: None,
                    from_email: None,
                    in_reply_to: None,
                    references: None,
                    reply_to_message_id: None,
                    is_forward: None,
                    is_emayl_suggestion: None,
                },
                updated_at: "2026-12-17T10:35:22Z".to_string(),
                server_message_id: server_message_id.map(str::to_string),
            })
            .expect("seed local draft row");
    }

    fn seed_server_draft_at(s: &AppState, thread_id: &str, rfc_id: &str, uid: u64) -> String {
        let account = s.active_account().expect("account");
        let mut mb = mail_core::Mailbox::new("mb-drafts", &account, "Drafts", 7);
        mb.special_use = Some("\\Drafts".to_string());
        s.storage.upsert_mailbox(&mb).expect("drafts mailbox");
        let mut message = sample_message(
            &format!("seeded-draft-{uid}"),
            thread_id,
            "Seeded draft",
            false,
        );
        message.is_draft = Some(true);
        message.message_id = Some(rfc_id.to_string());
        message.body = "seeded body".to_string();
        message.decoded_body = Some("seeded body".to_string());
        message.processed_html = "<p>seeded body</p>".to_string();
        s.storage
            .upsert_parsed_message(&account, "mb-drafts", thread_id, uid, &message)
            .expect("seeded draft message");
        s.storage
            .list_server_drafts(&account)
            .expect("server drafts")
            .into_iter()
            .next()
            .expect("one server draft")
            .message_id
    }

    #[tokio::test]
    async fn server_draft_opens_as_editable_draft() {
        let s = state();
        let server_id = seed_server_draft(&s, "thread-seeded", "<seeded@example.com>");
        // forThread resolves the synced draft (previously empty ->
        // "Draft unavailable" in the Drafts folder).
        let resolved = dispatch(
            &s,
            "drafts.forThread",
            serde_json::json!({ "threadId": "thread-seeded" }),
        )
        .await
        .expect("forThread");
        let arr = resolved.as_array().expect("array");
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["draftId"], serde_json::json!(server_id));
        // drafts.get synthesizes an editable ParsedDraft.
        let got = dispatch(&s, "drafts.get", serde_json::json!({ "id": server_id }))
            .await
            .expect("get server draft");
        assert_eq!(got["subject"], serde_json::json!("Seeded draft"));
        assert_eq!(got["content"], serde_json::json!("<p>seeded body</p>"));
        // Contract ParsedDraft shape: recipients are arrays (the client
        // calls .map on them; a joined string crashed draft open).
        assert_eq!(got["to"], serde_json::json!(["alice@test.emayl"]));
        assert_eq!(got["cc"], serde_json::json!([]));
        assert_eq!(got["bcc"], serde_json::json!([]));
        assert_eq!(got["threadId"], serde_json::json!("thread-seeded"));
    }

    /// Regression (native2 draft-open crash): drafts.get must return
    /// address ARRAYS for both storage shapes — a local draft whose
    /// stored payload `to` is a comma string, and a synced server
    /// draft synthesized from a message row.
    #[tokio::test]
    async fn drafts_get_returns_address_arrays_for_string_and_server_drafts() {
        let s = state();
        // Local draft stored with string to/cc (composer join(', ') shape),
        // including a quoted display name containing a comma.
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "\"Doe, Jane\" <jane@test.emayl>, bob@test.emayl",
                "cc": "carol@test.emayl",
                "bcc": "dan@test.emayl",
                "subject": "Arrays please",
                "message": "<p>hi</p>",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create local");
        let local_id = created["id"].as_str().expect("id").to_string();
        let got = dispatch(&s, "drafts.get", serde_json::json!({ "id": local_id }))
            .await
            .expect("get local");
        assert_eq!(
            got["to"],
            serde_json::json!(["\"Doe, Jane\" <jane@test.emayl>", "bob@test.emayl"]),
            "local string to splits quote-aware into an array: {got}"
        );
        assert_eq!(got["cc"], serde_json::json!(["carol@test.emayl"]));
        assert_eq!(got["bcc"], serde_json::json!(["dan@test.emayl"]));

        // Server draft: participants become bare-email arrays.
        let account = s.active_account().expect("account");
        let mut mb = mail_core::Mailbox::new("mb-drafts2", &account, "Drafts", 7);
        mb.special_use = Some("\\Drafts".to_string());
        s.storage.upsert_mailbox(&mb).expect("drafts mailbox");
        let mut message = sample_message("srv-arrays", "thread-srv", "Server arrays", false);
        message.is_draft = Some(true);
        message.message_id = Some("<srv-arrays@example.com>".to_string());
        message.to = vec![
            mail_core::Participant::new("Eve", "eve@test.emayl"),
            mail_core::Participant::from_email("frank@test.emayl"),
        ];
        message.cc = Some(vec![mail_core::Participant::from_email("gina@test.emayl")]);
        message.bcc = Some(vec![mail_core::Participant::from_email("hank@test.emayl")]);
        s.storage
            .upsert_parsed_message(&account, "mb-drafts2", "thread-srv", 9, &message)
            .expect("seed server draft");
        let server_id = s
            .storage
            .list_server_drafts(&account)
            .expect("server drafts")
            .into_iter()
            .find(|r| r.thread_id == "thread-srv")
            .expect("seeded server draft")
            .message_id;
        let got = dispatch(&s, "drafts.get", serde_json::json!({ "id": server_id }))
            .await
            .expect("get server");
        assert_eq!(
            got["to"],
            serde_json::json!(["eve@test.emayl", "frank@test.emayl"]),
            "server to is an array, not a joined string: {got}"
        );
        assert_eq!(got["cc"], serde_json::json!(["gina@test.emayl"]));
        assert_eq!(got["bcc"], serde_json::json!(["hank@test.emayl"]));
    }

    #[tokio::test]
    async fn local_draft_upload_enqueues_append_and_delete_enqueues_removal() {
        let s = state();
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Upload me", "message": "<p>hi</p>",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create");
        let id = created["id"].as_str().expect("id").to_string();
        let account = s.active_account().expect("account");
        let draft = s
            .storage
            .get_draft(&account, &id)
            .expect("get")
            .expect("row");
        let rfc_id = draft.server_message_id.clone().expect("stable server id");
        assert!(rfc_id.starts_with('<') && rfc_id.ends_with('>'), "{rfc_id}");
        // A durable appendDraft op is queued with the same identity
        // and a raw message carrying it.
        let entries = s.storage.list_outbox_for_account(&account).expect("outbox");
        let appends: Vec<_> = entries
            .iter()
            .filter(|e| e.kind.as_deref() == Some("appendDraft"))
            .collect();
        assert_eq!(appends.len(), 1);
        assert_eq!(appends[0].source_draft_id.as_deref(), Some(id.as_str()));
        assert_eq!(appends[0].message_id.as_deref(), Some(rfc_id.as_str()));
        assert!(
            appends[0].payload_json.contains("Message-ID:"),
            "raw carries Message-ID header"
        );
        assert!(
            appends[0]
                .payload_json
                .contains(&rfc_id[1..rfc_id.len() - 1]),
            "raw carries the stable id"
        );

        // Second save of the same draft reuses the identity (replace,
        // not a new server copy).
        dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Upload me v2", "message": "<p>hi2</p>",
                "id": id, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("update");
        let draft = s
            .storage
            .get_draft(&account, &id)
            .expect("get")
            .expect("row");
        assert_eq!(draft.server_message_id.as_deref(), Some(rfc_id.as_str()));

        // Delete removes the local row and queues server removal.
        dispatch(&s, "drafts.delete", serde_json::json!({ "id": id }))
            .await
            .expect("delete");
        assert!(s.storage.get_draft(&account, &id).expect("get").is_none());
        let entries = s.storage.list_outbox_for_account(&account).expect("outbox");
        assert!(entries
            .iter()
            .any(|e| e.kind.as_deref() == Some("deleteDraft")
                && e.message_id.as_deref() == Some(rfc_id.as_str())));
    }

    #[tokio::test]
    async fn drafts_folder_list_merges_local_and_server_without_duplicates() {
        let s = state();
        let _server_id = seed_server_draft(&s, "thread-seeded", "<seeded@example.com>");
        // Local-only draft (never uploaded): must appear by its id.
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Local only", "message": "x",
                "id": "draft-local", "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create local");
        assert_eq!(created["id"], serde_json::json!("draft-local"));
        let listed = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "draft", "q": "", "labelIds": [] }),
        )
        .await
        .expect("listThreads draft");
        let ids: Vec<&str> = listed["threads"]
            .as_array()
            .expect("threads")
            .iter()
            .filter_map(|t| t["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["draft-local", "thread-seeded"], "merged: {ids:?}");
        // The local row carries a payload-derived summary immediately
        // (native3: it was summary:null, rendering "(no subject)").
        let local_row = listed["threads"]
            .as_array()
            .expect("threads")
            .iter()
            .find(|t| t["id"] == "draft-local")
            .expect("local row");
        assert_eq!(
            local_row["summary"]["latest"]["id"],
            serde_json::json!("draft-local")
        );
        assert_eq!(
            local_row["summary"]["latest"]["subject"],
            serde_json::json!("Local only")
        );
        assert_eq!(
            local_row["summary"]["latest"]["to"][0]["email"],
            serde_json::json!("bob@test.emayl")
        );
        assert_eq!(
            local_row["summary"]["latest"]["isDraft"],
            serde_json::json!(true)
        );
        assert_eq!(local_row["summary"]["hasDraft"], serde_json::json!(true));

        // Once the local draft's uploaded copy syncs back (same RFC
        // Message-ID on a server draft row), the local row drops out:
        // one row, the server thread.
        let account = s.active_account().expect("account");
        let draft = s
            .storage
            .get_draft(&account, "draft-local")
            .expect("get")
            .expect("row");
        let rfc_id = draft.server_message_id.clone().expect("server id");
        seed_server_draft_at(&s, "thread-uploaded", &rfc_id, 4);
        let listed = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "draft", "q": "", "labelIds": [] }),
        )
        .await
        .expect("listThreads after upload sync");
        let ids: Vec<&str> = listed["threads"]
            .as_array()
            .expect("threads")
            .iter()
            .filter_map(|t| t["id"].as_str())
            .collect();
        assert!(
            !ids.contains(&"draft-local"),
            "uploaded local draft deduped: {ids:?}"
        );
        assert!(
            ids.contains(&"thread-uploaded"),
            "server copy listed: {ids:?}"
        );
        assert!(
            ids.contains(&"thread-seeded"),
            "seeded draft still listed: {ids:?}"
        );
    }

    /// Native3 ghost draft: an old-format local draft (no
    /// `server_message_id`, string `to`) sent from Drafts must lose
    /// BOTH its local row and its server copy. The server identity
    /// falls back to an exact subject match on synced Drafts rows.
    #[tokio::test]
    async fn mail_send_consumes_old_format_local_draft_and_server_copy() {
        let s = state();
        let account = s.active_account().expect("account");
        // Synced server copy of the old draft (subject match target).
        let mut mb = mail_core::Mailbox::new("mb-drafts-ghost", &account, "Drafts", 7);
        mb.special_use = Some("\\Drafts".to_string());
        s.storage.upsert_mailbox(&mb).expect("drafts mailbox");
        let mut server_msg = sample_message("ghost-server", "thread-ghost", "Ghost check", false);
        server_msg.is_draft = Some(true);
        server_msg.message_id = Some("<ghost-copy@example.com>".to_string());
        s.storage
            .upsert_parsed_message(&account, "mb-drafts-ghost", "thread-ghost", 3, &server_msg)
            .expect("seed server copy");

        // Old-format local row: server_message_id NULL (pre-migration).
        s.storage
            .upsert_draft(&mail_storage::DraftRecord {
                id: "draft-old-ghost".to_string(),
                account_id: account.clone(),
                thread_id: None,
                payload: mail_core::CreateDraftData {
                    to: "bob@test.emayl".to_string(),
                    cc: None,
                    bcc: None,
                    subject: "Ghost check".to_string(),
                    message: "<p>ghost body</p>".to_string(),
                    attachments: None,
                    id: Some("draft-old-ghost".to_string()),
                    thread_id: None,
                    from_email: None,
                    in_reply_to: None,
                    references: None,
                    reply_to_message_id: None,
                    is_forward: None,
                    is_emayl_suggestion: None,
                },
                updated_at: "2026-12-17T10:35:22Z".to_string(),
                server_message_id: None,
            })
            .expect("seed old local draft");

        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl", "name": "Bob" }],
                "subject": "Ghost check",
                "message": "<p>ghost body</p>",
                "draftId": "draft-old-ghost",
                "fromEmail": "alice@test.emayl"
            }),
        )
        .await
        .expect("send");
        assert_eq!(out["success"], serde_json::json!(true));

        // Local row deleted at queue time — no ghost after refresh.
        assert!(s
            .storage
            .get_draft(&account, "draft-old-ghost")
            .expect("get draft")
            .is_none());
        // Server copy removal queued via the subject-match fallback.
        let entries = s.storage.list_outbox_for_account(&account).expect("outbox");
        assert!(
            entries
                .iter()
                .any(|e| e.kind.as_deref() == Some("deleteDraft")
                    && e.message_id.as_deref() == Some("<ghost-copy@example.com>")),
            "deleteDraft queued for subject-matched copy: {entries:?}"
        );
        // And the Drafts folder no longer resurrects the local row.
        let listed = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "draft", "q": "", "labelIds": [] }),
        )
        .await
        .expect("listThreads draft");
        let ids: Vec<&str> = listed["threads"]
            .as_array()
            .expect("threads")
            .iter()
            .filter_map(|t| t["id"].as_str())
            .collect();
        assert!(!ids.contains(&"draft-old-ghost"), "no ghost row: {ids:?}");
    }

    /// Native4: a fresh compose queued while SMTP is down (mail.send
    /// only enqueues) must consume its autosaved draft exactly like
    /// a Drafts-sent draft: local row gone at queue time, durable
    /// deleteDraft queued for the server copy (after the append op,
    /// so the worker's append-then-delete leaves no copy), and a
    /// stale post-send autosave must not resurrect either.
    #[tokio::test]
    async fn queued_send_consumes_fresh_draft_and_stale_autosave_does_not_resurrect() {
        let s = state();
        let account = s.active_account().expect("account");
        // Fresh compose autosave: mints the stable server identity
        // and queues the durable appendDraft upload.
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Queued fresh", "message": "<p>hi</p>",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create");
        let id = created["id"].as_str().expect("id").to_string();
        let rfc_id = s
            .storage
            .get_draft(&account, &id)
            .expect("get")
            .expect("row")
            .server_message_id
            .clone()
            .expect("stable server id");

        // Send queued (SMTP down or up is irrelevant: mail.send
        // enqueues and consumes the draft at queue time).
        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl", "name": "Bob" }],
                "subject": "Queued fresh",
                "message": "<p>hi</p>",
                "draftId": id,
                "fromEmail": "alice@test.emayl"
            }),
        )
        .await
        .expect("send");
        assert_eq!(out["success"], serde_json::json!(true));

        // Local row consumed at queue time.
        assert!(
            s.storage.get_draft(&account, &id).expect("get").is_none(),
            "queued send removed the draft row"
        );
        // Server-copy deletion scheduled for the same identity, and
        // ordered after the append upload so execution cannot leave
        // a copy behind.
        let entries = s.storage.list_outbox_for_account(&account).expect("outbox");
        let append = entries
            .iter()
            .find(|e| {
                e.kind.as_deref() == Some("appendDraft")
                    && e.source_draft_id.as_deref() == Some(id.as_str())
            })
            .expect("append op");
        let delete = entries
            .iter()
            .find(|e| {
                e.kind.as_deref() == Some("deleteDraft")
                    && e.message_id.as_deref() == Some(rfc_id.as_str())
            })
            .expect("delete op queued for server copy");
        assert!(
            delete.id > append.id,
            "delete (id {}) runs after append (id {})",
            delete.id,
            append.id
        );
        // The send entry itself is live-queued for the retry loop.
        assert!(entries.iter().any(|e| e.kind.as_deref() == Some("send")
            && e.source_draft_id.as_deref() == Some(id.as_str())));

        // A stale composer flush after the send must not resurrect
        // the row or queue a second upload.
        let again = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Queued fresh", "message": "<p>hi</p>",
                "id": id, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("stale autosave is a no-op success");
        assert_eq!(again["id"], serde_json::json!(id));
        assert!(
            s.storage.get_draft(&account, &id).expect("get").is_none(),
            "draft row not resurrected"
        );
        let entries = s.storage.list_outbox_for_account(&account).expect("outbox");
        let append_count = entries
            .iter()
            .filter(|e| {
                e.kind.as_deref() == Some("appendDraft")
                    && e.source_draft_id.as_deref() == Some(id.as_str())
            })
            .count();
        assert_eq!(append_count, 1, "no second server upload queued");
    }

    /// Native5 duplicate rows (existing data): an unlinked local
    /// row (NULL server identity, pre-migration shape) plus its
    /// synced server copy must list exactly once (server row), and
    /// the badge count must agree.
    #[tokio::test]
    async fn unlinked_local_and_server_pair_lists_once() {
        let s = state();
        let account = s.active_account().expect("account");
        seed_server_draft_subject(&s, "thread-pair", "<pair@example.com>", "Pair check", 11);
        seed_local_draft_row(
            &s,
            "draft-pair-old",
            "Pair check",
            "bob@test.emayl",
            None,
            None,
        );
        let listed = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "draft", "q": "", "labelIds": [] }),
        )
        .await
        .expect("listThreads draft");
        let threads = listed["threads"].as_array().expect("threads");
        let ids: Vec<&str> = threads.iter().filter_map(|t| t["id"].as_str()).collect();
        assert_eq!(
            ids.iter().filter(|x| **x == "thread-pair").count(),
            1,
            "pair lists once (server row): {ids:?}"
        );
        assert!(
            !ids.contains(&"draft-pair-old"),
            "local dup hidden: {ids:?}"
        );
        assert_eq!(
            s.storage.draft_folder_count(&account).expect("count"),
            1,
            "badge count dedupes the pair too"
        );
    }

    /// Sending by the LOCAL id consumes the linked server copy
    /// (deleteDraft queued for the stable RFC identity).
    #[tokio::test]
    async fn send_by_local_id_consumes_server_copy() {
        let s = state();
        let account = s.active_account().expect("account");
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "By local", "message": "<p>hi</p>",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create");
        let local_id = created["id"].as_str().expect("id").to_string();
        let rfc_id = s
            .storage
            .get_draft(&account, &local_id)
            .expect("get")
            .expect("row")
            .server_message_id
            .clone()
            .expect("stable server id");
        seed_server_draft_subject(&s, "thread-by-local", &rfc_id, "By local", 12);

        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl", "name": "Bob" }],
                "subject": "By local",
                "message": "<p>hi</p>",
                "draftId": local_id,
                "fromEmail": "alice@test.emayl"
            }),
        )
        .await
        .expect("send by local id");
        assert_eq!(out["success"], serde_json::json!(true));
        assert!(
            s.storage
                .get_draft(&account, &local_id)
                .expect("get")
                .is_none(),
            "local row consumed"
        );
        let entries = s.storage.list_outbox_for_account(&account).expect("outbox");
        assert!(
            entries
                .iter()
                .any(|e| e.kind.as_deref() == Some("deleteDraft")
                    && e.message_id.as_deref() == Some(rfc_id.as_str())),
            "server copy removal queued: {entries:?}"
        );
    }

    /// Sending by the SERVER row id (the id the composer carries
    /// when the synced server row is opened from Drafts) must also
    /// consume the linked local row — previously only the server
    /// copy was expunged and the local row resurfaced in Drafts
    /// (native5 §1).
    #[tokio::test]
    async fn send_by_server_id_consumes_local_duplicate() {
        let s = state();
        let account = s.active_account().expect("account");
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "By server", "message": "<p>hi</p>",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create");
        let local_id = created["id"].as_str().expect("id").to_string();
        let rfc_id = s
            .storage
            .get_draft(&account, &local_id)
            .expect("get")
            .expect("row")
            .server_message_id
            .clone()
            .expect("stable server id");
        let server_row_id =
            seed_server_draft_subject(&s, "thread-by-server", &rfc_id, "By server", 13);

        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl", "name": "Bob" }],
                "subject": "By server",
                "message": "<p>hi</p>",
                "draftId": server_row_id,
                "fromEmail": "alice@test.emayl"
            }),
        )
        .await
        .expect("send by server id");
        assert_eq!(out["success"], serde_json::json!(true));
        assert!(
            s.storage
                .get_draft(&account, &local_id)
                .expect("get")
                .is_none(),
            "linked local row consumed too"
        );
        let entries = s.storage.list_outbox_for_account(&account).expect("outbox");
        assert!(
            entries
                .iter()
                .any(|e| e.kind.as_deref() == Some("deleteDraft")
                    && e.message_id.as_deref() == Some(rfc_id.as_str())),
            "server copy removal queued: {entries:?}"
        );
    }

    /// Sending the draft also drops its `draft_restored_…` snapshot
    /// row (native5 §2.4: the snapshot stayed sendable in Drafts
    /// after the restored send delivered).
    #[tokio::test]
    async fn send_consumes_restored_snapshot_row() {
        let s = state();
        let account = s.active_account().expect("account");
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Restore check", "message": "<p>hi</p>",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create");
        let local_id = created["id"].as_str().expect("id").to_string();
        let rfc_id = s
            .storage
            .get_draft(&account, &local_id)
            .expect("get")
            .expect("row")
            .server_message_id
            .clone()
            .expect("stable server id");
        seed_server_draft_subject(&s, "thread-restore", &rfc_id, "Restore check", 14);
        // Failure-restore snapshot of the same draft (payload names
        // the original local id, as the enqueue snapshot does).
        seed_local_draft_row(
            &s,
            "draft_restored_129",
            "Restore check",
            "bob@test.emayl",
            Some(&local_id),
            None,
        );

        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl", "name": "Bob" }],
                "subject": "Restore check",
                "message": "<p>hi</p>",
                "draftId": local_id,
                "fromEmail": "alice@test.emayl"
            }),
        )
        .await
        .expect("send");
        assert_eq!(out["success"], serde_json::json!(true));
        assert!(s
            .storage
            .get_draft(&account, &local_id)
            .expect("get")
            .is_none());
        assert!(
            s.storage
                .get_draft(&account, "draft_restored_129")
                .expect("get")
                .is_none(),
            "restored snapshot consumed with the draft"
        );
        let entries = s.storage.list_outbox_for_account(&account).expect("outbox");
        assert!(
            entries
                .iter()
                .any(|e| e.kind.as_deref() == Some("deleteDraft")
                    && e.message_id.as_deref() == Some(rfc_id.as_str())),
            "server copy removal queued: {entries:?}"
        );
    }

    /// Two restored drafts sharing subject + recipient are different messages:
    /// sending one must not delete the other (subject+to is only a discard heuristic).
    #[tokio::test]
    async fn send_keeps_an_unrelated_restored_draft_with_the_same_subject() {
        let s = state();
        let account = s.active_account().expect("account");
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Invoice", "message": "<p>hi</p>",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create");
        let local_id = created["id"].as_str().expect("id").to_string();
        seed_local_draft_row(
            &s,
            "draft_restored_900",
            "Invoice",
            "bob@test.emayl",
            Some("some-other-draft"),
            None,
        );
        dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl", "name": "Bob" }],
                "subject": "Invoice",
                "message": "<p>hi</p>",
                "draftId": local_id,
                "fromEmail": "alice@test.emayl"
            }),
        )
        .await
        .expect("send");
        assert!(s.storage.get_draft(&account, &local_id).expect("get").is_none());
        assert!(
            s.storage.get_draft(&account, "draft_restored_900").expect("get").is_some(),
            "unrelated restored draft kept"
        );
    }

    #[tokio::test]
    async fn categories_defaults_shape() {
        let s = state();
        let cats = dispatch(&s, "categories.defaults", serde_json::Value::Null)
            .await
            .expect("cats");
        let arr = cats.as_array().expect("array");
        assert_eq!(arr.len(), 6);
        assert!(arr
            .iter()
            .any(|c| c["id"] == "All Mail" && c["isDefault"] == true));
        assert!(arr.iter().any(|c| c["searchValue"]
            .as_str()
            .unwrap()
            .starts_with("is:important")));
    }

    #[tokio::test]
    async fn process_email_content_sanitizes() {
        let s = state();
        let out = dispatch(
            &s,
            "mail.processEmailContent",
            serde_json::json!({
                "html": "<p>hi</p><script>alert(1)</script><a href=javascript:alert(1)>x</a><img src=https://t.example/p.gif width=1 height=1><img src=https://img.example/photo.jpg width=600 height=400>",
                "shouldLoadImages": false,
                "theme": "dark"
            }),
        ).await
        .expect("process");
        let html = out["processedHtml"].as_str().expect("html");
        assert!(!html.contains("script"), "script must be stripped");
        assert!(!html.contains("javascript:"), "js: urls must be stripped");
        assert!(!html.contains("t.example"), "1x1 tracker must be removed");
        assert!(html.contains("<p>hi</p>"), "safe content survives");
        assert_eq!(out["hasBlockedImages"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn imap_create_validates_like_upstream() {
        let s = state();
        let base = serde_json::json!({
            "email": "New@Example.com",
            "password": "pw",
            "imap": { "host": "imap.example.com", "port": 993, "security": "tls", "username": "new@example.com" },
            "smtp": { "host": "smtp.example.com", "port": 465, "security": "tls", "username": "new@example.com" }
        });
        // Each invalid variant must be rejected BEFORE any storage/keychain effect.
        for (patch, why) in [
            (
                serde_json::json!({"imap": {"host": "im", "port": 993, "security": "tls", "username": "u"}}),
                "host too short",
            ),
            (
                serde_json::json!({"smtp": {"host": "smtp.example.com", "port": 25, "security": "tls", "username": "u"}}),
                "port 25",
            ),
            (
                serde_json::json!({"imap": {"host": "imap.example.com", "port": 993, "security": "plain", "username": "u"}}),
                "bad security",
            ),
            (serde_json::json!({"email": "not-an-email"}), "email"),
        ] {
            let mut input = base.clone();
            for (k, v) in patch.as_object().unwrap() {
                input[k.as_str()] = v.clone();
            }
            let err = dispatch(&s, "connections.imap.create", input)
                .await
                .expect_err(why);
            let wire = serde_json::to_value(&err).unwrap();
            assert_eq!(wire["code"], "BAD_REQUEST", "case: {why}");
            assert!(
                !wire["message"].as_str().unwrap().contains("pw"),
                "no secret in errors"
            );
        }
        // Nothing was persisted by the failed attempts.
        let list = dispatch(&s, "connections.list", serde_json::Value::Null)
            .await
            .unwrap();
        assert_eq!(
            list["connections"].as_array().unwrap().len(),
            1,
            "only the seeded account"
        );
    }

    /// State whose AppState and SyncManager share one synthetic secret
    /// store (never the real keychain), seeded with account acc1
    /// (alice@test.emayl) and old IMAP settings.
    fn state_with_secrets(secrets: Arc<dyn SecretStore>) -> AppState {
        let storage = Arc::new(Storage::open_in_memory().expect("in-memory db"));
        storage
            .upsert_account(&AccountRecord::new("acc1", "alice@test.emayl", "imap"))
            .expect("seed account");
        storage
            .upsert_imap_settings(&mail_storage::ImapSettings {
                account_id: "acc1".into(),
                imap_host: "imap.old.example.com".into(),
                imap_port: 993,
                imap_security: "tls".into(),
                imap_username: "alice@test.emayl".into(),
                smtp_host: "smtp.old.example.com".into(),
                smtp_port: 465,
                smtp_security: "tls".into(),
                smtp_username: "alice@test.emayl".into(),
                auth_method: "password".into(),
                server_saves_sent: false,
            })
            .expect("seed settings");
        let sync = Arc::new(SyncManager::new(
            storage.clone(),
            Arc::new(NoopEvents),
            secrets.clone(),
        ));
        AppState {
            storage,
            sync,
            secrets,
            imap_validator: accepting_validator(),
            create_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// MemoryStore wrapper whose writes fail while `fail_put` is set.
    /// `replace` (the trait default) routes through `put`, so reconnect
    /// failures land here too.
    #[derive(Debug)]
    struct FailPutStore {
        inner: Arc<MemoryStore>,
        fail_put: std::sync::atomic::AtomicBool,
    }

    impl SecretStore for FailPutStore {
        fn put(
            &self,
            account_id: &str,
            secret: &Secret,
        ) -> mail_security::SecurityResult<mail_security::PutReceipt> {
            if self.fail_put.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(mail_security::SecurityError::Keychain(
                    "synthetic put failure".to_string(),
                ));
            }
            self.inner.put(account_id, secret)
        }

        fn restore_version(
            &self,
            account_id: &str,
            previous: mail_security::secrets::PreviousSecret,
        ) -> mail_security::SecurityResult<()> {
            self.inner.restore_version(account_id, previous)
        }

        fn get(&self, account_id: &str) -> mail_security::SecurityResult<Option<Secret>> {
            self.inner.get(account_id)
        }

        fn delete(&self, account_id: &str) -> mail_security::SecurityResult<()> {
            self.inner.delete(account_id)
        }
    }

    /// Seeds one draft and one queued outbox entry for acc1; returns the
    /// draft id. Local mail that reconnect must preserve.
    async fn seed_draft_and_outbox(s: &AppState) -> String {
        let created = dispatch(
            s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Keep me", "message": "draft body",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("seed draft");
        let draft_id = created["id"].as_str().expect("draft id").to_string();
        dispatch(
            s,
            "mail.send",
            serde_json::json!({ "to": [{ "email": "bob@test.emayl" }], "subject": "Queued", "message": "<p>Hello</p>" }),
        )
        .await
        .expect("seed outbox");
        draft_id
    }

    fn reconnect_input() -> serde_json::Value {
        serde_json::json!({
            "email": "alice@test.emayl",
            "password": "new-pw",
            "imap": { "host": "imap.new.example.com", "port": 993, "security": "tls", "username": "alice@test.emayl" },
            "smtp": { "host": "smtp.new.example.com", "port": 465, "security": "tls", "username": "alice@test.emayl" }
        })
    }

    #[tokio::test]
    async fn emayler_oauth_reconnect_keeps_local_mail_and_queued_work() {
        let memory = Arc::new(MemoryStore::new());
        memory.put("acc1", &Secret::Password("old".into())).unwrap();
        let s = state_with_secrets(memory.clone());
        let draft_id = seed_draft_and_outbox(&s).await;
        let grant = Secret::OAuthRefresh {
            provider: "emayler-grant".into(),
            token: "reference".into(),
        };
        let account = save_emayler(&s, "alice@test.emayl".into(), Some("Alice"), grant.clone(), None)
            .await
            .unwrap();
        assert_eq!(account, "acc1");
        assert_eq!(memory.get("acc1").unwrap(), Some(grant));
        assert_eq!(
            s.storage
                .get_account("acc1")
                .unwrap()
                .unwrap()
                .name
                .as_deref(),
            Some("Alice")
        );
        assert!(s
            .storage
            .update_oauth_name("acc1", "alice@test.emayl", "Team")
            .unwrap());
        assert!(!s
            .storage
            .update_oauth_name("acc1", "alice@test.emayl", "Team")
            .unwrap());
        assert!(!s
            .storage
            .update_oauth_name("acc1", "other@test.emayl", "Wrong")
            .unwrap());
        let config = s.storage.get_imap_settings("acc1").unwrap().unwrap();
        assert_eq!(config.auth_method, "xoauth2");
        assert_eq!(config.smtp_host, "smtp.emayler.com");
        assert_eq!(s.storage.list_accounts().unwrap().len(), 1);
        let drafts = dispatch(&s, "drafts.list", serde_json::json!({}))
            .await
            .unwrap();
        assert!(drafts["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == draft_id));
        assert_eq!(
            s.storage
                .list_outbox(Some("queued"))
                .unwrap()
                .iter()
                .filter(|e| e.kind.as_deref() == Some("send"))
                .count(),
            1,
            "queued send preserved (draft uploads ride the same queue)"
        );
    }

    fn emayler_account(s: &AppState, memory: &MemoryStore, id: &str, email: &str, grant: &str) {
        s.storage
            .upsert_account(&AccountRecord::new(id, email, "imap"))
            .unwrap();
        s.storage
            .upsert_imap_settings(&mail_storage::ImapSettings {
                account_id: id.into(),
                imap_host: "imap.emayler.com".into(),
                imap_port: 993,
                imap_security: "tls".into(),
                imap_username: email.into(),
                smtp_host: "smtp.emayler.com".into(),
                smtp_port: 465,
                smtp_security: "tls".into(),
                smtp_username: email.into(),
                auth_method: "xoauth2".into(),
                server_saves_sent: false,
            })
            .unwrap();
        memory
            .put(
                id,
                &Secret::OAuthRefresh {
                    provider: "emayler-grant".into(),
                    token: grant.into(),
                },
            )
            .unwrap();
    }

    fn new_grant() -> Secret {
        Secret::OAuthRefresh {
            provider: "emayler-grant".into(),
            token: "fresh".into(),
        }
    }

    fn config_of(addresses: &[&str]) -> crate::emayler::MailConfig {
        crate::emayler::MailConfig {
            mailboxes: addresses
                .iter()
                .map(|a| crate::emayler::Mailbox {
                    address: (*a).into(),
                    display_name: None,
                })
                .collect(),
        }
    }

    #[tokio::test]
    async fn emayler_login_moves_covered_accounts_and_flags_dropped_ones() {
        use crate::emayler::{adopt, Coverage, Disconnected};
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        // a and b shared the old local grant "old"; c belongs to another login.
        emayler_account(&s, &memory, "acc-a", "a@x.example", "old");
        emayler_account(&s, &memory, "acc-b", "b@x.example", "old");
        emayler_account(&s, &memory, "acc-c", "c@y.example", "other");
        // The old server replaced the grant, so "old" now reaches only a.
        let probe = |secret: Secret, _settings: mail_storage::ImapSettings| async move {
            match secret {
                Secret::OAuthRefresh { token, .. } if token == "old" => {
                    Coverage::Covers(vec!["a@x.example".into()])
                }
                _ => Coverage::Covers(vec!["c@y.example".into()]),
            }
        };
        let outcome = adopt(
            &s,
            new_grant(),
            &["a@x.example".to_string()],
            &config_of(&["a@x.example"]),
            &probe,
        )
        .await
        .unwrap();
        assert_eq!(outcome.id, "acc-a");
        assert_eq!(
            outcome.disconnected,
            vec![Disconnected {
                address: "b@x.example".into(),
                account_id: "acc-b".into()
            }]
        );
        // a moved onto the new token family, in place.
        assert_eq!(memory.get("acc-a").unwrap(), Some(new_grant()));
        assert_eq!(
            s.storage.get_account("acc-a").unwrap().unwrap().status,
            "active"
        );
        // b is broken on purpose and says so; c is untouched.
        assert_eq!(
            s.storage.get_account("acc-b").unwrap().unwrap().status,
            "auth_failed"
        );
        assert_eq!(
            s.storage.get_account("acc-c").unwrap().unwrap().status,
            "active"
        );
        // No duplicates: acc1, a, b, c.
        assert_eq!(s.storage.list_accounts().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn first_mailbox_opens_the_inbox_and_the_rest_finish_afterwards() {
        use crate::emayler::{adopt_first, finish_rest, RestOutcome};
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        let addresses: Vec<String> = ["one@x.example", "two@x.example", "three@x.example"].map(String::from).to_vec();
        let selected = config_of(&["one@x.example", "two@x.example", "three@x.example"]);
        let before = s.storage.list_accounts().unwrap().len();
        let (outcome, rest) = adopt_first(&s, new_grant(), &addresses, &selected, Vec::new(), true, u64::MAX).await.unwrap();
        // Only the first mailbox exists, it is the default, and the rest are pending.
        assert_eq!(s.storage.list_accounts().unwrap().len(), before + 1);
        let default = s.storage.list_accounts().unwrap().into_iter().find(|a| a.is_default).unwrap();
        assert_eq!(default.id, outcome.id);
        assert_eq!(default.email, "one@x.example");
        assert_eq!(outcome.pending, rest);
        assert_eq!(rest, vec!["two@x.example".to_string(), "three@x.example".to_string()]);
        let done = finish_rest(&s, &new_grant(), &rest, vec![Ok(()), Ok(())], &selected, &[], u64::MAX, None).await;
        assert_eq!(done, RestOutcome { saved: 2, failed: Vec::new() });
        assert_eq!(s.storage.list_accounts().unwrap().len(), before + 3);
        // The default never moved while the others were added.
        assert_eq!(s.storage.list_accounts().unwrap().into_iter().find(|a| a.is_default).unwrap().id, outcome.id);
    }

    #[tokio::test]
    async fn a_removed_mailbox_is_not_recreated_by_the_background_save() {
        use crate::emayler::{finish_rest, is_cancelled, note_removed, RestOutcome};
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        let selected = config_of(&["gone@x.example", "kept@x.example"]);
        let rest: Vec<String> = ["gone@x.example", "kept@x.example"].map(String::from).to_vec();
        let before = s.storage.list_accounts().unwrap().len();
        // A sign-in that started before the removal is cancelled for that
        // address only; a later sign-in is not.
        let login = crate::emayler::next_login_for_tests();
        note_removed("Gone@x.example");
        assert!(is_cancelled("gone@x.example", login));
        assert!(!is_cancelled("kept@x.example", login));
        assert!(!is_cancelled("gone@x.example", crate::emayler::next_login_for_tests()));
        let done = finish_rest(&s, &new_grant(), &rest, vec![Ok(()), Ok(())], &selected, &[], login, None).await;
        assert_eq!(done, RestOutcome { saved: 1, failed: Vec::new() });
        let emails: Vec<String> = s.storage.list_accounts().unwrap().into_iter().map(|a| a.email).collect();
        assert_eq!(emails.len(), before + 1);
        assert!(!emails.iter().any(|e| e == "gone@x.example"));
    }

    #[tokio::test]
    async fn save_refuses_a_cancelled_mailbox_under_the_create_lock() {
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        let before = s.storage.list_accounts().unwrap().len();
        let yes = || true;
        let err = save_emayler(&s, "late@x.example".into(), None, new_grant(), Some(&yes)).await;
        assert!(err.is_err());
        assert_eq!(s.storage.list_accounts().unwrap().len(), before);
    }

    #[tokio::test]
    async fn wiping_cancels_in_flight_sign_ins() {
        let s = state();
        let login = crate::emayler::next_login_for_tests();
        assert!(!crate::emayler::is_cancelled("any@x.example", login));
        dispatch(&s, "user.delete", serde_json::json!({})).await.expect("wipe");
        assert!(crate::emayler::is_cancelled("any@x.example", login));
        assert!(!crate::emayler::is_cancelled("any@x.example", crate::emayler::next_login_for_tests()));
    }

    #[tokio::test]
    async fn a_cancelled_first_mailbox_is_not_saved() {
        use crate::emayler::{adopt_first, note_removed};
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        let before = s.storage.list_accounts().unwrap().len();
        let login = crate::emayler::next_login_for_tests();
        note_removed("first@x.example");
        let addresses = vec!["first@x.example".to_string()];
        let err = adopt_first(&s, new_grant(), &addresses, &config_of(&["first@x.example"]), Vec::new(), true, login).await;
        assert!(err.is_err());
        assert_eq!(s.storage.list_accounts().unwrap().len(), before);
    }

    #[tokio::test]
    async fn the_background_job_gives_up_instead_of_holding_the_lock_forever() {
        use crate::emayler::{run_background, RestOutcome};
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        let rest = vec!["slow@x.example".to_string()];
        // A probe that never finishes models a hung network/keychain call.
        let hung = tokio::spawn(async {
            std::future::pending::<()>().await;
            Vec::new()
        });
        let done = run_background(
            &s,
            &new_grant(),
            &rest,
            hung,
            &config_of(&["slow@x.example"]),
            &[],
            u64::MAX,
            std::time::Duration::from_millis(100),
        )
        .await;
        assert_eq!(done, RestOutcome { saved: 0, failed: rest.clone() });
    }

    #[tokio::test]
    async fn an_expired_deadline_stops_between_mailboxes_without_saving_or_dropping_a_save() {
        use crate::emayler::{finish_rest, RestOutcome};
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        let rest: Vec<String> = ["late1@x.example", "late2@x.example"].map(String::from).to_vec();
        let before = s.storage.list_accounts().unwrap().len();
        let expired = tokio::time::Instant::now() - std::time::Duration::from_secs(1);
        let done = finish_rest(&s, &new_grant(), &rest, vec![Ok(()), Ok(())], &config_of(&["late1@x.example", "late2@x.example"]), &[], u64::MAX, Some(expired)).await;
        assert_eq!(done, RestOutcome { saved: 0, failed: rest.clone() });
        assert_eq!(s.storage.list_accounts().unwrap().len(), before);
    }

    #[tokio::test]
    async fn save_gives_up_waiting_for_a_stuck_create_lock() {
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        let _held = s.create_lock.lock().await;
        let no = || false;
        let err = save_emayler(&s, "late@x.example".into(), None, new_grant(), Some(&no)).await;
        assert!(err.is_err());
    }

    #[tokio::test]
    async fn reconnecting_a_mailbox_keeps_the_default_account() {
        use crate::emayler::adopt_first;
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        emayler_account(&s, &memory, "acc-b", "b@x.example", "old");
        s.storage.set_default_account("acc1").unwrap();
        let addresses = vec!["b@x.example".to_string()];
        adopt_first(&s, new_grant(), &addresses, &config_of(&["b@x.example"]), Vec::new(), false, u64::MAX).await.unwrap();
        let default = s.storage.list_accounts().unwrap().into_iter().find(|a| a.is_default).unwrap();
        assert_eq!(default.id, "acc1");
        adopt_first(&s, new_grant(), &addresses, &config_of(&["b@x.example"]), Vec::new(), true, u64::MAX).await.unwrap();
        let default = s.storage.list_accounts().unwrap().into_iter().find(|a| a.is_default).unwrap();
        assert_eq!(default.id, "acc-b");
    }

    #[tokio::test]
    async fn account_prefs_reject_bad_values_and_never_lose_concurrent_fields() {
        let s = Arc::new(state());
        s.storage.upsert_account(&AccountRecord::new("acc2", "bob@test.emayl", "imap")).unwrap();
        for bad in [
            serde_json::json!({"accountId":"acc2","mailboxName":{"a":1}}),
            serde_json::json!({"accountId":"acc2","newMailNotifications":"sometimes"}),
            serde_json::json!({"accountId":"acc2","mailboxAiOff":"yes"}),
        ] {
            assert!(dispatch(&s, "connections.savePrefs", bad).await.is_err());
        }
        assert!(dispatch(&s, "settings.save", serde_json::json!({"mailboxColor": 5})).await.is_err());
        let (a, b) = tokio::join!(
            dispatch(&s, "connections.savePrefs", serde_json::json!({"accountId":"acc2","mailboxName":"Work"})),
            dispatch(&s, "connections.savePrefs", serde_json::json!({"accountId":"acc2","mailboxColor":"#112233"})),
        );
        a.unwrap();
        b.unwrap();
        let prefs = dispatch(&s, "connections.prefs", serde_json::json!({"accountId":"acc2"})).await.unwrap();
        assert_eq!(prefs["mailboxName"], "Work");
        assert_eq!(prefs["mailboxColor"], "#112233");
    }

    #[tokio::test]
    async fn emayler_login_treats_a_revoked_grant_as_dropped_and_a_network_error_as_unknown() {
        use crate::emayler::{adopt, Coverage};
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        emayler_account(&s, &memory, "acc-a", "a@x.example", "old");
        emayler_account(&s, &memory, "acc-d", "d@z.example", "flaky");
        let probe = |secret: Secret, _settings: mail_storage::ImapSettings| async move {
            match secret {
                Secret::OAuthRefresh { token, .. } if token == "old" => Coverage::Revoked,
                _ => Coverage::Unknown,
            }
        };
        let outcome = adopt(
            &s,
            new_grant(),
            &["new@x.example".to_string()],
            &config_of(&["new@x.example"]),
            &probe,
        )
        .await
        .unwrap();
        let names: Vec<_> = outcome
            .disconnected
            .iter()
            .map(|d| d.address.as_str())
            .collect();
        assert_eq!(names, vec!["a@x.example"]);
        assert_eq!(
            s.storage.get_account("acc-d").unwrap().unwrap().status,
            "active"
        );
    }

    #[tokio::test]
    async fn reconnecting_a_dropped_account_restores_it_in_place() {
        use crate::emayler::{adopt, Coverage};
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        emayler_account(&s, &memory, "acc-a", "a@x.example", "old");
        s.storage
            .set_account_status("acc-a", "auth_failed")
            .unwrap();
        let draft_before = s.storage.list_accounts().unwrap().len();
        // The server now covers a and b (consent page preselected both).
        let probe = |_: Secret, _: mail_storage::ImapSettings| async { Coverage::Unknown };
        let outcome = adopt(
            &s,
            new_grant(),
            &["a@x.example".to_string(), "b@x.example".to_string()],
            &config_of(&["a@x.example", "b@x.example"]),
            &probe,
        )
        .await
        .unwrap();
        assert!(outcome.disconnected.is_empty());
        assert_eq!(outcome.id, "acc-a");
        assert_eq!(
            s.storage.get_account("acc-a").unwrap().unwrap().status,
            "active"
        );
        assert_eq!(memory.get("acc-a").unwrap(), Some(new_grant()));
        assert_eq!(s.storage.list_accounts().unwrap().len(), draft_before + 1);
    }

    #[tokio::test]
    async fn imap_reconnect_replaces_credential_and_preserves_mail() {
        let memory = Arc::new(MemoryStore::new());
        memory
            .put("acc1", &Secret::Password("old-pw".to_string()))
            .expect("seed old credential");
        let s = state_with_secrets(memory.clone());
        let draft_id = seed_draft_and_outbox(&s).await;

        let out = dispatch(&s, "connections.imap.create", reconnect_input())
            .await
            .expect("reconnect");
        assert_eq!(out["id"], serde_json::json!("acc1"), "same account id");

        // Credential replaced under the same account id.
        assert_eq!(
            memory.get("acc1").expect("get credential"),
            Some(Secret::Password("new-pw".to_string()))
        );
        // Still exactly one account, now with the new settings.
        let accounts = s.storage.list_accounts().expect("accounts");
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, "acc1");
        let settings = s
            .storage
            .get_imap_settings("acc1")
            .expect("settings")
            .expect("settings present");
        assert_eq!(settings.imap_host, "imap.new.example.com");
        // Draft and queued outbox entry survived the reconnect.
        let drafts = dispatch(&s, "drafts.list", serde_json::json!({}))
            .await
            .expect("list drafts");
        assert!(
            drafts["threads"]
                .as_array()
                .expect("draft threads")
                .iter()
                .any(|d| d["id"] == draft_id.as_str()),
            "draft preserved: {drafts}"
        );
        let queued: Vec<_> = s
            .storage
            .list_outbox(Some("queued"))
            .expect("outbox")
            .into_iter()
            .filter(|e| e.kind.as_deref() == Some("send"))
            .collect();
        assert_eq!(queued.len(), 1, "queued send preserved");
    }

    #[tokio::test]
    async fn imap_reconnect_write_failure_preserves_mail_and_credential() {
        let inner = Arc::new(MemoryStore::new());
        inner
            .put("acc1", &Secret::Password("old-pw".to_string()))
            .expect("seed old credential");
        let failing = Arc::new(FailPutStore {
            inner: inner.clone(),
            fail_put: std::sync::atomic::AtomicBool::new(true),
        });
        let s = state_with_secrets(failing);
        let draft_id = seed_draft_and_outbox(&s).await;

        let err = dispatch(&s, "connections.imap.create", reconnect_input())
            .await
            .expect_err("synthetic credential write failure");
        let wire = serde_json::to_value(&err).expect("wire");
        assert!(
            wire["message"]
                .as_str()
                .expect("message")
                .contains("could not store credentials"),
            " surfaced as engine error: {wire}"
        );

        // Existing account, settings and credential are all untouched.
        let accounts = s.storage.list_accounts().expect("accounts");
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, "acc1", "same account id");
        let settings = s
            .storage
            .get_imap_settings("acc1")
            .expect("settings")
            .expect("settings present");
        assert_eq!(settings.imap_host, "imap.old.example.com");
        assert_eq!(
            inner.get("acc1").expect("get credential"),
            Some(Secret::Password("old-pw".to_string())),
            "old credential still current"
        );
        // Draft and queued outbox entry survived the failed reconnect.
        let drafts = dispatch(&s, "drafts.list", serde_json::json!({}))
            .await
            .expect("list drafts");
        assert!(
            drafts["threads"]
                .as_array()
                .expect("draft threads")
                .iter()
                .any(|d| d["id"] == draft_id.as_str()),
            "draft preserved: {drafts}"
        );
        let queued: Vec<_> = s
            .storage
            .list_outbox(Some("queued"))
            .expect("outbox")
            .into_iter()
            .filter(|e| e.kind.as_deref() == Some("send"))
            .collect();
        assert_eq!(queued.len(), 1, "queued send preserved");
    }

    #[tokio::test]
    async fn imap_first_create_still_creates_account_and_credential() {
        let memory = Arc::new(MemoryStore::new());
        let s = state_with_secrets(memory.clone());
        let out = dispatch(
            &s,
            "connections.imap.create",
            serde_json::json!({
                "email": "bob@test.emayl",
                "password": "bob-pw",
                "imap": { "host": "imap.bob.example.com", "port": 993, "security": "tls", "username": "bob@test.emayl" },
                "smtp": { "host": "smtp.bob.example.com", "port": 465, "security": "tls", "username": "bob@test.emayl" }
            }),
        )
        .await
        .expect("first create");
        let id = out["id"].as_str().expect("new id").to_string();
        assert_ne!(id, "acc1", "first connection mints a new account id");
        assert_eq!(s.storage.list_accounts().expect("accounts").len(), 2);
        assert_eq!(
            memory.get(&id).expect("get credential"),
            Some(Secret::Password("bob-pw".to_string()))
        );
        assert!(s
            .storage
            .get_imap_settings(&id)
            .expect("settings")
            .is_some());
    }

    #[tokio::test]
    async fn imap_reconnect_bad_candidate_credential_rejected_before_any_write() {
        // Synthetic validator that always fails the login and records the
        // candidate password it was asked to validate.
        let seen_passwords = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let recorded = seen_passwords.clone();
        let validator: ImapLoginValidator = Arc::new(move |_, _, _, _, password| {
            let recorded = recorded.clone();
            Box::pin(async move {
                recorded.lock().unwrap().push(password);
                Err("synthetic auth failure".to_string())
            })
        });
        let memory = Arc::new(MemoryStore::new());
        memory
            .put("acc1", &Secret::Password("old-pw".to_string()))
            .expect("seed old credential");
        let mut s = state_with_secrets(memory.clone());
        s.imap_validator = validator;

        let err = dispatch(&s, "connections.imap.create", reconnect_input())
            .await
            .expect_err("typo'd credential must be rejected");
        let wire = serde_json::to_value(&err).expect("wire");
        assert!(
            wire["message"]
                .as_str()
                .expect("message")
                .contains("IMAP login failed"),
            "surfaced as login failure: {wire}"
        );
        assert_eq!(
            *seen_passwords.lock().unwrap(),
            vec!["new-pw".to_string()],
            "validator saw the candidate credential"
        );
        assert_eq!(
            memory.get("acc1").expect("get credential"),
            Some(Secret::Password("old-pw".to_string())),
            "old credential still current — pointer never flipped"
        );
        assert_eq!(
            s.storage
                .get_imap_settings("acc1")
                .expect("settings read")
                .expect("settings present")
                .imap_host,
            "imap.old.example.com",
            "settings untouched"
        );
        assert_eq!(s.storage.list_accounts().expect("accounts").len(), 1);

        // A brand-new account with a bad credential is not created either.
        let mut bob = reconnect_input();
        bob["email"] = serde_json::json!("bob@test.emayl");
        bob["imap"]["username"] = serde_json::json!("bob@test.emayl");
        bob["smtp"]["username"] = serde_json::json!("bob@test.emayl");
        dispatch(&s, "connections.imap.create", bob)
            .await
            .expect_err("new account with bad credential rejected");
        assert_eq!(
            s.storage.list_accounts().expect("accounts").len(),
            1,
            "no half-registered account"
        );
    }

    #[tokio::test]
    async fn imap_reconnect_persist_failure_rolls_credential_pointer_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("reconnect-rollback.db");
        let storage = Arc::new(Storage::open(&db_path).expect("open db"));
        storage
            .upsert_account(&AccountRecord::new("acc1", "alice@test.emayl", "imap"))
            .expect("seed account");
        storage
            .upsert_imap_settings(&mail_storage::ImapSettings {
                account_id: "acc1".into(),
                imap_host: "imap.old.example.com".into(),
                imap_port: 993,
                imap_security: "tls".into(),
                imap_username: "alice@test.emayl".into(),
                smtp_host: "smtp.old.example.com".into(),
                smtp_port: 465,
                smtp_security: "tls".into(),
                smtp_username: "alice@test.emayl".into(),
                auth_method: "password".into(),
                server_saves_sent: false,
            })
            .expect("seed settings");
        // Sabotage only the settings upsert (the second persist step) via
        // a side connection; the account upsert before it still succeeds,
        // reproducing a crash/failure between credential flip and persist.
        {
            let conn = rusqlite::Connection::open(&db_path).expect("side connection");
            conn.execute_batch(
                "CREATE TRIGGER synthetic_settings_fail BEFORE INSERT ON imap_settings \
                 BEGIN SELECT RAISE(ABORT, 'synthetic persist failure'); END;\
                 CREATE TRIGGER synthetic_settings_fail_upd BEFORE UPDATE ON imap_settings \
                 BEGIN SELECT RAISE(ABORT, 'synthetic persist failure'); END;",
            )
            .expect("install sabotage trigger");
        }

        let memory = Arc::new(MemoryStore::new());
        memory
            .put("acc1", &Secret::Password("old-pw".to_string()))
            .expect("seed old credential");
        let sync = Arc::new(SyncManager::new(
            storage.clone(),
            Arc::new(NoopEvents),
            memory.clone(),
        ));
        let s = AppState {
            storage,
            sync,
            secrets: memory.clone(),
            imap_validator: accepting_validator(),
            create_lock: tokio::sync::Mutex::new(()),
        };

        dispatch(&s, "connections.imap.create", reconnect_input())
            .await
            .expect_err("persist failure must surface");

        assert_eq!(
            memory.get("acc1").expect("get credential"),
            Some(Secret::Password("old-pw".to_string())),
            "pointer rolled back to the old password"
        );
        assert_eq!(
            s.storage
                .get_imap_settings("acc1")
                .expect("settings read")
                .expect("settings present")
                .imap_host,
            "imap.old.example.com",
            "old settings still paired with the old password"
        );
    }

    #[tokio::test]
    async fn concurrent_reconnects_keep_password_paired_with_settings() {
        let memory = Arc::new(MemoryStore::new());
        memory
            .put("acc1", &Secret::Password("old-pw".to_string()))
            .expect("seed old credential");
        let mut s = state_with_secrets(memory.clone());
        // A validator that pauses mid-login widens the race window so
        // the create lock is genuinely load-bearing in this test.
        let slow: ImapLoginValidator = Arc::new(|_, _, _, _, _| {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(25)).await;
                Ok(())
            })
        });
        s.imap_validator = slow;
        let input_a = serde_json::json!({
            "email": "alice@test.emayl",
            "password": "pw-a",
            "imap": { "host": "imap-a.example.com", "port": 993, "security": "tls", "username": "alice@test.emayl" },
            "smtp": { "host": "smtp-a.example.com", "port": 465, "security": "tls", "username": "alice@test.emayl" }
        });
        let input_b = serde_json::json!({
            "email": "alice@test.emayl",
            "password": "pw-b",
            "imap": { "host": "imap-b.example.com", "port": 993, "security": "tls", "username": "alice@test.emayl" },
            "smtp": { "host": "smtp-b.example.com", "port": 465, "security": "tls", "username": "alice@test.emayl" }
        });

        let (res_a, res_b) = tokio::join!(
            dispatch(&s, "connections.imap.create", input_a),
            dispatch(&s, "connections.imap.create", input_b),
        );
        res_a.expect("reconnect A");
        res_b.expect("reconnect B");

        let settings = s
            .storage
            .get_imap_settings("acc1")
            .expect("settings read")
            .expect("settings present");
        let secret = memory.get("acc1").expect("get credential");
        let paired = (settings.imap_host == "imap-a.example.com"
            && secret == Some(Secret::Password("pw-a".to_string())))
            || (settings.imap_host == "imap-b.example.com"
                && secret == Some(Secret::Password("pw-b".to_string())));
        assert!(
            paired,
            "settings {} must pair with its own password, got {secret:?}",
            settings.imap_host
        );
    }

    #[tokio::test]
    async fn imap_login_validation_times_out_against_a_stalled_server() {
        // Accept TCP and HOLD the sockets open without ever speaking:
        // the TLS handshake then waits for server bytes that never
        // come, so only the timeout can end the validation.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });

        let started = std::time::Instant::now();
        let err = validate_imap_login(
            "127.0.0.1",
            port,
            "tls",
            "user@example.com",
            "candidate-pw".to_string(),
            Duration::from_millis(300),
        )
        .await
        .expect_err("a stalled server must time out, not hang the create unit");

        assert!(
            err.contains("did not complete the login"),
            "bounded timeout error: {err}"
        );
        assert!(!err.contains("candidate-pw"), "no secret in errors");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the validation returned promptly"
        );
    }

    #[tokio::test]
    async fn imap_first_create_persist_failure_leaves_no_half_registered_account() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("first-create-rollback.db");
        let storage = Arc::new(Storage::open(&db_path).expect("open db"));
        storage
            .upsert_account(&AccountRecord::new("acc1", "alice@test.emayl", "imap"))
            .expect("seed account");
        // Same sabotage as the reconnect rollback test, but for a
        // brand-new account: the account row commits, the settings
        // upsert fails, and the rollback must remove BOTH the row and
        // the just-stored secret.
        {
            let conn = rusqlite::Connection::open(&db_path).expect("side connection");
            conn.execute_batch(
                "CREATE TRIGGER synthetic_settings_fail BEFORE INSERT ON imap_settings \
                 BEGIN SELECT RAISE(ABORT, 'synthetic persist failure'); END;\
                 CREATE TRIGGER synthetic_settings_fail_upd BEFORE UPDATE ON imap_settings \
                 BEGIN SELECT RAISE(ABORT, 'synthetic persist failure'); END;",
            )
            .expect("install sabotage trigger");
        }
        let memory = Arc::new(MemoryStore::new());
        let sync = Arc::new(SyncManager::new(
            storage.clone(),
            Arc::new(NoopEvents),
            memory.clone(),
        ));
        let s = AppState {
            storage,
            sync,
            secrets: memory.clone(),
            imap_validator: accepting_validator(),
            create_lock: tokio::sync::Mutex::new(()),
        };
        let bob_input = serde_json::json!({
            "email": "bob@test.emayl",
            "password": "bob-pw",
            "imap": { "host": "imap.bob.example.com", "port": 993, "security": "tls", "username": "bob@test.emayl" },
            "smtp": { "host": "smtp.bob.example.com", "port": 465, "security": "tls", "username": "bob@test.emayl" }
        });

        dispatch(&s, "connections.imap.create", bob_input.clone())
            .await
            .expect_err("persist failure must surface");

        assert_eq!(
            s.storage.list_accounts().expect("accounts").len(),
            1,
            "the half-registered account row was rolled back"
        );

        // The same create succeeds once the failure clears: no
        // half-state survives to poison the retry.
        {
            let conn = rusqlite::Connection::open(&db_path).expect("side connection");
            conn.execute_batch(
                "DROP TRIGGER synthetic_settings_fail; \
                 DROP TRIGGER synthetic_settings_fail_upd;",
            )
            .expect("clear sabotage trigger");
        }
        let out = dispatch(&s, "connections.imap.create", bob_input)
            .await
            .expect("retry succeeds after the failure clears");
        let id = out["id"].as_str().expect("new id").to_string();
        assert_eq!(
            s.storage.list_accounts().expect("accounts").len(),
            2,
            "the retried create registered fully"
        );
        assert_eq!(
            memory.get(&id).expect("get credential"),
            Some(Secret::Password("bob-pw".to_string()))
        );
        assert!(s
            .storage
            .get_imap_settings(&id)
            .expect("settings")
            .is_some());
    }

    #[tokio::test]
    #[ignore = "touches the real macOS keychain; run locally with --ignored"]
    async fn imap_create_roundtrip_real_keychain() {
        let s = state();
        let out = dispatch(
            &s,
            "connections.imap.create",
            serde_json::json!({
                "email": "greenmail@test.emayl",
                "name": "GreenMail",
                "password": "password123",
                "imap": { "host": "127.0.0.1", "port": 3143, "security": "tls", "username": "greenmail@test.emayl" },
                "smtp": { "host": "127.0.0.1", "port": 3025, "security": "tls", "username": "greenmail@test.emayl" }
            }),
        ).await
        .expect("create");
        let id = out["id"].as_str().unwrap().to_string();

        // Account persisted with normalized email and became the default? (seeded acc1 exists, so not default)
        let list = dispatch(&s, "connections.list", serde_json::Value::Null)
            .await
            .unwrap();
        let created = list["connections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id.as_str())
            .expect("account");
        assert_eq!(created["email"], "greenmail@test.emayl");
        assert_eq!(created["providerId"], "imap");
        assert_eq!(created["name"], "GreenMail");

        // Secret is in the keychain (not the DB), and reads return it.
        let keychain = mail_security::secrets::KeychainStore::new();
        let secret = keychain.get(&id).expect("keychain get").expect("present");
        assert!(
            matches!(secret, mail_security::secrets::Secret::Password(p) if p == "password123")
        );
        keychain.delete(&id).expect("cleanup keychain");
        dispatch(&s, "connections.delete", serde_json::json!({ "id": id }))
            .await
            .expect("cleanup account");
    }

    #[tokio::test]
    async fn account_prefs_work_for_non_default_accounts() {
        let s = state();
        s.storage.upsert_account(&AccountRecord::new("acc2", "bob@test.emayl", "imap")).unwrap();
        dispatch(&s, "connections.savePrefs", serde_json::json!({"accountId":"acc2","mailboxName":"Work","mailboxColor":"#112233","personalSignature":"Bob","notAllowed":"x"})).await.unwrap();
        let bob = dispatch(&s, "connections.prefs", serde_json::json!({"accountId":"acc2"})).await.unwrap();
        assert_eq!(bob["mailboxName"], "Work");
        assert_eq!(bob["personalSignature"], "Bob");
        assert!(bob.get("notAllowed").is_none());
        // The default account's prefs and the global settings are untouched.
        let alice = dispatch(&s, "connections.prefs", serde_json::json!({"accountId":"acc1"})).await.unwrap();
        assert!(alice.get("mailboxName").is_none());
        let global = dispatch(&s, "settings.get", serde_json::Value::Null).await.unwrap();
        assert!(global["settings"].get("mailboxName").is_none());
        // Partial saves merge; unknown accounts are rejected.
        dispatch(&s, "connections.savePrefs", serde_json::json!({"accountId":"acc2","newMailNotifications":"none"})).await.unwrap();
        let bob = dispatch(&s, "connections.prefs", serde_json::json!({"accountId":"acc2"})).await.unwrap();
        assert_eq!(bob["mailboxName"], "Work");
        assert_eq!(bob["newMailNotifications"], "none");
        assert!(dispatch(&s, "connections.prefs", serde_json::json!({"accountId":"nope"})).await.is_err());
        assert!(dispatch(&s, "connections.savePrefs", serde_json::json!({"accountId":"nope","mailboxName":"x"})).await.is_err());
    }

    #[tokio::test]
    async fn preferences_follow_the_mailbox() {
        let s = state();
        s.storage.upsert_account(&AccountRecord::new("acc2", "bob@test.emayl", "imap")).unwrap();
        for (id, level) in [("acc1", "none"), ("acc2", "important")] {
            s.storage.set_default_account(id).unwrap();
            dispatch(&s, "settings.save", serde_json::json!({"defaultEmailAlias": id, "newMailNotifications": level})).await.unwrap();
        }
        s.storage.set_default_account("acc1").unwrap();
        let result = dispatch(&s, "settings.get", serde_json::Value::Null).await.unwrap();
        assert_eq!(result["settings"]["defaultEmailAlias"], "acc1");
        assert_eq!(result["settings"]["newMailNotifications"], "none");
    }

    #[tokio::test]
    async fn user_delete_wipes_local_data() {
        let s = state();
        assert_eq!(s.storage.mailbox_volume("missing").unwrap(), (0,0));
        assert_eq!(s.storage.removal_summary(None).unwrap().0, 1);
        assert_eq!(s.storage.removal_summary(Some("missing")).unwrap(), (0, 0, 0));
        // Settings exist before the wipe.
        dispatch(
            &s,
            "settings.save",
            serde_json::json!({ "colorTheme": "dark" }),
        )
        .await
        .expect("save");
        assert_eq!(
            s.storage.list_accounts().expect("accounts").len(),
            1,
            "seeded account present"
        );
        let out = dispatch(&s, "user.delete", serde_json::Value::Null)
            .await
            .expect("delete");
        assert_eq!(out["success"], serde_json::json!(true));
        assert!(s.storage.list_accounts().expect("accounts").is_empty());
        assert!(s
            .storage
            .get_setting("userSettings")
            .expect("setting")
            .is_none());
    }

    #[tokio::test]
    async fn not_ready_is_explicit() {
        // Still-unwired procedures stay honest NOT_IMPLEMENTED errors
        // rather than fake successes.
        let s = state();
        let err = dispatch(&s, "ai.compose", serde_json::Value::Null)
            .await
            .expect_err("ai not ready");
        let wire = serde_json::to_value(&err).expect("wire");
        assert_eq!(wire["code"], "NOT_IMPLEMENTED");
        assert!(wire["message"].as_str().unwrap().contains("ai.compose"));
    }

    #[tokio::test]
    async fn alias_selection_is_scoped_and_pinned_until_delivery() {
        let s = state();
        let address = "private@test.emayl";
        let payload = serde_json::json!({"fromEmail":address,"to":[{"email":"bob@test.emayl"}],"subject":"Hello","message":"Body"});
        assert!(dispatch(&s, "mail.send", payload.clone()).await.is_err());
        assert!(s.storage.list_outbox(None).unwrap().is_empty());
        s.storage
            .upsert_imap_settings(&mail_storage::ImapSettings {
                account_id: "acc1".into(),
                imap_host: "imap.emayler.com".into(),
                imap_port: 993,
                imap_username: "alice@test.emayl".into(),
                imap_security: "tls".into(),
                smtp_host: "smtp.emayler.com".into(),
                smtp_port: 465,
                smtp_security: "tls".into(),
                smtp_username: "alice@test.emayl".into(),
                auth_method: "password".into(),
                server_saves_sent: false,
            })
            .unwrap();
        mail_sync::aliases::remember(
            &s.storage,
            "acc1",
            "alice@test.emayl",
            mail_sync::aliases::Alias {
                email: address.into(),
                expires_at: None,
            },
        )
        .unwrap();
        let senders = dispatch(&s, "mail.getEmailAliases", serde_json::Value::Null)
            .await
            .unwrap();
        assert_eq!(senders[0]["aliasProvider"], "EMayler");
        assert_eq!(senders[1]["email"], address);
        dispatch(&s, "mail.send", payload).await.unwrap();
        let queued = s.storage.list_outbox(Some("queued")).unwrap();
        let wire: serde_json::Value = serde_json::from_str(&queued[0].payload_json).unwrap();
        assert_eq!(wire["message"]["fromEmail"], address);
        s.storage.delete_account("acc1").unwrap();
        assert!(
            mail_sync::aliases::list(&s.storage, "acc1", "alice@test.emayl")
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn mail_send_queues_to_outbox() {
        let s = state();
        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({ "to": [{ "email": "bob@test.emayl" }], "subject": "Hi", "message": "<p>Hello</p>" }),
        )
        .await
        .expect("send");
        assert_eq!(out["success"], serde_json::json!(true));
        // The outbox has exactly one queued entry carrying the wrapped payload.
        let queued = s.storage.list_outbox(Some("queued")).expect("outbox");
        assert_eq!(queued.len(), 1);
        // The returned id identifies that entry so the client can wait
        // for a truthful sent/queued outcome instead of guessing.
        assert_eq!(out["outboxId"], serde_json::json!(queued[0].id));
        let payload: serde_json::Value =
            serde_json::from_str(&queued[0].payload_json).expect("payload");
        assert_eq!(payload["accountId"], serde_json::json!("acc1"));
        assert_eq!(payload["message"]["subject"], serde_json::json!("Hi"));
        assert_eq!(payload["message"]["bodyText"], serde_json::json!("Hello"));
        // The UI-visible metadata stays out of the payload (attachments default empty).
        assert!(payload["message"].get("draftId").is_none());
    }

    #[tokio::test]
    async fn unknown_procedure() {
        let s = state();
        let err = dispatch(&s, "mail.nope", serde_json::Value::Null)
            .await
            .expect_err("unknown");
        let wire = serde_json::to_value(&err).expect("wire");
        assert_eq!(wire["code"], "NOT_FOUND");
    }

    #[tokio::test]
    async fn connections_wire_shapes() {
        let s = state();
        let list = dispatch(&s, "connections.list", serde_json::Value::Null)
            .await
            .expect("list");
        // Mock/contract: { connections: [...], disconnectedIds: [] } with
        // explicit picture:null and a createdAt string per connection.
        assert_eq!(list["disconnectedIds"], serde_json::json!([]));
        let conn = &list["connections"][0];
        assert_eq!(conn["id"], serde_json::json!("acc1"));
        assert_eq!(conn["email"], serde_json::json!("alice@test.emayl"));
        assert_eq!(conn["name"], serde_json::Value::Null);
        assert_eq!(conn["picture"], serde_json::Value::Null);
        assert!(
            conn["createdAt"]
                .as_str()
                .map(|s| !s.is_empty())
                .unwrap_or(false),
            "createdAt: {conn}"
        );
        assert_eq!(conn["providerId"], serde_json::json!("imap"));

        let default = dispatch(&s, "connections.getDefault", serde_json::Value::Null)
            .await
            .expect("default");
        assert_eq!(default["id"], serde_json::json!("acc1"));
        assert_eq!(default["email"], serde_json::json!("alice@test.emayl"));
        assert_eq!(default["name"], serde_json::Value::Null);
        assert_eq!(default["picture"], serde_json::Value::Null);
        assert!(
            default["createdAt"].is_string(),
            "createdAt present: {default}"
        );
        assert_eq!(default["providerId"], serde_json::json!("imap"));
    }

    #[tokio::test]
    async fn connections_list_disconnected_ids_only_auth_or_disabled() {
        let s = state();
        for (id, status) in [
            ("acc-degraded", "outbox_degraded"),
            ("acc-auth", "auth_failed"),
            ("acc-disabled", "disabled"),
            ("acc-active", "active"),
        ] {
            let mut account = AccountRecord::new(id, format!("{id}@test.emayl"), "imap");
            account.status = status.to_string();
            s.storage.upsert_account(&account).expect("seed account");
        }
        let list = dispatch(&s, "connections.list", serde_json::Value::Null)
            .await
            .expect("list");
        let mut disconnected: Vec<&str> = list["disconnectedIds"]
            .as_array()
            .expect("array")
            .iter()
            .map(|v| v.as_str().expect("id"))
            .collect();
        disconnected.sort_unstable();
        assert_eq!(disconnected, vec!["acc-auth", "acc-disabled"]);
    }

    fn seed_message(
        s: &AppState,
        account: &str,
        mailbox: &str,
        thread_id: &str,
        message: &mail_core::ParsedMessage,
        uid: u64,
    ) {
        let mut mb = mail_core::Mailbox::new(mailbox, account, "INBOX", 1);
        mb.special_use = Some("\\Inbox".to_string());
        s.storage.upsert_mailbox(&mb).expect("mailbox");
        s.storage
            .upsert_parsed_message(account, mailbox, thread_id, uid, message)
            .expect("message");
    }

    fn sample_message(
        id: &str,
        thread_id: &str,
        subject: &str,
        unread: bool,
    ) -> mail_core::ParsedMessage {
        mail_core::ParsedMessage {
            id: id.to_string(),
            title: "Alice".to_string(),
            subject: subject.to_string(),
            tags: vec![mail_core::Tag::system("INBOX", "Inbox")],
            sender: mail_core::Participant::new("Alice", "alice@other.example.com"),
            to: vec![mail_core::Participant::from_email("alice@test.emayl")],
            received_on: "2026-12-09T15:24:00Z".to_string(),
            unread,
            body: "hello".to_string(),
            decoded_body: Some("hello".to_string()),
            thread_id: Some(thread_id.to_string()),
            message_id: Some(format!("<{id}@example.com>")),
            ..mail_core::ParsedMessage::default()
        }
    }

    #[test]
    fn smart_mail_projects_only_active_recent_mail() {
        let app = state();
        let account = app.active_account().unwrap();
        let mut msg = sample_message("recent", "thread", "Question", true);
        msg.list_unsubscribe = Some("<https://newsletter.example/remove?token=secret>".into());
        msg.list_unsubscribe_post = Some("List-Unsubscribe=One-Click".into());
        seed_message(&app, &account, "mb", "thread", &msg, 1);
        let data = crate::ai::mail_tools::recent(&app.storage, &account).unwrap();
        assert_eq!(data[0]["body"], "hello");
        assert_eq!(data[0]["host"], "newsletter.example");
        assert!(!data.to_string().contains("secret"));
        assert!(crate::ai::mail_tools::verify(&app, "another").is_err());
        assert_eq!(
            crate::ai::mail_tools::recent(&app.storage, "another").unwrap(),
            serde_json::json!([])
        );
    }

    #[tokio::test]
    async fn connections_setdefault_delete_connection_id_inputs() {
        let s = state();
        // Seed a second account through the same storage the handler reads.
        s.storage
            .upsert_account(&AccountRecord::new("acc2", "bob@test.emayl", "imap"))
            .expect("seed acc2");
        // Frontend sends { connectionId } (nav-user.tsx / settings page).
        let out = dispatch(
            &s,
            "connections.setDefault",
            serde_json::json!({ "connectionId": "acc2" }),
        )
        .await
        .expect("setDefault");
        assert!(out.is_null(), "void route returns null: {out}");
        let default = dispatch(&s, "connections.getDefault", serde_json::Value::Null)
            .await
            .expect("getDefault");
        assert_eq!(default["id"], serde_json::json!("acc2"));

        let out = dispatch(
            &s,
            "connections.delete",
            serde_json::json!({ "connectionId": "acc2" }),
        )
        .await
        .expect("delete");
        assert!(out.is_null(), "void route returns null: {out}");
        let list = dispatch(&s, "connections.list", serde_json::Value::Null)
            .await
            .expect("list");
        assert_eq!(list["connections"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn mail_count_wire_uppercase_labels() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Hi", true),
            1,
        );
        let counts = dispatch(&s, "mail.count", serde_json::Value::Null)
            .await
            .expect("count");
        let arr = counts.as_array().expect("array");
        let labels: Vec<&str> = arr.iter().map(|c| c["label"].as_str().unwrap()).collect();
        assert_eq!(
            labels,
            vec![
                "INBOX",
                "SENT",
                "DRAFT",
                "SPAM",
                "BIN",
                "TRASH",
                "ARCHIVE",
                "SNOOZED",
                "IMPORTANT",
                "STARRED"
            ]
        );
        let inbox = arr.iter().find(|c| c["label"] == "INBOX").expect("inbox");
        assert_eq!(inbox["count"], serde_json::json!(1));
        assert!(arr.iter().all(|c| c["count"].is_number()));
    }

    #[tokio::test]
    async fn mail_actions_ids_and_starred_inputs() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Hi", true),
            1,
        );
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t2",
            &sample_message("m2", "t2", "Yo", true),
            2,
        );

        // markAsRead/markAsUnread take { ids } of thread ids.
        let out = dispatch(&s, "mail.markAsRead", serde_json::json!({ "ids": ["t1"] }))
            .await
            .expect("read");
        assert!(out.is_null(), "void route returns null: {out}");
        let thread = s.storage.get_thread("acc1", "t1").expect("thread");
        assert!(!thread.messages[0].unread);

        // toggleStar takes { ids, starred } (use-optimistic-actions.ts).
        dispatch(
            &s,
            "mail.toggleStar",
            serde_json::json!({ "ids": ["t1"], "starred": true }),
        )
        .await
        .expect("star");
        assert!(
            s.storage
                .get_message("m1")
                .expect("m1")
                .expect("present")
                .flagged
        );
        dispatch(
            &s,
            "mail.toggleStar",
            serde_json::json!({ "ids": ["t1"], "starred": false }),
        )
        .await
        .expect("unstar");
        assert!(
            !s.storage
                .get_message("m1")
                .expect("m1")
                .expect("present")
                .flagged
        );

        // mail.delete takes a single thread { id }; bulkDelete { ids }.
        // Semantics: move to Trash (recoverable), never a hard local delete.
        dispatch(&s, "mail.delete", serde_json::json!({ "id": "t1" }))
            .await
            .expect("delete");
        let trashed = s
            .storage
            .get_message("m1")
            .expect("m1")
            .expect("m1 still present after trash move");
        assert_eq!(trashed.moved_to.as_deref(), Some("TRASH"));
        dispatch(&s, "mail.bulkDelete", serde_json::json!({ "ids": ["t2"] }))
            .await
            .expect("bulkDelete");
        let trashed2 = s
            .storage
            .get_message("m2")
            .expect("m2")
            .expect("m2 still present after trash move");
        assert_eq!(trashed2.moved_to.as_deref(), Some("TRASH"));

        // Delete forever only after the thread is in the bin. The local
        // row goes away and an expunge is queued for the server copy.
        dispatch(
            &s,
            "mail.deletePermanent",
            serde_json::json!({ "ids": ["t1"] }),
        )
        .await
        .expect("delete forever");
        assert!(s.storage.get_message("m1").expect("m1").is_none());
        let queued = s.storage.list_outbox(Some("queued")).expect("outbox");
        assert!(
            queued
                .iter()
                .any(|entry| entry.kind.as_deref() == Some("expunge")),
            "expunge queued: {queued:?}"
        );
        let refused = dispatch(
            &s,
            "mail.deletePermanent",
            serde_json::json!({ "ids": ["not-in-the-bin"] }),
        )
        .await;
        assert!(refused.is_err(), "unknown thread is not deleted forever");
    }

    #[tokio::test]
    async fn mail_list_threads_wire_summary_and_null_token() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Hello wire", true),
            1,
        );
        let listed = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "inbox", "q": "", "cursor": "" }),
        )
        .await
        .expect("listThreads");
        let threads = listed["threads"].as_array().expect("threads");
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0]["id"], serde_json::json!("t1"));
        assert_eq!(threads[0]["historyId"], serde_json::Value::Null);
        let summary = &threads[0]["summary"];
        assert_eq!(
            summary["latest"]["subject"],
            serde_json::json!("Hello wire")
        );
        assert_eq!(summary["latest"]["body"], serde_json::json!(""));
        assert_eq!(summary["hasUnread"], serde_json::json!(true));
        assert_eq!(summary["totalReplies"], serde_json::json!(1));
        assert_eq!(summary["hasDraft"], serde_json::json!(false));
        assert_eq!(summary["labels"][0]["id"], serde_json::json!("INBOX"));
        assert!(listed["nextPageToken"].is_null() || listed["nextPageToken"].is_string());
    }

    #[tokio::test]
    async fn mail_list_unified_inbox_wire() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Unified hi", true),
            1,
        );
        let out = dispatch(
            &s,
            "mail.listUnifiedInbox",
            serde_json::json!({ "maxResults": 50, "cursor": "" }),
        )
        .await
        .expect("unified");
        assert_eq!(out["failedConnectionIds"], serde_json::json!([]));
        assert_eq!(out["nextPageToken"], serde_json::Value::Null);
        let threads = out["threads"].as_array().expect("threads");
        assert_eq!(threads[0]["connectionId"], serde_json::json!("acc1"));
        assert_eq!(threads[0]["id"], serde_json::json!("t1"));
        assert_eq!(
            threads[0]["summary"]["latest"]["subject"],
            serde_json::json!("Unified hi")
        );
        let conns = out["connections"].as_array().expect("connections");
        assert_eq!(conns[0]["id"], serde_json::json!("acc1"));
        assert_eq!(conns[0]["email"], serde_json::json!("alice@test.emayl"));
        assert_eq!(conns[0]["name"], serde_json::Value::Null);
        assert_eq!(conns[0]["picture"], serde_json::Value::Null);
        assert_eq!(conns[0]["providerId"], serde_json::json!("imap"));
        assert!(
            conns[0].get("createdAt").is_none(),
            "unified connections omit createdAt: {conns:?}"
        );
    }

    #[tokio::test]
    async fn sync_status_wire_mock_fields() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Hi", true),
            1,
        );
        let out = dispatch(&s, "mail.syncStatus", serde_json::Value::Null)
            .await
            .expect("syncStatus");
        // Every field mailbox-sync-view.ts reads, with mock-program types.
        assert_eq!(out["importedThreads"], serde_json::json!(1));
        assert_eq!(out["remainingThreads"], serde_json::json!(0));
        assert_eq!(out["pendingImports"], serde_json::json!(0));
        assert_eq!(out["blockedImports"], serde_json::json!(0));
        assert_eq!(out["queuedChanges"], serde_json::json!(0));
        assert_eq!(out["confirmingChanges"], serde_json::json!(0));
        assert_eq!(out["blockedChanges"], serde_json::json!(0));
        assert_eq!(out["paused"], serde_json::json!(false));
        assert_eq!(out["reason"], serde_json::Value::Null);
        assert_eq!(out["retryAt"], serde_json::json!(0));
        assert_eq!(out["reconciling"], serde_json::json!(false));
        assert_eq!(out["quota"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn drafts_wire_flat_parsed_draft() {
        let s = state();
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl, Carol <carol@test.emayl>",
                "cc": "dan@test.emayl",
                "subject": "Wire draft",
                "message": "<p>hi</p>",
                "attachments": [{ "name": "a.txt", "type": "text/plain", "size": 3, "lastModified": 42, "base64": "aGk=" }],
                "id": null,
                "threadId": "t9",
                "fromEmail": null
            }),
        ).await.expect("create");
        // Mock create returns exactly { id }.
        assert_eq!(created.as_object().unwrap().len(), 1, "{created}");
        let id = created["id"].as_str().expect("id").to_string();

        let got = dispatch(&s, "drafts.get", serde_json::json!({ "id": id }))
            .await
            .expect("get");
        assert_eq!(got["id"], id.as_str());
        assert_eq!(got["threadId"], serde_json::json!("t9"));
        assert_eq!(
            got["to"],
            serde_json::json!(["bob@test.emayl", "Carol <carol@test.emayl>"])
        );
        assert_eq!(got["cc"], serde_json::json!(["dan@test.emayl"]));
        assert_eq!(got["bcc"], serde_json::json!([]));
        assert_eq!(got["subject"], serde_json::json!("Wire draft"));
        assert_eq!(got["content"], serde_json::json!("<p>hi</p>"));
        assert_eq!(
            got["attachments"][0]["filename"],
            serde_json::json!("a.txt")
        );
        assert_eq!(
            got["attachments"][0]["mimeType"],
            serde_json::json!("text/plain")
        );
        assert_eq!(got["attachments"][0]["size"], serde_json::json!(3));
        assert_eq!(got["attachments"][0]["body"], serde_json::json!("aGk="));
        assert!(got.get("payload").is_none(), "no storage nesting: {got}");
        assert!(got.get("accountId").is_none(), "no accountId leak: {got}");

        // drafts.forThread projects {draftId, messageId} pairs.
        let for_thread = dispatch(
            &s,
            "drafts.forThread",
            serde_json::json!({ "threadId": "t9" }),
        )
        .await
        .expect("forThread");
        assert_eq!(for_thread[0]["draftId"], id.as_str());
        assert!(for_thread[0]["messageId"].is_string());

        // Update reuses the same draft id instead of forking a new row.
        let updated = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Wire draft v2", "message": "<p>hi2</p>",
                "id": id, "threadId": "t9", "fromEmail": null
            }),
        )
        .await
        .expect("update");
        assert_eq!(updated["id"], id.as_str());
        let listed = dispatch(&s, "drafts.list", serde_json::json!({}))
            .await
            .expect("list");
        assert_eq!(listed["threads"].as_array().unwrap().len(), 1);
        assert_eq!(listed["threads"][0]["historyId"], serde_json::Value::Null);
        assert_eq!(listed["nextPageToken"], serde_json::Value::Null);

        // Missing draft errors (mock throws; the UI branches on isError).
        let err = dispatch(
            &s,
            "drafts.get",
            serde_json::json!({ "id": "draft-missing" }),
        )
        .await
        .expect_err("missing draft");
        let wire = serde_json::to_value(&err).unwrap();
        assert!(
            wire["message"]
                .as_str()
                .unwrap()
                .contains("draft not found"),
            "{wire}"
        );
    }

    #[tokio::test]
    async fn labels_wire_type_and_color() {
        let s = state();
        let mut mb = mail_core::Mailbox::new("mb-proj", "acc1", "Projects", 1);
        mb.special_use = None;
        s.storage.upsert_mailbox(&mb).expect("mailbox");
        let out = dispatch(&s, "labels.list", serde_json::Value::Null)
            .await
            .expect("labels");
        let arr = out.as_array().expect("array");
        assert!(
            arr.iter()
                .all(|l| l["id"].is_string() && l["name"].is_string() && l["type"].is_string()),
            "{out}"
        );
        let system_ids: Vec<&str> = arr
            .iter()
            .filter(|l| l["type"] == "system")
            .map(|l| l["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            system_ids,
            vec![
                "INBOX",
                "SENT",
                "DRAFT",
                "SPAM",
                "TRASH",
                "IMPORTANT",
                "STARRED",
                "UNREAD"
            ]
        );
        let user = arr
            .iter()
            .find(|l| l["name"] == "Projects")
            .expect("user label");
        assert_eq!(user["type"], serde_json::json!("user"));
        assert_eq!(user["color"]["backgroundColor"], serde_json::json!(""));
        assert_eq!(user["color"]["textColor"], serde_json::json!(""));
    }

    #[tokio::test]
    async fn bimi_wire_empty_record() {
        let s = state();
        let by_email = dispatch(
            &s,
            "bimi.getByEmail",
            serde_json::json!({ "email": "a@shop.example.com" }),
        )
        .await
        .expect("bimi email");
        assert_eq!(
            by_email,
            serde_json::json!({ "domain": "shop.example.com", "bimiRecord": null, "logo": null })
        );
        let by_domain = dispatch(
            &s,
            "bimi.getByDomain",
            serde_json::json!({ "domain": "x.example.com" }),
        )
        .await
        .expect("bimi domain");
        assert_eq!(
            by_domain,
            serde_json::json!({ "domain": "x.example.com", "bimiRecord": null, "logo": null })
        );
    }

    #[tokio::test]
    async fn imap_discover_single_object_wire() {
        let s = state();
        let out = dispatch(
            &s,
            "connections.imap.discover",
            serde_json::json!({ "email": "user@gmail.com" }),
        )
        .await
        .expect("discover");
        assert!(
            out.is_object(),
            "discover must be a single object, got: {out}"
        );
        assert_eq!(out["imap"]["host"], serde_json::json!("imap.gmail.com"));
        assert_eq!(out["imap"]["port"], serde_json::json!(993));
        assert_eq!(out["imap"]["security"], serde_json::json!("tls"));
        assert!(out["imap"]["username"].is_string());
        assert_eq!(out["smtp"]["host"], serde_json::json!("smtp.gmail.com"));
        assert_eq!(out["source"], serde_json::json!("preset"));
        assert!(matches!(
            out["username"].as_str(),
            Some("email") | Some("localpart")
        ));
        // Gmail preset: the server files Sent itself (discovery computes it).
        assert_eq!(out["serverSavesSent"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn imap_test_wire_omits_nulls() {
        let s = state();
        let out = dispatch(
            &s,
            "connections.imap.test",
            serde_json::json!({
                "email": "u@example.com", "password": "pw",
                "imap": { "host": "127.0.0.1", "port": 1, "security": "tls", "username": "u" },
                "smtp": { "host": "127.0.0.1", "port": 1, "security": "tls", "username": "u" }
            }),
        )
        .await
        .expect("test unreachable");
        assert_eq!(out["imap"]["ok"], serde_json::json!(false));
        assert!(out["imap"]["error"].is_string(), "{out}");
        assert!(
            out["imap"].get("kind").is_none(),
            "non-auth errors omit kind: {out}"
        );
        assert_eq!(out["smtp"]["ok"], serde_json::json!(false));
        assert!(out["smtp"]["error"].is_string(), "{out}");
        assert!(out["smtp"].get("kind").is_none(), "{out}");
    }

    #[tokio::test]
    async fn imap_settings_wire() {
        let s = state();
        s.storage
            .upsert_imap_settings(&mail_storage::ImapSettings {
                account_id: "acc1".to_string(),
                imap_host: "imap.example.com".to_string(),
                imap_port: 993,
                imap_security: "tls".to_string(),
                imap_username: "alice@test.emayl".to_string(),
                smtp_host: "smtp.example.com".to_string(),
                smtp_port: 465,
                smtp_security: "tls".to_string(),
                smtp_username: "alice@test.emayl".to_string(),
                auth_method: "password".to_string(),
                server_saves_sent: true,
            })
            .expect("settings");
        let out = dispatch(
            &s,
            "connections.imap.settings",
            serde_json::json!({ "connectionId": "acc1" }),
        )
        .await
        .expect("settings");
        assert_eq!(out["email"], serde_json::json!("alice@test.emayl"));
        assert_eq!(out["name"], serde_json::Value::Null);
        assert_eq!(out["authMethod"], serde_json::json!("password"));
        assert_eq!(out["oauthProvider"], serde_json::Value::Null);
        assert_eq!(out["status"], serde_json::json!("connected"));
        assert_eq!(out["serverSavesSent"], serde_json::json!(true));
        assert_eq!(out["imap"]["host"], serde_json::json!("imap.example.com"));
        assert_eq!(out["imap"]["port"], serde_json::json!(993));
        assert_eq!(out["imap"]["security"], serde_json::json!("tls"));
        assert_eq!(
            out["imap"]["username"],
            serde_json::json!("alice@test.emayl")
        );
        assert_eq!(out["smtp"]["host"], serde_json::json!("smtp.example.com"));
        assert_eq!(out["smtp"]["port"], serde_json::json!(465));
    }

    #[tokio::test]
    async fn aliases_and_attachments_wire() {
        let s = state();
        let mut msg = sample_message("m1", "t1", "With attachment", false);
        msg.attachments = Some(vec![mail_core::Attachment {
            attachment_id: "a1".to_string(),
            filename: "orig.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size: 4,
            body: "b3JpZw==".to_string(),
            headers: vec![],
        }]);
        seed_message(&s, "acc1", "mb-inbox", "t1", &msg, 1);

        let aliases = dispatch(&s, "mail.getEmailAliases", serde_json::Value::Null)
            .await
            .expect("aliases");
        assert_eq!(aliases[0]["email"], serde_json::json!("alice@test.emayl"));
        assert_eq!(aliases[0]["primary"], serde_json::json!(true));

        let atts = dispatch(
            &s,
            "mail.getMessageAttachments",
            serde_json::json!({ "messageId": "m1" }),
        )
        .await
        .expect("attachments");
        assert_eq!(atts[0]["filename"], serde_json::json!("orig.pdf"));
        assert_eq!(atts[0]["mimeType"], serde_json::json!("application/pdf"));
        assert_eq!(atts[0]["size"], serde_json::json!(4));
        assert_eq!(atts[0]["attachmentId"], serde_json::json!("a1"));
        assert_eq!(atts[0]["body"], serde_json::json!("b3JpZw=="));
        assert_eq!(atts[0]["headers"], serde_json::json!([]));
    }

    #[test]
    fn immediate_sends_are_dated_now_and_scheduled_sends_are_not() {
        assert!(enqueue_date(false).is_some_and(|d| !d.is_empty()));
        assert_eq!(enqueue_date(true), None);
    }

    #[tokio::test]
    async fn cancelling_a_scheduled_forward_keeps_the_forwarded_attachments() {
        let s = state();
        let mut msg = sample_message("m1", "t1", "Original subject", false);
        msg.attachments = Some(vec![mail_core::Attachment {
            attachment_id: "a1".to_string(),
            filename: "orig.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size: 4,
            body: "b3JpZw==".to_string(),
            headers: vec![],
        }]);
        seed_message(&s, "acc1", "mb-inbox", "t1", &msg, 1);
        let draft = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Fwd: Original subject", "message": "<p>fyi</p>",
                "id": null, "threadId": "t1", "fromEmail": null
            }),
        )
        .await
        .expect("draft");
        let draft_id = draft["id"].as_str().expect("draft id").to_string();
        let when = mail_storage::format_iso8601_utc(
            mail_storage::parse_iso8601_seconds(&mail_storage::now_iso8601()).unwrap() + 3600,
        );
        let sent = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }], "subject": "Fwd: Original subject",
                "message": "<p>fyi</p>", "threadId": "t1", "isForward": true,
                "replyToMessageId": "m1",
                "forwardAttachments": [{ "filename": "orig.pdf", "size": 4 }],
                "draftId": draft_id, "sendAt": when, "fromEmail": "alice@test.emayl"
            }),
        )
        .await
        .expect("schedule forward");
        let id = sent["outboxId"].as_i64().unwrap();
        let undone = dispatch(
            &s,
            "outbox.undoSend",
            serde_json::json!({ "accountId": "acc1", "id": id }),
        )
        .await
        .expect("cancel");
        let restored = s
            .storage
            .get_draft("acc1", undone["draftId"].as_str().unwrap())
            .unwrap()
            .expect("restored draft");
        let attachments = restored.payload.attachments.expect("attachments kept");
        assert!(
            attachments.iter().any(|a| a.name == "orig.pdf" && a.base64 == "b3JpZw=="),
            "{attachments:?}"
        );
    }

    #[tokio::test]
    async fn mail_send_full_reply_payload_honored() {
        let s = state();
        let mut msg = sample_message("m1", "t1", "Original subject", false);
        msg.attachments = Some(vec![mail_core::Attachment {
            attachment_id: "a1".to_string(),
            filename: "orig.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size: 4,
            body: "b3JpZw==".to_string(),
            headers: vec![],
        }]);
        seed_message(&s, "acc1", "mb-inbox", "t1", &msg, 1);

        // The composer autosaves a draft before sending; mail.send must
        // consume it via draftId.
        let draft = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Re: Original subject", "message": "<p>reply</p>",
                "id": null, "threadId": "t1", "fromEmail": null
            }),
        ).await.expect("draft");
        let draft_id = draft["id"].as_str().expect("draft id").to_string();

        // Exact reply-composer payload shape incl. headers/originalMessage/
        // forwardAttachments and serializedFile attachments.
        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl", "name": "Bob" }],
                "subject": "Re: Original subject",
                "message": "<p>reply</p>",
                "attachments": [{ "name": "n.txt", "type": "text/plain", "size": 2, "lastModified": 5, "base64": "aGk=" }],
                "headers": { "In-Reply-To": "<hdr@example.com>", "References": "<r0@example.com> <hdr@example.com>" },
                "threadId": "t1",
                "isForward": true,
                "originalMessage": "<p>--- forwarded original ---</p>",
                "replyToMessageId": "m1",
                "forwardAttachments": [{ "filename": "orig.pdf", "size": 4 }],
                "draftId": draft_id,
                "fromEmail": "alice@test.emayl"
            }),
        ).await.expect("send");
        assert_eq!(out["success"], serde_json::json!(true));

        let queued: Vec<_> = s
            .storage
            .list_outbox(Some("queued"))
            .expect("outbox")
            .into_iter()
            .filter(|e| e.kind.as_deref() == Some("send"))
            .collect();
        assert_eq!(queued.len(), 1, "exactly one queued send");
        let payload: serde_json::Value =
            serde_json::from_str(&queued[0].payload_json).expect("payload");
        let message = &payload["message"];
        assert_eq!(message["inReplyTo"], serde_json::json!("<hdr@example.com>"));
        assert_eq!(
            message["references"],
            serde_json::json!("<r0@example.com> <hdr@example.com>")
        );
        let body_html = message["bodyHtml"].as_str().expect("bodyHtml");
        assert!(body_html.contains("<p>reply</p>"), "{body_html}");
        assert!(
            body_html.contains("forwarded original"),
            "originalMessage appended: {body_html}"
        );
        let atts = message["attachments"].as_array().expect("attachments");
        assert_eq!(atts.len(), 2, "user + forwarded attachments: {atts:?}");
        assert!(
            atts.iter().any(|a| a["name"] == "n.txt"
                && a["type"] == "text/plain"
                && a["base64"] == "aGk="
                && a["lastModified"] == 5),
            "{atts:?}"
        );
        assert!(
            atts.iter().any(|a| a["name"] == "orig.pdf"
                && a["type"] == "application/pdf"
                && a["base64"] == "b3JpZw=="
                && a["size"] == 4),
            "{atts:?}"
        );

        // Source draft consumed at queue time (native3 ghost fix):
        // the local row is gone and a deleteDraft op for its server
        // copy is queued. A failed send stays recoverable via the
        // enqueue snapshot (outbox.restoreDraft), not via retention.
        assert!(s
            .storage
            .get_draft("acc1", &draft_id)
            .expect("get draft")
            .is_none());
        let delete_ops: Vec<_> = s
            .storage
            .list_outbox_for_account("acc1")
            .expect("outbox")
            .into_iter()
            .filter(|e| e.kind.as_deref() == Some("deleteDraft"))
            .collect();
        assert_eq!(delete_ops.len(), 1, "server copy removal queued");
        let queued_entry = &queued[0];
        assert_eq!(
            queued_entry.source_draft_id.as_deref(),
            Some(draft_id.as_str())
        );
        assert_eq!(queued_entry.account_id.as_deref(), Some("acc1"));
        assert!(
            queued_entry
                .message_id
                .as_deref()
                .is_some_and(|m| m.starts_with('<')),
            "stable Message-ID persisted at enqueue: {queued_entry:?}"
        );
    }

    #[tokio::test]
    async fn mail_send_reply_quotes_plain_text_and_strips_nested_document() {
        let s = state();
        // Older-client shape: the quoted original embeds a full HTML
        // document inside the gmail_quote blockquote.
        let original = concat!(
            "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">",
            "On Tue, Grace &lt;grace@x&gt; wrote:<br></div>",
            "<blockquote class=\"gmail_quote\"><!DOCTYPE html><html><head>",
            "<meta charset=\"utf-8\"><style>p{color:red}</style></head>",
            "<body><p>Hello Ali,</p><p></p><p>Second line</p></body></html>",
            "</blockquote></div>"
        );
        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "grace@x" }],
                "subject": "Re: Hi",
                "message": "<p>Thanks!</p>",
                "isForward": false,
                "originalMessage": original,
                "fromEmail": "alice@test.emayl"
            }),
        )
        .await
        .expect("send");
        assert_eq!(out["success"], serde_json::json!(true));

        let queued = s.storage.list_outbox(Some("queued")).expect("outbox");
        assert_eq!(queued.len(), 1);
        let payload: serde_json::Value =
            serde_json::from_str(&queued[0].payload_json).expect("payload");
        let message = &payload["message"];
        let body_text = message["bodyText"].as_str().expect("bodyText");
        assert_eq!(
            body_text, "Thanks!\n\nOn Tue, Grace <grace@x> wrote:\n> Hello Ali,\n>\n> Second line",
            "plain-text reply quoting: {body_text}"
        );
        let body_html = message["bodyHtml"].as_str().expect("bodyHtml");
        assert!(
            body_html.contains("<blockquote class=\"gmail_quote\""),
            "{body_html}"
        );
        assert!(body_html.contains("<p>Hello Ali,</p>"), "{body_html}");
        let lower_html = body_html.to_lowercase();
        for banned in ["<!doctype", "<html", "<head", "<style", "<meta"] {
            assert!(!lower_html.contains(banned), "{banned} leaked: {body_html}");
        }

        // The generated MIME carries the same split.
        let outgoing: mail_core::OutgoingMessage =
            serde_json::from_value(message.clone()).expect("outgoing");
        let raw = mail_protocol::mime::build_outgoing(
            &outgoing,
            &mail_core::Participant::new("Alice", "alice@test.emayl"),
        );
        let raw_text = String::from_utf8_lossy(&raw).into_owned();
        assert!(raw_text.contains("\r\n> Hello Ali,\r\n"), "{raw_text}");
        assert!(raw_text.contains("\r\n>\r\n> Second line"), "{raw_text}");
        let lower_raw = raw_text.to_lowercase();
        assert!(!lower_raw.contains("<html"), "{raw_text}");
        assert!(!lower_raw.contains("<head"), "{raw_text}");
        assert!(!lower_raw.contains("<style"), "{raw_text}");
    }

    #[tokio::test]
    async fn mail_send_forward_plain_text_keeps_header_unquoted() {
        let s = state();
        let original = concat!(
            "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">",
            "---------- Forwarded message ---------<br>From: Ann &lt;ann@x&gt;<br>",
            "Date: Mon 1<br>Subject: Hi<br>To: Bob &lt;bob@x&gt;<br></div><br>",
            "<p>forwarded body</p></div>"
        );
        dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }],
                "subject": "Fwd: Hi",
                "message": "<p>FYI</p>",
                "isForward": true,
                "originalMessage": original,
                "fromEmail": "alice@test.emayl"
            }),
        )
        .await
        .expect("send");
        let queued = s.storage.list_outbox(Some("queued")).expect("outbox");
        let payload: serde_json::Value =
            serde_json::from_str(&queued[0].payload_json).expect("payload");
        let body_text = payload["message"]["bodyText"].as_str().expect("bodyText");
        assert!(
            body_text.starts_with("FYI\n\n---------- Forwarded message ---------\n"),
            "{body_text}"
        );
        assert!(body_text.contains("\nFrom: Ann <ann@x>\n"), "{body_text}");
        assert!(body_text.ends_with("\nforwarded body"), "{body_text}");
        assert!(!body_text.contains("> From:"), "{body_text}");
    }

    #[tokio::test]
    async fn outbox_recovery_flow_account_scoped() {
        let s = state();
        // Seed a second account so cross-account scoping is observable.
        s.storage
            .upsert_account(&mail_storage::AccountRecord::new(
                "acc2",
                "carol@test.emayl",
                "imap",
            ))
            .expect("acc2");

        // Send queues an account-scoped, retryable-after-failure entry.
        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }],
                "subject": "Recover me",
                "message": "<p>body</p>",
                "attachments": [{ "name": "a.txt", "type": "text/plain", "size": 2, "lastModified": 1, "base64": "aGk=" }]
            }),
        )
        .await
        .expect("send");
        assert_eq!(out["success"], serde_json::json!(true));
        assert!(
            out["outboxId"].is_i64(),
            "send returns its outbox id: {out}"
        );

        let list = dispatch(
            &s,
            "outbox.list",
            serde_json::json!({ "accountId": "acc1" }),
        )
        .await
        .expect("list");
        let arr = list.as_array().expect("array");
        assert_eq!(arr.len(), 1);
        let id = arr[0]["id"].as_i64().expect("outbox id");
        assert_eq!(arr[0]["id"], serde_json::json!(id));
        assert_eq!(arr[0]["kind"], serde_json::json!("send"));
        assert_eq!(arr[0]["status"], serde_json::json!("queued"));
        assert_eq!(arr[0]["subject"], serde_json::json!("Recover me"));
        assert_eq!(arr[0]["canRetry"], serde_json::json!(false));
        assert_eq!(arr[0]["canRestoreDraft"], serde_json::json!(false));

        // Other account sees nothing and cannot mutate acc1's entry.
        let other = dispatch(
            &s,
            "outbox.list",
            serde_json::json!({ "accountId": "acc2" }),
        )
        .await
        .expect("other list");
        assert_eq!(other.as_array().expect("array").len(), 0);
        assert!(dispatch(
            &s,
            "outbox.retry",
            serde_json::json!({ "accountId": "acc2", "id": id }),
        )
        .await
        .is_err());
        assert!(dispatch(
            &s,
            "outbox.restoreDraft",
            serde_json::json!({ "accountId": "acc2", "id": id }),
        )
        .await
        .is_err());

        // Definite failure -> listed failed, retryable + restorable.
        s.storage
            .mark_failed_with_error(id, "2026-12-10T12:01:00Z", Some("connect failed"))
            .expect("fail");
        let list = dispatch(
            &s,
            "outbox.list",
            serde_json::json!({ "accountId": "acc1" }),
        )
        .await
        .expect("list2");
        let arr = list.as_array().expect("array");
        assert_eq!(arr[0]["status"], serde_json::json!("failed"));
        assert_eq!(arr[0]["error"], serde_json::json!("connect failed"));
        assert_eq!(arr[0]["canRetry"], serde_json::json!(true));
        assert_eq!(arr[0]["canRestoreDraft"], serde_json::json!(true));

        // Restore rebuilds an editable draft incl. attachments.
        let restored = dispatch(
            &s,
            "outbox.restoreDraft",
            serde_json::json!({ "accountId": "acc1", "id": id }),
        )
        .await
        .expect("restore");
        let draft_id = restored["draftId"].as_str().expect("draft id").to_string();
        let draft_wire = dispatch(&s, "drafts.get", serde_json::json!({ "id": draft_id }))
            .await
            .expect("draft get");
        assert_eq!(draft_wire["subject"], serde_json::json!("Recover me"));
        assert_eq!(draft_wire["attachments"].as_array().expect("atts").len(), 1);
        // Entry consumed: no longer listed, second restore refused.
        let list = dispatch(
            &s,
            "outbox.list",
            serde_json::json!({ "accountId": "acc1" }),
        )
        .await
        .expect("list3");
        assert_eq!(list.as_array().expect("array").len(), 0);
        assert!(dispatch(
            &s,
            "outbox.restoreDraft",
            serde_json::json!({ "accountId": "acc1", "id": id }),
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn outbox_uncertain_refuses_restore_but_allows_explicit_retry() {
        let s = state();
        let out = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }],
                "subject": "Maybe sent",
                "message": "<p>body</p>"
            }),
        )
        .await
        .expect("send");
        assert_eq!(out["success"], serde_json::json!(true));
        assert!(
            out["outboxId"].is_i64(),
            "send returns its outbox id: {out}"
        );
        let queued = dispatch(
            &s,
            "outbox.list",
            serde_json::json!({ "accountId": "acc1" }),
        )
        .await
        .expect("list before uncertainty");
        let id = queued.as_array().expect("array")[0]["id"]
            .as_i64()
            .expect("outbox id");
        s.storage
            .mark_uncertain(id, Some("connection reset during DATA"))
            .expect("uncertain");
        let list = dispatch(
            &s,
            "outbox.list",
            serde_json::json!({ "accountId": "acc1" }),
        )
        .await
        .expect("list");
        let arr = list.as_array().expect("array");
        assert_eq!(arr[0]["status"], serde_json::json!("uncertain"));
        assert_eq!(arr[0]["canRetry"], serde_json::json!(true));
        assert_eq!(arr[0]["canRestoreDraft"], serde_json::json!(false));
        // Restore is unsafe for uncertain entries.
        assert!(dispatch(
            &s,
            "outbox.restoreDraft",
            serde_json::json!({ "accountId": "acc1", "id": id }),
        )
        .await
        .is_err());
        // Retry without the uncertain acknowledgement is refused and
        // writes nothing (a stale failed UI must not requeue it).
        assert!(dispatch(
            &s,
            "outbox.retry",
            serde_json::json!({ "accountId": "acc1", "id": id }),
        )
        .await
        .is_err());
        assert_eq!(
            s.storage
                .get_outbox_entry(id)
                .expect("get")
                .expect("row")
                .state,
            "uncertain"
        );
        // Explicit retry requeues with the same identity.
        let before = s.storage.get_outbox_entry(id).expect("get").expect("row");
        dispatch(
            &s,
            "outbox.retry",
            serde_json::json!({ "accountId": "acc1", "id": id, "acknowledgeUncertain": true }),
        )
        .await
        .expect("retry");
        let after = s.storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(after.state, "queued");
        assert_eq!(after.message_id, before.message_id);
    }

    #[tokio::test]
    async fn mail_send_same_draft_twice_is_refused_while_live() {
        let s = state();
        let draft = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "Once", "message": "<p>x</p>",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("draft");
        let draft_id = draft["id"].as_str().expect("draft id").to_string();
        let send = |draft_id: String| {
            dispatch(
                &s,
                "mail.send",
                serde_json::json!({
                    "to": [{ "email": "bob@test.emayl" }],
                    "subject": "Once", "message": "<p>x</p>", "draftId": draft_id
                }),
            )
        };
        send(draft_id.clone()).await.expect("first send");
        let err = send(draft_id).await.expect_err("second send refused");
        let wire = serde_json::to_value(&err).expect("wire");
        assert_eq!(wire["code"], "BAD_REQUEST");
        assert!(
            wire["message"].as_str().unwrap().contains("Outbox"),
            "{wire}"
        );
        assert_eq!(
            s.storage
                .list_outbox(Some("queued"))
                .expect("q")
                .iter()
                .filter(|e| e.kind.as_deref() == Some("send"))
                .count(),
            1,
            "exactly one queued send (the draft upload op is separate)"
        );
    }

    fn listed_ids(listed: &serde_json::Value) -> Vec<String> {
        listed["threads"]
            .as_array()
            .expect("threads array")
            .iter()
            .map(|thread| thread["id"].as_str().expect("thread id").to_string())
            .collect()
    }

    #[tokio::test]
    async fn labels_crud_dispatch_persists() {
        let s = state();
        // labels.create {name, color} (label-dialog / settings page).
        let created = dispatch(
            &s,
            "labels.create",
            serde_json::json!({
                "name": "Design",
                "color": { "backgroundColor": "#123456", "textColor": "#ffffff" }
            }),
        )
        .await
        .expect("create label");
        assert!(created.is_null(), "void route returns null: {created}");

        let listed = dispatch(&s, "labels.list", serde_json::Value::Null)
            .await
            .expect("list labels");
        let design = listed
            .as_array()
            .expect("array")
            .iter()
            .find(|label| label["name"] == "Design")
            .expect("created label listed");
        let id = design["id"].as_str().expect("label id").to_string();
        assert_eq!(design["type"], serde_json::json!("user"));
        assert_eq!(
            design["color"]["backgroundColor"],
            serde_json::json!("#123456")
        );

        // Re-creating the same name is idempotent by (account, name).
        let again = dispatch(&s, "labels.create", serde_json::json!({ "name": "Design" }))
            .await
            .expect("create again");
        assert!(again.is_null(), "void route returns null: {again}");
        let listed = dispatch(&s, "labels.list", serde_json::Value::Null)
            .await
            .expect("list labels");
        assert_eq!(
            listed
                .as_array()
                .expect("array")
                .iter()
                .filter(|label| label["name"] == "Design")
                .count(),
            1,
            "idempotent create kept one label: {listed}"
        );

        // labels.update {id, name, color} renames and recolors.
        let updated = dispatch(
            &s,
            "labels.update",
            serde_json::json!({
                "id": id,
                "name": "Design 2",
                "color": { "backgroundColor": "#222222", "textColor": "#dddddd" }
            }),
        )
        .await
        .expect("update label");
        assert!(updated.is_null(), "void route returns null: {updated}");
        let stored = s
            .storage
            .get_label(&id)
            .expect("get label")
            .expect("present");
        assert_eq!(stored.name, "Design 2");
        assert_eq!(
            stored.color.expect("color").text_color,
            "#dddddd".to_string()
        );

        // Empty names are rejected, not stored.
        let err = dispatch(&s, "labels.create", serde_json::json!({ "name": "  " }))
            .await
            .expect_err("empty label name");
        let wire = serde_json::to_value(&err).unwrap();
        assert_eq!(wire["code"], "BAD_REQUEST", "{wire}");

        // labels.delete {id} removes it from storage and the listing.
        let deleted = dispatch(&s, "labels.delete", serde_json::json!({ "id": id }))
            .await
            .expect("delete label");
        assert!(deleted.is_null(), "void route returns null: {deleted}");
        assert!(s.storage.get_label(&id).expect("get label").is_none());
        let listed = dispatch(&s, "labels.list", serde_json::Value::Null)
            .await
            .expect("list labels");
        assert!(
            !listed
                .as_array()
                .expect("array")
                .iter()
                .any(|label| label["id"] == id.as_str()),
            "deleted label unlisted: {listed}"
        );
    }

    #[tokio::test]
    async fn notes_crud_reorder_dispatch_persists() {
        let s = state();
        // notes.create {threadId, content, color?} (note-panel.tsx).
        let first = dispatch(
            &s,
            "notes.create",
            serde_json::json!({
                "threadId": "t-1",
                "content": "first note",
                "color": "amber"
            }),
        )
        .await
        .expect("create first note");
        let first_note = &first["note"];
        let first_id = first_note["id"].as_str().expect("note id").to_string();
        assert_eq!(first_note["userId"], serde_json::json!("acc1"));
        assert_eq!(first_note["threadId"], serde_json::json!("t-1"));
        assert_eq!(first_note["content"], serde_json::json!("first note"));
        assert_eq!(first_note["color"], serde_json::json!("amber"));
        assert_eq!(first_note["isPinned"], serde_json::json!(false));
        let first_order = first_note["order"].as_i64().expect("order");
        let first_created = first_note["createdAt"].clone();

        let second = dispatch(
            &s,
            "notes.create",
            serde_json::json!({ "threadId": "t-1", "content": "second note" }),
        )
        .await
        .expect("create second note");
        let second_id = second["note"]["id"].as_str().expect("note id").to_string();
        assert_eq!(second["note"]["color"], serde_json::json!("default"));
        assert!(
            second["note"]["order"].as_i64().expect("order") > first_order,
            "new note sorts after existing ones: {}",
            second["note"]
        );

        // notes.list {threadId} returns { notes } in creation order.
        let listed = dispatch(&s, "notes.list", serde_json::json!({ "threadId": "t-1" }))
            .await
            .expect("list notes");
        let notes = listed["notes"].as_array().expect("notes array");
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0]["id"], first_id.as_str());
        assert_eq!(notes[1]["id"], second_id.as_str());
        // A thread with no notes lists empty, not an error.
        let empty = dispatch(
            &s,
            "notes.list",
            serde_json::json!({ "threadId": "t-other" }),
        )
        .await
        .expect("list other thread");
        assert_eq!(empty["notes"], serde_json::json!([]));

        // Empty thread ids are rejected, not stored.
        let err = dispatch(
            &s,
            "notes.create",
            serde_json::json!({ "threadId": "  ", "content": "x" }),
        )
        .await
        .expect_err("blank thread");
        assert_eq!(
            serde_json::to_value(&err).expect("wire")["code"],
            serde_json::json!("BAD_REQUEST")
        );

        // notes.update {noteId, data} edits content and pins in place.
        let updated = dispatch(
            &s,
            "notes.update",
            serde_json::json!({
                "noteId": first_id,
                "data": { "content": "edited", "isPinned": true }
            }),
        )
        .await
        .expect("update note");
        assert_eq!(updated["note"]["content"], serde_json::json!("edited"));
        assert_eq!(updated["note"]["isPinned"], serde_json::json!(true));
        assert_eq!(updated["note"]["createdAt"], first_created);
        // Unknown notes update to the mock's { note: null } shape.
        let missing = dispatch(
            &s,
            "notes.update",
            serde_json::json!({ "noteId": "note-ghost", "data": { "content": "x" } }),
        )
        .await
        .expect("update missing");
        assert_eq!(missing["note"], serde_json::Value::Null);

        // notes.reorder {notes: [{id, order, isPinned?}]} stores the
        // given positions verbatim; a missing isPinned keeps the flag.
        let reordered = dispatch(
            &s,
            "notes.reorder",
            serde_json::json!({
                "notes": [
                    { "id": second_id, "order": 0, "isPinned": true },
                    { "id": first_id, "order": 1 }
                ]
            }),
        )
        .await
        .expect("reorder notes");
        assert_eq!(reordered["success"], serde_json::json!(true));
        let listed = dispatch(&s, "notes.list", serde_json::json!({ "threadId": "t-1" }))
            .await
            .expect("list after reorder");
        let notes = listed["notes"].as_array().expect("notes array");
        assert_eq!(notes[0]["id"], second_id.as_str());
        assert_eq!(notes[0]["order"], serde_json::json!(0));
        assert_eq!(notes[1]["id"], first_id.as_str());
        assert_eq!(notes[1]["isPinned"], serde_json::json!(true));

        // Reordering unknown ids fails like the upstream manager.
        let err = dispatch(
            &s,
            "notes.reorder",
            serde_json::json!({ "notes": [{ "id": "note-ghost", "order": 0 }] }),
        )
        .await
        .expect_err("reorder unknown");
        assert_eq!(
            serde_json::to_value(&err).expect("wire")["code"],
            serde_json::json!("INTERNAL_SERVER_ERROR")
        );

        // notes.delete {noteId} removes the note; repeats stay success.
        let deleted = dispatch(
            &s,
            "notes.delete",
            serde_json::json!({ "noteId": first_id }),
        )
        .await
        .expect("delete note");
        assert_eq!(deleted["success"], serde_json::json!(true));
        let listed = dispatch(&s, "notes.list", serde_json::json!({ "threadId": "t-1" }))
            .await
            .expect("list after delete");
        assert_eq!(listed["notes"].as_array().expect("notes").len(), 1);
    }

    #[tokio::test]
    async fn templates_crud_dispatch_upserts_by_name() {
        let s = state();
        // templates.create {name, subject, body, to?} (template-button).
        let created = dispatch(
            &s,
            "templates.create",
            serde_json::json!({
                "name": "Follow-up",
                "subject": "Following up",
                "body": "<p>Hi</p>",
                "to": ["a@example.com"]
            }),
        )
        .await
        .expect("create template");
        let template = &created["template"];
        let template_id = template["id"].as_str().expect("template id").to_string();
        assert_eq!(template["userId"], serde_json::json!("acc1"));
        assert_eq!(template["name"], serde_json::json!("Follow-up"));
        assert_eq!(template["subject"], serde_json::json!("Following up"));
        assert_eq!(template["to"], serde_json::json!(["a@example.com"]));
        assert_eq!(template["cc"], serde_json::Value::Null);
        assert_eq!(template["bcc"], serde_json::Value::Null);
        let created_at = template["createdAt"].clone();

        // Re-saving under the same (account, name) updates that
        // template in place: same id, same createdAt, new fields, and
        // recipients the payload omits are replaced with null.
        let again = dispatch(
            &s,
            "templates.create",
            serde_json::json!({
                "name": "Follow-up",
                "subject": "Ping",
                "body": "<p>Hello again</p>"
            }),
        )
        .await
        .expect("create same-name template");
        assert_eq!(again["template"]["id"], template_id.as_str());
        assert_eq!(again["template"]["subject"], serde_json::json!("Ping"));
        assert_eq!(again["template"]["to"], serde_json::Value::Null);
        assert_eq!(again["template"]["createdAt"], created_at);

        // templates.list (no input) returns { templates }.
        let listed = dispatch(&s, "templates.list", serde_json::Value::Null)
            .await
            .expect("list templates");
        let templates = listed["templates"].as_array().expect("templates array");
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0]["id"], template_id.as_str());

        // Blank/oversized names and oversized subjects are BAD_REQUEST
        // (upstream TemplatesManager limits).
        for bad in [
            serde_json::json!({ "name": "  " }),
            serde_json::json!({ "name": "x".repeat(101) }),
            serde_json::json!({ "name": "ok", "subject": "s".repeat(501) }),
        ] {
            let err = dispatch(&s, "templates.create", bad)
                .await
                .expect_err("invalid template");
            assert_eq!(
                serde_json::to_value(&err).expect("wire")["code"],
                serde_json::json!("BAD_REQUEST")
            );
        }

        // templates.delete {id} removes it; repeats stay success.
        let deleted = dispatch(
            &s,
            "templates.delete",
            serde_json::json!({ "id": template_id }),
        )
        .await
        .expect("delete template");
        assert_eq!(deleted["success"], serde_json::json!(true));
        let listed = dispatch(&s, "templates.list", serde_json::Value::Null)
            .await
            .expect("list templates");
        assert_eq!(listed["templates"], serde_json::json!([]));
        assert!(s
            .storage
            .get_template(&template_id)
            .expect("get template")
            .is_none());
    }

    #[tokio::test]
    async fn modify_labels_moves_threads_and_toggles_user_labels() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Movable", true),
            1,
        );

        // moveThreadsTo "archive" shape: add ARCHIVE, remove INBOX.
        let out = dispatch(
            &s,
            "mail.modifyLabels",
            serde_json::json!({
                "threadId": ["t1"], "addLabels": ["ARCHIVE"], "removeLabels": ["INBOX"]
            }),
        )
        .await
        .expect("archive move");
        assert!(out.is_null(), "void route returns null: {out}");
        let inbox = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "inbox", "q": "" }),
        )
        .await
        .expect("inbox list");
        assert!(listed_ids(&inbox).is_empty(), "left inbox: {inbox}");
        let archive = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "archive", "q": "" }),
        )
        .await
        .expect("archive list");
        assert_eq!(listed_ids(&archive), vec!["t1".to_string()]);
        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t1" }))
            .await
            .expect("get moved thread");
        let label_ids: Vec<&str> = thread["labels"]
            .as_array()
            .expect("labels")
            .iter()
            .map(|label| label["id"].as_str().unwrap())
            .collect();
        assert!(label_ids.contains(&"ARCHIVE"), "labels: {label_ids:?}");
        assert!(!label_ids.contains(&"INBOX"), "labels: {label_ids:?}");

        // Moving back works the same way (add INBOX, remove ARCHIVE).
        dispatch(
            &s,
            "mail.modifyLabels",
            serde_json::json!({
                "threadId": ["t1"], "addLabels": ["INBOX"], "removeLabels": ["ARCHIVE"]
            }),
        )
        .await
        .expect("move back to inbox");
        let inbox = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "inbox", "q": "" }),
        )
        .await
        .expect("inbox list");
        assert_eq!(listed_ids(&inbox), vec!["t1".to_string()]);

        // Remove-only INBOX (bulkArchive semantics) archives the thread.
        dispatch(
            &s,
            "mail.modifyLabels",
            serde_json::json!({ "threadId": ["t1"], "addLabels": [], "removeLabels": ["INBOX"] }),
        )
        .await
        .expect("remove-only archive");
        let archive = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "archive", "q": "" }),
        )
        .await
        .expect("archive list");
        assert_eq!(listed_ids(&archive), vec!["t1".to_string()]);
        dispatch(
            &s,
            "mail.modifyLabels",
            serde_json::json!({
                "threadId": ["t1"], "addLabels": ["INBOX"], "removeLabels": ["ARCHIVE"]
            }),
        )
        .await
        .expect("restore inbox");

        // User labels toggle thread_labels membership; listThreads
        // labelIds filters join it.
        let label = dispatch(&s, "labels.create", serde_json::json!({ "name": "Travel" }))
            .await
            .expect("create travel label");
        assert!(label.is_null(), "void route returns null: {label}");
        let label_id = s
            .storage
            .list_labels("acc1")
            .expect("labels")
            .into_iter()
            .find(|label| label.name == "Travel")
            .expect("travel label")
            .id;
        dispatch(
            &s,
            "mail.modifyLabels",
            serde_json::json!({
                "threadId": ["t1"], "addLabels": [label_id.clone()], "removeLabels": []
            }),
        )
        .await
        .expect("add user label");
        let filtered = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "inbox", "q": "", "labelIds": [label_id.clone()] }),
        )
        .await
        .expect("label filtered list");
        assert_eq!(listed_ids(&filtered), vec!["t1".to_string()]);
        let thread = s.storage.get_thread("acc1", "t1").expect("thread");
        assert!(
            thread
                .labels
                .iter()
                .any(|l| l.id == label_id && l.name == "Travel"),
            "user label on wire thread: {:?}",
            thread.labels
        );
        dispatch(
            &s,
            "mail.modifyLabels",
            serde_json::json!({
                "threadId": ["t1"], "addLabels": [], "removeLabels": [label_id.clone()]
            }),
        )
        .await
        .expect("remove user label");
        let filtered = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "inbox", "q": "", "labelIds": [label_id] }),
        )
        .await
        .expect("label filtered list");
        assert!(listed_ids(&filtered).is_empty());

        // Empty thread list is a no-op returning the contract void value.
        let out = dispatch(
            &s,
            "mail.modifyLabels",
            serde_json::json!({ "threadId": [], "addLabels": ["INBOX"] }),
        )
        .await
        .expect("empty modifyLabels");
        assert!(out.is_null(), "void route returns null: {out}");
    }

    #[tokio::test]
    async fn toggle_important_dispatch() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Important?", true),
            1,
        );

        let out = dispatch(
            &s,
            "mail.toggleImportant",
            serde_json::json!({ "ids": ["t1"], "important": true }),
        )
        .await
        .expect("mark important");
        assert!(out.is_null(), "void route returns null: {out}");
        let record = s.storage.get_message("m1").expect("m1").expect("present");
        assert!(record.important, "important column set");
        let ids = ["a", "b", "c", "t1"].map(str::to_owned);
        assert!(s.storage.batch_has_important("acc1", &ids).unwrap());
        assert!(!s.storage.batch_has_important("other", &ids).unwrap());
        assert!(s
            .storage
            .list_thread_labels("acc1", "t1")
            .expect("thread labels")
            .contains(&"IMPORTANT".to_string()));
        let thread = s.storage.get_thread("acc1", "t1").expect("thread");
        assert!(thread.messages[0]
            .tags
            .iter()
            .any(|tag| tag.id == "IMPORTANT"));
        let important = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "important", "q": "" }),
        )
        .await
        .expect("important list");
        assert_eq!(listed_ids(&important), vec!["t1".to_string()]);
        let counts = dispatch(&s, "mail.count", serde_json::Value::Null)
            .await
            .expect("count");
        let important_count = counts
            .as_array()
            .expect("array")
            .iter()
            .find(|c| c["label"] == "IMPORTANT")
            .expect("important count row");
        assert_eq!(important_count["count"], serde_json::json!(1));

        // No-flag form (thread-display) toggles from wire state.
        dispatch(
            &s,
            "mail.toggleImportant",
            serde_json::json!({ "ids": ["t1"] }),
        )
        .await
        .expect("toggle important off");
        let record = s.storage.get_message("m1").expect("m1").expect("present");
        assert!(!record.important, "important column cleared");
        let important = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "important", "q": "" }),
        )
        .await
        .expect("important list");
        assert!(listed_ids(&important).is_empty(), "{important}");
    }

    #[tokio::test]
    async fn snooze_unsnooze_dispatch_and_read_time_expiry() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Snooze me", true),
            1,
        );
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t2",
            &sample_message("m2", "t2", "Stay", true),
            2,
        );

        // snoozeThreads {ids, wakeAt} (optimisticSnooze shape).
        let out = dispatch(
            &s,
            "mail.snoozeThreads",
            serde_json::json!({ "ids": ["t1"], "wakeAt": "2999-01-01T00:00:00.000Z" }),
        )
        .await
        .expect("snooze");
        assert!(out.is_null(), "void route returns null: {out}");
        let inbox = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "inbox", "q": "" }),
        )
        .await
        .expect("inbox list");
        assert_eq!(listed_ids(&inbox), vec!["t2".to_string()]);
        let snoozed = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "snoozed", "q": "" }),
        )
        .await
        .expect("snoozed list");
        assert_eq!(listed_ids(&snoozed), vec!["t1".to_string()]);
        let counts = dispatch(&s, "mail.count", serde_json::Value::Null)
            .await
            .expect("count");
        let snoozed_count = counts
            .as_array()
            .expect("array")
            .iter()
            .find(|c| c["label"] == "SNOOZED")
            .expect("snoozed count row");
        assert_eq!(snoozed_count["count"], serde_json::json!(1));

        // unsnoozeThreads {ids} returns the thread to its folder.
        dispatch(
            &s,
            "mail.unsnoozeThreads",
            serde_json::json!({ "ids": ["t1"] }),
        )
        .await
        .expect("unsnooze");
        let inbox = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "inbox", "q": "" }),
        )
        .await
        .expect("inbox list");
        let mut ids = listed_ids(&inbox);
        ids.sort();
        assert_eq!(ids, vec!["t1".to_string(), "t2".to_string()]);
        let snoozed = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "snoozed", "q": "" }),
        )
        .await
        .expect("snoozed list");
        assert!(listed_ids(&snoozed).is_empty());

        // Read-time expiry: a wake instant in the past (here via the
        // "until" alias spelling) is already expired, so the thread
        // never leaves its folder.
        dispatch(
            &s,
            "mail.snoozeThreads",
            serde_json::json!({ "ids": ["t2"], "until": "2000-01-01T00:00:00Z" }),
        )
        .await
        .expect("snooze in the past");
        let inbox = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "inbox", "q": "" }),
        )
        .await
        .expect("inbox list");
        assert!(listed_ids(&inbox).contains(&"t2".to_string()), "{inbox}");
        assert!(s
            .storage
            .list_snoozed_thread_ids("acc1")
            .expect("active snoozes")
            .is_empty());

        // A missing wake instant is a typed BAD_REQUEST.
        let err = dispatch(
            &s,
            "mail.snoozeThreads",
            serde_json::json!({ "ids": ["t1"] }),
        )
        .await
        .expect_err("missing wakeAt");
        let wire = serde_json::to_value(&err).unwrap();
        assert_eq!(wire["code"], "BAD_REQUEST", "{wire}");
    }

    #[tokio::test]
    async fn bulk_handlers_and_delete_all_spam() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Archive me", true),
            1,
        );
        let mut spam_mb = mail_core::Mailbox::new("mb-spam", "acc1", "Spam", 1);
        spam_mb.special_use = Some("\\Junk".to_string());
        s.storage.upsert_mailbox(&spam_mb).expect("spam mailbox");
        s.storage
            .upsert_parsed_message(
                "acc1",
                "mb-spam",
                "t2",
                3,
                &sample_message("m2", "t2", "Prize", true),
            )
            .expect("spam message");

        // bulkArchive = remove INBOX (upstream), bulkStar/bulkMarkImportant
        // are the STARRED/IMPORTANT flag ops.
        dispatch(&s, "mail.bulkArchive", serde_json::json!({ "ids": ["t1"] }))
            .await
            .expect("bulkArchive");
        let archive = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "archive", "q": "" }),
        )
        .await
        .expect("archive list");
        assert_eq!(listed_ids(&archive), vec!["t1".to_string()]);

        dispatch(&s, "mail.bulkStar", serde_json::json!({ "ids": ["t2"] }))
            .await
            .expect("bulkStar");
        assert!(
            s.storage
                .get_message("m2")
                .expect("m2")
                .expect("present")
                .flagged
        );
        dispatch(
            &s,
            "mail.bulkMarkImportant",
            serde_json::json!({ "ids": ["t2"] }),
        )
        .await
        .expect("bulkMarkImportant");
        assert!(
            s.storage
                .get_message("m2")
                .expect("m2")
                .expect("present")
                .important
        );
        // Audit R2 P1: bulk mutations must QUEUE server flag pushes
        // (previously local-only, diverging from other clients).
        let queued = s.storage.list_outbox(None).expect("outbox");
        let payloads: Vec<String> = queued.iter().map(|e| e.payload_json.clone()).collect();
        assert!(
            payloads
                .iter()
                .any(|p| p.contains("flagStore") && p.contains("Flagged")),
            "bulkStar queued \\Flagged push: {payloads:?}"
        );
        assert!(
            payloads
                .iter()
                .any(|p| p.contains("flagStore") && p.contains("EmaylImportant")),
            "bulkMarkImportant queued keyword push: {payloads:?}"
        );

        // deleteAllSpam moves spam threads to trash and reports the count.
        let out = dispatch(&s, "mail.deleteAllSpam", serde_json::Value::Null)
            .await
            .expect("deleteAllSpam");
        assert_eq!(out["success"], serde_json::json!(true));
        assert_eq!(out["message"], serde_json::json!("Deleted spam"));
        assert_eq!(out["count"], serde_json::json!(1));
        let trash = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "trash", "q": "" }),
        )
        .await
        .expect("trash list");
        assert_eq!(listed_ids(&trash), vec!["t2".to_string()]);
    }

    #[tokio::test]
    async fn get_message_attachments_is_account_scoped_and_contract_shaped() {
        let s = state();
        s.storage
            .upsert_account(&AccountRecord::new("acc2", "bob@test.emayl", "imap"))
            .expect("acc2");
        let mut msg = sample_message("m2", "t2", "Other account", true);
        msg.attachments = Some(vec![mail_core::Attachment {
            attachment_id: "a2".to_string(),
            filename: "secret.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size: 6,
            body: "c2VjcmV0".to_string(),
            headers: vec![mail_core::HeaderPair {
                name: None,
                value: None,
            }],
        }]);
        seed_message(&s, "acc2", "mb-acc2", "t2", &msg, 1);

        // Active account is acc1; acc2's message id must not resolve.
        let atts = dispatch(
            &s,
            "mail.getMessageAttachments",
            serde_json::json!({ "messageId": "m2" }),
        )
        .await
        .expect("cross-account attachments");
        assert_eq!(atts, serde_json::json!([]));

        // Switching the active account makes it visible, with contract-shaped
        // headers (non-null strings) and the on-demand body.
        s.storage.set_default_account("acc2").expect("default acc2");
        let atts = dispatch(
            &s,
            "mail.getMessageAttachments",
            serde_json::json!({ "messageId": "m2" }),
        )
        .await
        .expect("attachments");
        assert_eq!(atts[0]["filename"], serde_json::json!("secret.pdf"));
        assert_eq!(atts[0]["body"], serde_json::json!("c2VjcmV0"));
        assert_eq!(
            atts[0]["headers"],
            serde_json::json!([{ "name": "", "value": "" }])
        );
        let keys: Vec<&str> = atts[0]
            .as_object()
            .expect("attachment object")
            .keys()
            .map(String::as_str)
            .collect();
        for expected in [
            "filename",
            "mimeType",
            "size",
            "attachmentId",
            "headers",
            "body",
        ] {
            assert!(keys.contains(&expected), "missing {expected} in {atts}");
        }
        assert_eq!(keys.len(), 6, "extra attachment keys: {keys:?}");
    }

    #[tokio::test]
    async fn attachment_fetch_timeout_returns_clear_error() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        let server = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_secs(2)).await;
                drop(stream);
            }
        });
        let storage = Arc::new(Storage::open_in_memory().expect("db"));
        storage
            .upsert_account(&AccountRecord::new("acc1", "alice@test.emayl", "imap"))
            .expect("account");
        storage
            .upsert_imap_settings(&mail_storage::ImapSettings {
                account_id: "acc1".into(),
                imap_host: "127.0.0.1".into(),
                imap_port: port,
                imap_security: "tls".into(),
                imap_username: "alice@test.emayl".into(),
                smtp_host: "smtp.example.com".into(),
                smtp_port: 465,
                smtp_security: "tls".into(),
                smtp_username: "alice@test.emayl".into(),
                auth_method: "password".into(),
                server_saves_sent: false,
            })
            .expect("settings");
        storage
            .upsert_mailbox(&mail_core::Mailbox::new("mb", "acc1", "INBOX", 1))
            .expect("mailbox");
        let secrets: Arc<dyn SecretStore> = Arc::new(MemoryStore::new());
        secrets
            .put("acc1", &Secret::Password("pw".to_string()))
            .expect("secret");
        let sync = Arc::new(SyncManager::new(
            storage.clone(),
            Arc::new(NoopEvents),
            secrets.clone(),
        ));
        let app = AppState {
            storage,
            sync,
            secrets,
            imap_validator: accepting_validator(),
            create_lock: tokio::sync::Mutex::new(()),
        };
        let record = mail_storage::MessageRecord {
            account_id: "acc1".into(),
            mailbox_id: "mb".into(),
            uid: 1,
            ..Default::default()
        };
        let err = fetch_attachments_via_imap_bounded(&app, &record, Duration::from_millis(50))
            .await
            .expect_err("stalled server must time out");
        assert!(err.contains("timed out"), "{err}");
        server.abort();
    }

    #[tokio::test]
    async fn mail_get_ships_single_html_copy_and_no_attachment_bodies() {
        let s = state();
        let mut msg = sample_message("m1", "t1", "With attachment", true);
        msg.processed_html = "<p>hello <b>world</b></p>".to_string();
        msg.decoded_body = Some("hello world".to_string());
        msg.attachments = Some(vec![mail_core::Attachment {
            attachment_id: "a1".to_string(),
            filename: "orig.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            size: 4,
            body: "b3JpZw==".to_string(),
            headers: vec![],
        }]);
        seed_message(&s, "acc1", "mb-inbox", "t1", &msg, 1);

        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t1" }))
            .await
            .expect("get");
        for message in [&thread["messages"][0], &thread["latest"]] {
            assert_eq!(
                message["processedHtml"],
                serde_json::json!(""),
                "duplicate processedHtml must not be shipped: {message}"
            );
            assert_eq!(
                message["decodedBody"],
                serde_json::json!("<p>hello <b>world</b></p>"),
                "client-rendered decodedBody carries the single HTML copy: {message}"
            );
            assert_eq!(
                message["attachments"][0]["filename"],
                serde_json::json!("orig.pdf")
            );
            assert_eq!(
                message["attachments"][0]["body"],
                serde_json::json!(""),
                "attachment base64 bodies are on demand only: {message}"
            );
        }

        // On-demand fetch still returns the base64 body.
        let atts = dispatch(
            &s,
            "mail.getMessageAttachments",
            serde_json::json!({ "messageId": "m1" }),
        )
        .await
        .expect("attachments");
        assert_eq!(atts[0]["body"], serde_json::json!("b3JpZw=="));
    }

    #[tokio::test]
    async fn send_requires_contract_fields_and_routes_match_contract_shapes() {
        let s = state();
        seed_message(
            &s,
            "acc1",
            "mb-inbox",
            "t1",
            &sample_message("m1", "t1", "Hi", true),
            1,
        );

        // Contract marks to, subject and message required; missing ones are
        // rejected as invalid input instead of silently defaulting.
        for payload in [
            serde_json::json!({ "to": [{ "email": "bob@test.emayl" }], "subject": "Hi" }),
            serde_json::json!({ "to": [{ "email": "bob@test.emayl" }], "message": "<p>Hi</p>" }),
            serde_json::json!({ "subject": "Hi", "message": "<p>Hi</p>" }),
        ] {
            let err = dispatch(&s, "mail.send", payload)
                .await
                .expect_err("missing required send field");
            let wire = serde_json::to_value(&err).expect("wire");
            assert_eq!(wire["code"], serde_json::json!("BAD_REQUEST"), "{wire}");
        }
        assert!(s.storage.list_outbox(Some("queued")).expect("q").is_empty());

        let send = dispatch(
            &s,
            "mail.send",
            serde_json::json!({
                "to": [{ "email": "bob@test.emayl" }],
                "subject": "Hi",
                "message": "<p>Hi</p>"
            }),
        )
        .await
        .expect("send");
        assert_eq!(send["success"], serde_json::json!(true));
        assert!(
            send["outboxId"].is_i64(),
            "send returns its outbox id: {send}"
        );

        // z.void() routes return null, not { success: true } / label objects.
        for (path, input) in [
            ("mail.markAsRead", serde_json::json!({ "ids": [] })),
            ("mail.markAsUnread", serde_json::json!({ "ids": [] })),
            ("mail.toggleStar", serde_json::json!({ "ids": [] })),
            ("mail.toggleImportant", serde_json::json!({ "ids": [] })),
            (
                "mail.modifyLabels",
                serde_json::json!({ "threadId": [], "addLabels": [] }),
            ),
            ("mail.delete", serde_json::json!({ "id": "t1" })),
            ("mail.bulkDelete", serde_json::json!({ "ids": [] })),
            ("mail.bulkArchive", serde_json::json!({ "ids": [] })),
            ("mail.bulkMute", serde_json::json!({ "ids": [] })),
            (
                "mail.snoozeThreads",
                serde_json::json!({ "ids": [], "wakeAt": "2999-01-01T00:00:00Z" }),
            ),
            ("mail.unsnoozeThreads", serde_json::json!({ "ids": [] })),
            ("labels.create", serde_json::json!({ "name": "Contract" })),
            (
                "connections.setDefault",
                serde_json::json!({ "connectionId": "acc1" }),
            ),
        ] {
            let out = dispatch(&s, path, input).await.unwrap_or_else(|e| {
                panic!("{path} failed: {}", serde_json::to_value(e).expect("wire"))
            });
            assert!(out.is_null(), "{path} must return contract void: {out}");
        }
    }
    #[tokio::test]
    async fn mail_list_threads_search_filters_and_pages_in_sql() {
        let s = state();
        for (i, (id, subject)) in [
            ("m1", "zebra one"),
            ("m2", "other"),
            ("m3", "zebra two"),
            ("m4", "zebra three"),
        ]
        .iter()
        .enumerate()
        {
            let mut msg = sample_message(id, &format!("t{}", i + 1), subject, true);
            msg.received_on = format!("2026-12-0{}T15:24:00Z", i + 1);
            seed_message(
                &s,
                "acc1",
                "mb-inbox",
                &format!("t{}", i + 1),
                &msg,
                (i + 1) as u64,
            );
        }
        s.storage
            .set_thread_label("acc1", "t1", "LabelWork", true)
            .expect("label t1");
        s.storage
            .set_thread_label("acc1", "t3", "LabelWork", true)
            .expect("label t3");
        let page1 = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({
                "folder": "inbox", "q": "zebra", "labelIds": ["LabelWork"], "maxResults": 1
            }),
        )
        .await
        .expect("search page 1");
        assert_eq!(listed_ids(&page1), vec!["t3".to_string()]);
        let token = page1["nextPageToken"]
            .as_str()
            .expect("next token")
            .to_string();
        let page2 = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({
                "folder": "inbox", "q": "zebra", "labelIds": ["LabelWork"],
                "maxResults": 1, "cursor": token
            }),
        )
        .await
        .expect("search page 2");
        assert_eq!(listed_ids(&page2), vec!["t1".to_string()]);
        assert!(page2["nextPageToken"].is_null());
    }

    #[tokio::test]
    async fn mail_list_unified_inbox_pages_across_accounts_with_keyset_cursor() {
        let s = state();
        s.storage
            .upsert_account(&AccountRecord::new("acc2", "bob@test.emayl", "imap"))
            .expect("acc2");
        for (idx, (account, thread, received)) in [
            ("acc1", "t1", "2026-12-01T10:00:00Z"),
            ("acc1", "t2", "2026-12-03T10:00:00Z"),
            ("acc1", "t3", "2026-12-05T10:00:00Z"),
            ("acc2", "t4", "2026-12-02T10:00:00Z"),
            ("acc2", "t5", "2026-12-04T10:00:00Z"),
        ]
        .into_iter()
        .enumerate()
        {
            let uid = idx as u64 + 1;
            let mut msg = sample_message(&format!("m{uid}"), thread, "Unified", true);
            msg.received_on = received.to_string();
            seed_message(&s, account, &format!("mb-{account}"), thread, &msg, uid);
        }
        let mut seen = Vec::new();
        let mut cursor = String::new();
        let mut pages = 0;
        loop {
            let out = dispatch(
                &s,
                "mail.listUnifiedInbox",
                serde_json::json!({ "maxResults": 2, "cursor": cursor }),
            )
            .await
            .expect("unified page");
            pages += 1;
            let threads = out["threads"].as_array().expect("threads");
            assert!(!threads.is_empty(), "deep page must not be empty");
            for thread in threads {
                seen.push((
                    thread["connectionId"].as_str().unwrap().to_string(),
                    thread["id"].as_str().unwrap().to_string(),
                ));
            }
            match out["nextPageToken"].as_str() {
                Some(next) => cursor = next.to_string(),
                None => break,
            }
            assert!(pages < 10, "pagination did not terminate");
        }
        assert_eq!(pages, 3, "5 rows at page size 2 = 3 pages");
        assert_eq!(seen.len(), 5);
        let unique: std::collections::HashSet<_> = seen.into_iter().collect();
        assert_eq!(unique.len(), 5);
    }

    // ----------------------------------------------------- draft lifecycle

    /// Seeds the original inbox message plus a synced server draft (the
    /// uploaded copy) in the same thread, returning the mirror row id.
    fn seed_thread_with_server_draft(
        s: &AppState,
        thread_id: &str,
        rfc_id: &str,
        uid: u64,
        body: &str,
    ) -> String {
        seed_thread_with_server_draft_for(s, thread_id, "orig-1", 1, rfc_id, uid, body)
    }

    fn seed_thread_with_server_draft_for(
        s: &AppState,
        thread_id: &str,
        original_id: &str,
        original_uid: u64,
        rfc_id: &str,
        uid: u64,
        body: &str,
    ) -> String {
        let account = s.active_account().expect("account");
        let mut original = sample_message(original_id, thread_id, "Hello there", false);
        original.body = "original body".into();
        original.decoded_body = Some("original body".into());
        original.processed_html = "<p>original body</p>".into();
        seed_message(
            s,
            &account,
            "mb-inbox-pair",
            thread_id,
            &original,
            original_uid,
        );
        let mut mb = mail_core::Mailbox::new("mb-drafts-t", &account, "Drafts", 7);
        mb.special_use = Some("\\Drafts".to_string());
        s.storage.upsert_mailbox(&mb).expect("drafts mailbox");
        let mut draft = sample_message(&format!("srv-{uid}"), thread_id, "Re: Hello there", false);
        draft.tags = vec![];
        draft.sender = mail_core::Participant::from_email("alice@test.emayl");
        draft.to = vec![mail_core::Participant::from_email(
            "alice@other.example.com",
        )];
        draft.is_draft = Some(true);
        draft.message_id = Some(rfc_id.to_string());
        draft.in_reply_to = original.message_id.clone();
        draft.received_on = "2026-12-09T16:00:00Z".to_string();
        draft.body = body.to_string();
        draft.decoded_body = Some(body.to_string());
        draft.processed_html = if body.is_empty() {
            String::new()
        } else {
            format!("<p>{body}</p>")
        };
        s.storage
            .upsert_parsed_message(&account, "mb-drafts-t", thread_id, uid, &draft)
            .expect("server draft");
        s.storage
            .list_server_drafts(&account)
            .expect("refs")
            .into_iter()
            .find(|r| r.rfc_message_id.as_deref() == Some(rfc_id))
            .expect("mirror ref")
            .message_id
    }
    /// A local draft row linked to `rfc_id`, replying in `thread_id`.
    fn seed_linked_local_draft(s: &AppState, id: &str, thread_id: &str, rfc_id: &str, body: &str) {
        let account = s.active_account().expect("account");
        s.storage
            .upsert_draft(&mail_storage::DraftRecord {
                id: id.to_string(),
                account_id: account,
                thread_id: Some(thread_id.to_string()),
                payload: mail_core::CreateDraftData {
                    to: "alice@other.example.com".to_string(),
                    cc: None,
                    bcc: None,
                    subject: "Re: Hello there".to_string(),
                    message: body.to_string(),
                    attachments: None,
                    id: Some(id.to_string()),
                    thread_id: Some(thread_id.to_string()),
                    from_email: None,
                    in_reply_to: Some("<orig-1@example.com>".to_string()),
                    references: None,
                    reply_to_message_id: None,
                    is_forward: None,
                    is_emayl_suggestion: None,
                },
                updated_at: "2026-12-09T16:30:00Z".to_string(),
                server_message_id: Some(rfc_id.to_string()),
            })
            .expect("seed linked local draft");
    }

    fn draft_messages(thread: &serde_json::Value) -> Vec<serde_json::Value> {
        thread["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .filter(|m| m["isDraft"] == serde_json::json!(true))
            .cloned()
            .collect()
    }

    fn queued_draft_ops(s: &AppState, kind: &str) -> Vec<mail_storage::OutboxEntry> {
        let account = s.active_account().expect("account");
        s.storage
            .list_outbox_for_account(&account)
            .expect("outbox")
            .into_iter()
            .filter(|e| e.kind.as_deref() == Some(kind))
            .collect()
    }

    /// Scenario 2: a local draft plus its synced server copy in one thread
    /// must render the original body and exactly one draft, and the draft
    /// ids the card resolves must name that one draft.
    #[tokio::test]
    async fn thread_with_local_draft_and_server_copy_shows_body_and_one_draft() {
        let s = state();
        let rfc = "<pair-1@test.emayl>";
        seed_thread_with_server_draft(&s, "t-pair", rfc, 9, "server body");
        seed_linked_local_draft(&s, "draft_local_1", "t-pair", rfc, "<p>local body</p>");
        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t-pair" }))
            .await
            .expect("get thread");
        let messages = thread["messages"].as_array().expect("messages");
        assert_eq!(messages[0]["id"], "orig-1");
        assert_eq!(messages[0]["decodedBody"], "<p>original body</p>");
        assert_eq!(
            thread["latest"]["id"], "orig-1",
            "latest stays the real message"
        );
        let drafts = draft_messages(&thread);
        assert_eq!(
            drafts.len(),
            1,
            "one draft, not local + server copy: {drafts:?}"
        );
        assert_eq!(
            drafts[0]["id"], "draft_local_1",
            "the local draft wins (freshest)"
        );
        assert_eq!(drafts[0]["decodedBody"], "<p>local body</p>");
        assert_eq!(drafts[0]["inReplyTo"], "<orig-1@example.com>");
        assert_eq!(thread["isLatestDraft"], serde_json::json!(true));
        let ids = dispatch(
            &s,
            "drafts.forThread",
            serde_json::json!({ "threadId": "t-pair" }),
        )
        .await
        .expect("forThread");
        // The paired server copy resolves to the same local draft, so a card
        // opened from older thread data still edits the one draft.
        assert_eq!(
            ids,
            serde_json::json!([
                { "draftId": "draft_local_1", "messageId": "draft_local_1" },
                { "draftId": "draft_local_1", "messageId": "srv-9" }
            ])
        );
    }

    /// A local draft the server has not seen yet (offline, upload queued)
    /// still shows in its thread at once.
    #[tokio::test]
    async fn local_only_draft_shows_in_thread_immediately() {
        let s = state();
        let account = s.active_account().expect("account");
        let original = sample_message("orig-1", "t-new", "Hello there", false);
        seed_message(&s, &account, "mb-inbox-pair", "t-new", &original, 1);
        let created = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "alice@other.example.com", "subject": "Re: Hello there",
                "message": "<p>fresh</p>", "id": null, "threadId": "t-new",
                "fromEmail": null, "inReplyTo": "<orig-1@example.com>"
            }),
        )
        .await
        .expect("create");
        let id = created["id"].as_str().expect("id").to_string();
        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t-new" }))
            .await
            .expect("get thread");
        let drafts = draft_messages(&thread);
        assert_eq!(drafts.len(), 1, "{thread}");
        assert_eq!(drafts[0]["id"], serde_json::json!(id));
        assert_eq!(drafts[0]["decodedBody"], "<p>fresh</p>");
        assert_eq!(drafts[0]["sender"]["email"], "alice@test.emayl");
        let ids = dispatch(
            &s,
            "drafts.forThread",
            serde_json::json!({ "threadId": "t-new" }),
        )
        .await
        .expect("forThread");
        assert_eq!(ids, serde_json::json!([{ "draftId": id, "messageId": id }]));
    }

    /// Scenario 1a: discarding drops the mirror row of the server copy at
    /// once (no ghost card), queues exactly one server removal, and the
    /// re-synced mirror stays hidden while that removal is pending.
    #[tokio::test]
    async fn discard_removes_server_copy_mirror_immediately_and_stays_hidden() {
        let s = state();
        let account = s.active_account().expect("account");
        let rfc = "<ghost-1@test.emayl>";
        seed_thread_with_server_draft(&s, "t-ghost", rfc, 9, "server body");
        seed_linked_local_draft(&s, "draft_local_g", "t-ghost", rfc, "<p>local body</p>");
        dispatch(
            &s,
            "drafts.delete",
            serde_json::json!({ "id": "draft_local_g" }),
        )
        .await
        .expect("discard");
        assert!(s
            .storage
            .draft_mirror_row_ids(&account, rfc)
            .expect("rows")
            .is_empty());
        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t-ghost" }))
            .await
            .expect("get thread");
        assert!(
            draft_messages(&thread).is_empty(),
            "no ghost card: {thread}"
        );
        assert_eq!(thread["messages"][0]["decodedBody"], "<p>original body</p>");
        let ops = queued_draft_ops(&s, "deleteDraft");
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].message_id.as_deref(), Some(rfc));
        // A Drafts sync that lands before the queued removal runs must not
        // bring the discarded draft back.
        seed_thread_with_server_draft(&s, "t-ghost", rfc, 10, "server body");
        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t-ghost" }))
            .await
            .expect("get thread after resync");
        assert!(
            draft_messages(&thread).is_empty(),
            "stays discarded: {thread}"
        );
        let ids = dispatch(
            &s,
            "drafts.forThread",
            serde_json::json!({ "threadId": "t-ghost" }),
        )
        .await
        .expect("forThread");
        assert_eq!(ids, serde_json::json!([]));
    }

    /// Scenario 1c: discarding by the server row id removes EVERY mirror
    /// row of that Message-ID (an edited draft briefly has two).
    #[tokio::test]
    async fn discard_by_server_row_id_removes_every_copy() {
        let s = state();
        let account = s.active_account().expect("account");
        let rfc = "<dup-1@test.emayl>";
        let first = seed_thread_with_server_draft(&s, "t-dup", rfc, 9, "old body");
        // The replaced copy (re-uploaded under the same Message-ID, new UID).
        seed_thread_with_server_draft(&s, "t-dup", rfc, 10, "");
        assert_eq!(
            s.storage
                .draft_mirror_row_ids(&account, rfc)
                .expect("rows")
                .len(),
            2
        );
        dispatch(&s, "drafts.delete", serde_json::json!({ "id": first }))
            .await
            .expect("discard");
        assert!(s
            .storage
            .draft_mirror_row_ids(&account, rfc)
            .expect("rows")
            .is_empty());
        assert_eq!(queued_draft_ops(&s, "deleteDraft").len(), 1);
        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t-dup" }))
            .await
            .expect("get thread");
        assert!(draft_messages(&thread).is_empty(), "{thread}");
    }

    /// Scenario 1b: editing a draft opened from its server copy keeps the
    /// body, replaces that copy (same Message-ID) instead of forking a new
    /// one, and leaves exactly one draft in the thread.
    #[tokio::test]
    async fn editing_server_draft_replaces_copy_and_keeps_body() {
        let s = state();
        let account = s.active_account().expect("account");
        let rfc = "<edit-1@test.emayl>";
        let mirror = seed_thread_with_server_draft(&s, "t-edit", rfc, 9, "server body");
        let opened = dispatch(&s, "drafts.get", serde_json::json!({ "id": mirror }))
            .await
            .expect("open server draft");
        assert_eq!(
            opened["content"], "<p>server body</p>",
            "body survives open"
        );
        let saved = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "alice@other.example.com", "subject": "Re: Hello there",
                "message": "<p>edited body</p>", "id": mirror, "threadId": "t-edit",
                "fromEmail": null, "inReplyTo": "<orig-1@example.com>"
            }),
        )
        .await
        .expect("save edit");
        let new_id = saved["id"].as_str().expect("id").to_string();
        assert_ne!(new_id, mirror, "the edit gets its own durable local id");
        let local = s
            .storage
            .get_draft(&account, &new_id)
            .expect("get")
            .expect("row");
        assert_eq!(
            local.server_message_id.as_deref(),
            Some(rfc),
            "same Message-ID: replaces"
        );
        assert_eq!(local.thread_id.as_deref(), Some("t-edit"));
        let appends = queued_draft_ops(&s, "appendDraft");
        assert_eq!(appends.len(), 1);
        assert_eq!(appends[0].message_id.as_deref(), Some(rfc));
        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t-edit" }))
            .await
            .expect("get thread");
        let drafts = draft_messages(&thread);
        assert_eq!(drafts.len(), 1, "{thread}");
        assert_eq!(drafts[0]["id"], serde_json::json!(new_id));
        assert_eq!(drafts[0]["decodedBody"], "<p>edited body</p>");
        // Saving again reuses the local row (still one copy, one identity).
        let again = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "alice@other.example.com", "subject": "Re: Hello there",
                "message": "<p>edited twice</p>", "id": new_id, "threadId": "t-edit",
                "fromEmail": null
            }),
        )
        .await
        .expect("save again");
        assert_eq!(again["id"], serde_json::json!(new_id));
        // Re-opening the (now replaced) server row id resolves to the same local draft.
        let reopened = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "alice@other.example.com", "subject": "Re: Hello there",
                "message": "<p>third</p>", "id": mirror, "threadId": "t-edit", "fromEmail": null
            }),
        )
        .await
        .expect("save via stale server id");
        assert_eq!(
            reopened["id"],
            serde_json::json!(new_id),
            "no second local draft"
        );
        assert_eq!(
            s.storage
                .list_thread_drafts(&account, "t-edit")
                .expect("drafts")
                .len(),
            1
        );
        // And discarding it removes the local row and the server copy.
        dispatch(&s, "drafts.delete", serde_json::json!({ "id": new_id }))
            .await
            .expect("discard");
        assert!(s
            .storage
            .list_thread_drafts(&account, "t-edit")
            .expect("drafts")
            .is_empty());
        assert!(s
            .storage
            .draft_mirror_row_ids(&account, rfc)
            .expect("rows")
            .is_empty());
        let deletes = queued_draft_ops(&s, "deleteDraft");
        assert!(deletes.iter().all(|e| e.message_id.as_deref() == Some(rfc)));
        assert!(!deletes.is_empty());
    }

    /// A server draft with no local pair resolves to itself for the card.
    #[tokio::test]
    async fn server_only_draft_in_thread_resolves_to_itself() {
        let s = state();
        let mirror = seed_thread_with_server_draft(&s, "t-srv", "<srv-1@test.emayl>", 9, "body");
        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t-srv" }))
            .await
            .expect("get thread");
        let drafts = draft_messages(&thread);
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0]["id"], serde_json::json!(mirror));
        let ids = dispatch(
            &s,
            "drafts.forThread",
            serde_json::json!({ "threadId": "t-srv" }),
        )
        .await
        .expect("forThread");
        assert_eq!(
            ids,
            serde_json::json!([{ "draftId": mirror, "messageId": mirror }])
        );
    }

    /// Sending a draft consumes every copy the same way a discard does.
    #[tokio::test]
    async fn sent_draft_drops_local_row_and_every_mirror_copy() {
        let s = state();
        let account = s.active_account().expect("account");
        let rfc = "<send-1@test.emayl>";
        seed_thread_with_server_draft(&s, "t-send", rfc, 9, "server body");
        seed_linked_local_draft(&s, "draft_local_s", "t-send", rfc, "<p>local body</p>");
        remove_draft_everywhere(&s, &account, "draft_local_s", "mail.send").expect("cleanup");
        assert!(s
            .storage
            .get_draft(&account, "draft_local_s")
            .expect("get")
            .is_none());
        assert!(s
            .storage
            .draft_mirror_row_ids(&account, rfc)
            .expect("rows")
            .is_empty());
        assert_eq!(queued_draft_ops(&s, "deleteDraft").len(), 1);
    }

    /// Bulk delete in the Drafts folder is the same discard per row: no row,
    /// card or badge count survives for a copy whose removal is queued.
    #[tokio::test]
    async fn drafts_folder_and_badge_ignore_copies_with_queued_removal() {
        let s = state();
        let rfc = "<folder-1@test.emayl>";
        let first = seed_thread_with_server_draft(&s, "t-folder", rfc, 9, "body");
        let listed = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "draft", "q": "", "labelIds": [] }),
        )
        .await
        .expect("list");
        assert_eq!(listed_ids(&listed), vec!["t-folder".to_string()]);
        for id in [first.clone()] {
            dispatch(&s, "drafts.delete", serde_json::json!({ "id": id }))
                .await
                .expect("discard");
        }
        // The Drafts sync lands the old copy again before the queued removal ran.
        seed_thread_with_server_draft(&s, "t-folder", rfc, 10, "body");
        let listed = dispatch(
            &s,
            "mail.listThreads",
            serde_json::json!({ "folder": "draft", "q": "", "labelIds": [] }),
        )
        .await
        .expect("list after resync");
        assert!(listed_ids(&listed).is_empty(), "no ghost row: {listed}");
        let counts = dispatch(&s, "mail.count", serde_json::Value::Null)
            .await
            .expect("count");
        let draft_count = counts
            .as_array()
            .and_then(|rows| {
                rows.iter().find(|r| {
                    r["label"]
                        .as_str()
                        .is_some_and(|l| l.eq_ignore_ascii_case("draft"))
                })
            })
            .map(|r| r["count"].clone());
        assert_eq!(
            draft_count,
            Some(serde_json::json!(0)),
            "badge counts: {counts}"
        );
    }

    /// Drafts-folder delete discards the drafts of a row and leaves the
    /// conversation they reply to untouched (it used to move the whole thread
    /// to the bin and keep the local draft).
    #[tokio::test]
    async fn drafts_folder_delete_discards_drafts_not_the_conversation() {
        let s = state();
        let account = s.active_account().expect("account");
        let rfc = "<rows-1@test.emayl>";
        seed_thread_with_server_draft(&s, "t-rows", rfc, 9, "server body");
        seed_linked_local_draft(&s, "draft_local_r", "t-rows", rfc, "<p>local</p>");
        // A second, server-only draft in another thread and a new-mail draft.
        seed_thread_with_server_draft_for(
            &s,
            "t-rows2",
            "orig-2",
            2,
            "<rows-2@test.emayl>",
            10,
            "b2",
        );
        let new_mail = dispatch(
            &s,
            "drafts.create",
            serde_json::json!({
                "to": "bob@test.emayl", "subject": "New", "message": "<p>n</p>",
                "id": null, "threadId": null, "fromEmail": null
            }),
        )
        .await
        .expect("create")["id"]
            .as_str()
            .expect("id")
            .to_string();
        let out = dispatch(
            &s,
            "drafts.deleteRows",
            serde_json::json!({ "ids": ["t-rows", "t-rows2", new_mail] }),
        )
        .await
        .expect("delete rows");
        assert_eq!(out["count"], serde_json::json!(3));
        assert!(s.storage.list_drafts(&account).expect("drafts").is_empty());
        assert!(s
            .storage
            .list_server_drafts(&account)
            .expect("refs")
            .is_empty());
        let thread = dispatch(&s, "mail.get", serde_json::json!({ "id": "t-rows" }))
            .await
            .expect("conversation still there");
        assert_eq!(thread["messages"][0]["id"], "orig-1");
        assert!(
            thread["messages"][0]["tags"]
                .as_array()
                .expect("tags")
                .iter()
                .all(|t| t["id"] != "TRASH"),
            "the original message was not trashed: {thread}"
        );
        assert!(!queued_draft_ops(&s, "deleteDraft").is_empty());
    }
}
