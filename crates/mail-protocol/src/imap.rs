//! IMAP transport: async wrapper over async-imap (0.10) with rustls.
//!
//! Semantics mirror upstream client.ts (capabilities, ENABLE QRESYNC/
//! CONDSTORE, UTF8=ACCEPT attempt, IDLE with DONE after a bounded wait).
//!
//! Known async-imap 0.10 limitations (documented, with fallbacks):
//! - No ENABLE() helper and no QRESYNC select parameters (only plain
//!   SELECT / SELECT (CONDSTORE) / EXAMINE). QRESYNC resume parameters
//!   therefore cannot be sent; select() reports needs_rescan=true and the
//!   sync layer falls back to a UID SEARCH diff (per IMAP_PORT_SPEC).
//!   VANISHED/CHANGED from a QRESYNC select are likewise not exposed by
//!   parse_mailbox, so changed/vanished are always empty here.
//! - APPEND discards the APPENDUID response code; append() cannot return
//!   the new UID (callers re-select/search to learn it).
//! - Fetch::header() only recognises BODY[HEADER] sections; servers answer
//!   BODY.PEEK[HEADER.FIELDS (...)] with a Header section in imap-proto,
//!   and uid_fetch_headers additionally falls back to BODY.PEEK[HEADER]
//!   when a header block comes back empty.

use crate::error::{ProtocolError, Result};
use crate::folders::ListEntry;
use async_imap::types::{Capability, Flag, NameAttribute};
use async_imap::{Authenticator, Client, Session};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

/// Connect handshake limit (unchanged from the original 30s cap).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Per-operation limits after connect so a dead socket can never wedge a
/// watcher, outbox worker, or IPC call forever.
const CAPABILITY_TIMEOUT: Duration = Duration::from_secs(30);
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(not(test))]
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(test)]
const STATUS_TIMEOUT: Duration = Duration::from_millis(200);
const SELECT_TIMEOUT: Duration = Duration::from_secs(30);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);
const STORE_TIMEOUT: Duration = Duration::from_secs(30);
const APPEND_TIMEOUT: Duration = Duration::from_secs(120);
const CREATE_TIMEOUT: Duration = Duration::from_secs(30);
const EXPUNGE_TIMEOUT: Duration = Duration::from_secs(30);
const MOVE_TIMEOUT: Duration = Duration::from_secs(60);
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// How the connection is secured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsMode {
    /// Implicit TLS (port 993 style).
    Tls,
    /// Plaintext connect, then STARTTLS upgrade (required, not opportunistic).
    StartTls,
    /// Plaintext socket. Refused at the API level in production builds;
    /// only available to tests (cfg(test) / greenmail feature) against
    /// local test servers such as GreenMail.
    #[cfg(any(test, feature = "greenmail"))]
    PlainAllowedForTests,
}

/// Credentials for IMAP/SMTP authentication. Secrets are never logged
/// (Debug is redacted).
#[derive(Clone)]
pub enum AuthSecret {
    /// LOGIN-style username/password.
    Password(String),
    /// OAuth 2.0 access token for XOAUTH2.
    OAuth2(String),
}

impl fmt::Debug for AuthSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthSecret::Password(_) => f.write_str("Password(<redacted>)"),
            AuthSecret::OAuth2(_) => f.write_str("OAuth2(<redacted>)"),
        }
    }
}

/// XOAUTH2 SASL authenticator for async-imap (initial response form).
struct Xoauth2Authenticator {
    user: String,
    token: String,
}

impl Authenticator for &Xoauth2Authenticator {
    type Response = Vec<u8>;
    fn process(&mut self, challenge: &[u8]) -> Vec<u8> {
        if !challenge.is_empty() {
            return Vec::new();
        }
        let mut payload = format!("user={}", self.user);
        payload.push('\u{1}');
        payload.push_str("auth=Bearer ");
        payload.push_str(&self.token);
        payload.push('\u{1}');
        payload.push('\u{1}');
        payload.into_bytes()
    }
}

/// Unified connection stream (plaintext tests / STARTTLS source, or
/// rustls-wrapped). Debug is manual because the inner TLS stream type is
/// not assumed Debug across versions.
enum ConnStream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl fmt::Debug for ConnStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnStream::Plain(_) => f.write_str("ConnStream::Plain"),
            ConnStream::Tls(_) => f.write_str("ConnStream::Tls"),
        }
    }
}

impl AsyncRead for ConnStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            ConnStream::Plain(stream) => std::pin::Pin::new(stream).poll_read(cx, buf),
            ConnStream::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for ConnStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match &mut *self {
            ConnStream::Plain(stream) => std::pin::Pin::new(stream).poll_write(cx, buf),
            ConnStream::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            ConnStream::Plain(stream) => std::pin::Pin::new(stream).poll_flush(cx),
            ConnStream::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            ConnStream::Plain(stream) => std::pin::Pin::new(stream).poll_shutdown(cx),
            ConnStream::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

fn rustls_client_config() -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // The workspace's dependency unification leaves rustls with BOTH the ring
    // and aws-lc-rs providers compiled (reqwest/lettre each pull one), and
    // rustls 0.23 refuses to auto-select in that state. Pin the provider
    // explicitly: aws-lc-rs (the rustls default; post-quantum-ready, and the
    // ring provider is deprecated). TLS 1.3 + 1.2. This is why real-server TLS
    // hung while GreenMail (plaintext dev path) never caught it.
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .expect("static protocol versions are valid");
    Arc::new(builder.with_root_certificates(roots).with_no_client_auth())
}

fn server_name(
    host: &str,
) -> std::result::Result<rustls::pki_types::ServerName<'static>, ProtocolError> {
    // try_from accepts both DNS names and IP literals.
    rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|err| ProtocolError::Connection(format!("invalid server name {}: {}", host, err)))
}

/// One fetched message (subset of upstream FetchedMessage).
#[derive(Debug, Clone, Default)]
pub struct FetchedMessage {
    /// Message UID (0 when the server did not return one).
    pub uid: u32,
    /// Current flags (system flags keep their backslash form).
    pub flags: Vec<String>,
    /// INTERNALDATE as RFC 3339, when fetched.
    pub internal_date: Option<String>,
    /// RFC822.SIZE, when fetched.
    pub size: Option<u64>,
    /// CONDSTORE modseq, when fetched.
    pub modseq: Option<u64>,
    /// Header block bytes from BODY.PEEK[HEADER.FIELDS (...)] (or the
    /// BODY.PEEK[HEADER] fallback). Empty when headers were not fetched.
    pub header_block: Vec<u8>,
    /// Full message bytes, only populated by uid_fetch_raw.
    pub body: Option<Vec<u8>>,
}

/// STATUS result for one mailbox.
#[derive(Debug, Clone, Default)]
pub struct StatusInfo {
    /// UIDVALIDITY.
    pub uidvalidity: u64,
    /// UIDNEXT.
    pub uidnext: u32,
    /// Number of messages (MESSAGES).
    pub messages: u32,
    /// HIGHESTMODSEQ, when the server reported one.
    pub highest_modseq: Option<u64>,
}

/// QRESYNC resume parameters for select().
#[derive(Debug, Clone, Copy)]
pub struct QresyncParams {
    /// Last known UIDVALIDITY.
    pub uidvalidity: u32,
    /// Last known HIGHESTMODSEQ.
    pub modseq: u64,
}

/// Result of selecting a mailbox.
#[derive(Debug, Clone, Default)]
pub struct SelectInfo {
    /// UIDVALIDITY.
    pub uidvalidity: u64,
    /// UIDNEXT.
    pub uidnext: u32,
    /// EXISTS count.
    pub exists: u32,
    /// HIGHESTMODSEQ, when known.
    pub highest_modseq: Option<u64>,
    /// FLAGS defined in the mailbox.
    pub flags: Vec<String>,
    /// PERMANENTFLAGS defined in the mailbox.
    pub permanent_flags: Vec<String>,
    /// Whether the mailbox was opened read-only (EXAMINE).
    pub read_only: bool,
    /// True when QRESYNC parameters were actually applied. Always false
    /// with async-imap 0.10 (see module docs): the sync layer must rescan.
    pub qresync_applied: bool,
    /// True when the caller should run the no-QRESYNC fallback paths
    /// (flag rescan window + UID SEARCH expunge diff).
    pub needs_rescan: bool,
    /// Flag changes reported by QRESYNC. Always empty (crate limitation).
    pub changed: Vec<FetchedMessage>,
    /// UIDs vanished per QRESYNC. Always empty (crate limitation).
    pub vanished: Vec<u32>,
}

/// APPEND outcome. async-imap does not surface APPENDUID, so both fields
/// are None; use after-append SEARCH/STATUS to learn the UID.
#[derive(Debug, Clone, Copy, Default)]
pub struct AppendInfo {
    /// Destination UIDVALIDITY, when known.
    pub uid_validity: Option<u32>,
    /// New message UID, when known.
    pub uid: Option<u32>,
}

/// Items requested by uid_fetch_headers.
#[derive(Debug, Clone)]
pub struct FetchItems {
    /// Header field names for BODY.PEEK[HEADER.FIELDS (...)].
    pub header_fields: Vec<String>,
    /// Include MODSEQ in the fetch (only valid with CONDSTORE).
    pub include_modseq: bool,
}

impl Default for FetchItems {
    fn default() -> Self {
        FetchItems {
            header_fields: [
                "MESSAGE-ID",
                "IN-REPLY-TO",
                "REFERENCES",
                "SUBJECT",
                "DATE",
                "FROM",
                "TO",
                "CC",
                "LIST-ID",
                "LIST-UNSUBSCRIBE",
                "PRECEDENCE",
                "AUTO-SUBMITTED",
                "FEEDBACK-ID",
                "X-AUTO-RESPONSE-SUPPRESS",
                "X-CAMPAIGN",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            include_modseq: false,
        }
    }
}

/// STORE mode for uid_store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreMode {
    /// +FLAGS: add flags.
    Add,
    /// -FLAGS: remove flags.
    Remove,
    /// FLAGS: replace flags.
    Set,
}

/// Outcome of an IDLE wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleOutcome {
    /// The server reported a mailbox change (new mail, flag update).
    Changed,
    /// The server reported that messages left the mailbox (untagged
    /// EXPUNGE or VANISHED). The caller should reconcile expunges now
    /// instead of waiting for the periodic pass.
    Expunged,
    /// The wait elapsed with no change (send DONE, keep connection).
    Timeout,
    /// The server does not offer IDLE.
    Unsupported,
    /// The connection dropped; the caller must reconnect and re-select.
    Disconnected,
}

/// Maps an untagged response that woke IDLE to an outcome. EXPUNGE and
/// VANISHED mean messages left the mailbox; everything else (EXISTS,
/// FETCH flag updates, RECENT) is a plain change.
fn classify_idle_data(response: &async_imap::imap_proto::Response<'_>) -> IdleOutcome {
    use async_imap::imap_proto::Response;
    match response {
        Response::Expunge(_) | Response::Vanished { .. } => IdleOutcome::Expunged,
        _ => IdleOutcome::Changed,
    }
}

/// An authenticated IMAP connection. Methods take &mut self (IMAP is
/// strictly sequential); the sync layer owns one connection per account.
pub struct ImapConnection {
    session: Option<Session<ConnStream>>,
    capabilities: Vec<String>,
    selected: Option<String>,
}

fn flag_to_string(flag: &Flag<'_>) -> String {
    match flag {
        Flag::Seen => "\\Seen".to_string(),
        Flag::Answered => "\\Answered".to_string(),
        Flag::Flagged => "\\Flagged".to_string(),
        Flag::Deleted => "\\Deleted".to_string(),
        Flag::Draft => "\\Draft".to_string(),
        Flag::Recent => "\\Recent".to_string(),
        Flag::MayCreate => "\\*".to_string(),
        Flag::Custom(value) => value.as_ref().to_string(),
    }
}

fn name_attribute_to_string(attr: &NameAttribute<'_>) -> String {
    match attr {
        NameAttribute::NoInferiors => "\\NoInferiors".to_string(),
        NameAttribute::NoSelect => "\\NoSelect".to_string(),
        NameAttribute::Marked => "\\Marked".to_string(),
        NameAttribute::Unmarked => "\\Unmarked".to_string(),
        NameAttribute::All => "\\All".to_string(),
        NameAttribute::Archive => "\\Archive".to_string(),
        NameAttribute::Drafts => "\\Drafts".to_string(),
        NameAttribute::Flagged => "\\Flagged".to_string(),
        NameAttribute::Junk => "\\Junk".to_string(),
        NameAttribute::Sent => "\\Sent".to_string(),
        NameAttribute::Trash => "\\Trash".to_string(),
        NameAttribute::Extension(value) => value.as_ref().to_string(),
        _ => String::new(),
    }
}

fn has_capability(caps: &[String], name: &str) -> bool {
    caps.iter().any(|c| c.eq_ignore_ascii_case(name))
}

/// Bounded wrapper around one post-connect IMAP operation. Kept as a macro
/// so the in-flight future can borrow both the session and caller arguments
/// without boxing/lifetime gymnastics. On timeout the desynchronized session
/// is dropped (so `is_connected()` becomes false and callers reconnect) and
/// a typed timeout error is returned.
macro_rules! with_deadline {
    ($owner:ident, $op:expr, $limit:expr, |$session:ident| $body:block) => {{
        async {
            let Some(mut $session) = $owner.session.take() else {
                return Err(ProtocolError::Connection(
                    "connection is closed".to_string(),
                ));
            };
            match tokio::time::timeout($limit, async { $body }).await {
                Ok(result) => {
                    $owner.session = Some($session);
                    result
                }
                Err(_) => {
                    // `$session` is dropped at the end of this scope;
                    // callers observe a closed connection instead of a
                    // stream whose in-flight response is still pending.
                    Err(ProtocolError::Timeout(format!(
                        "IMAP {} timed out after {:?}",
                        $op, $limit
                    )))
                }
            }
        }
    }};
}

impl ImapConnection {
    /// Connects and authenticates. Plaintext (non-TLS) modes are refused
    /// with PlaintextRefused outside tests.
    pub async fn connect(
        host: &str,
        port: u16,
        security: TlsMode,
        username: &str,
        secret: &AuthSecret,
    ) -> Result<ImapConnection> {
        tokio::time::timeout(
            CONNECT_TIMEOUT,
            Self::connect_inner(host, port, security, username, secret),
        )
        .await
        .map_err(|_| ProtocolError::Connection("IMAP connection or login timed out".into()))?
    }

    async fn connect_inner(
        host: &str,
        port: u16,
        security: TlsMode,
        username: &str,
        secret: &AuthSecret,
    ) -> Result<ImapConnection> {
        let tcp = TcpStream::connect((host, port))
            .await
            .map_err(|err| ProtocolError::Connection(err.to_string()))?;

        let mut client: Client<ConnStream> = match security {
            TlsMode::Tls => {
                let connector = tokio_rustls::TlsConnector::from(rustls_client_config());
                let name = server_name(host)?;
                let tls = connector.connect(name, tcp).await.map_err(|err| {
                    ProtocolError::Connection(format!("TLS handshake failed: {}", err))
                })?;
                Client::new(ConnStream::Tls(Box::new(tls)))
            }
            TlsMode::StartTls => {
                let mut client = Client::new(ConnStream::Plain(tcp));
                // Read the greeting first so buffered plaintext is consumed
                // before the upgrade (async-imap STARTTLS pattern).
                match client.read_response().await {
                    Some(Ok(_greeting)) => {}
                    _ => {
                        return Err(ProtocolError::Connection(
                            "server closed connection before greeting".to_string(),
                        ));
                    }
                }
                client
                    .run_command_and_check_ok("STARTTLS", None)
                    .await
                    .map_err(|err| match err {
                        async_imap::error::Error::No(msg) | async_imap::error::Error::Bad(msg) => {
                            ProtocolError::Connection(format!(
                                "server does not offer STARTTLS: {}",
                                msg
                            ))
                        }
                        other => ProtocolError::Connection(format!("STARTTLS failed: {}", other)),
                    })?;
                let plain = match client.into_inner() {
                    ConnStream::Plain(stream) => stream,
                    ConnStream::Tls(_) => {
                        return Err(ProtocolError::Connection(
                            "unexpected TLS stream before STARTTLS".to_string(),
                        ));
                    }
                };
                let connector = tokio_rustls::TlsConnector::from(rustls_client_config());
                let name = server_name(host)?;
                let tls = connector.connect(name, plain).await.map_err(|err| {
                    ProtocolError::Connection(format!("TLS handshake failed: {}", err))
                })?;
                Client::new(ConnStream::Tls(Box::new(tls)))
            }
            #[cfg(any(test, feature = "greenmail"))]
            TlsMode::PlainAllowedForTests => Client::new(ConnStream::Plain(tcp)),
        };

        let session = match secret {
            AuthSecret::Password(password) => client
                .login(username, password.as_str())
                .await
                .map_err(|(err, _client)| map_auth_error(err))?,
            AuthSecret::OAuth2(token) => {
                // async-imap interprets any non-continuation as the tagged completion.
                // STARTTLS already consumed the greeting before the TLS upgrade.
                if !matches!(security, TlsMode::StartTls)
                    && !matches!(client.read_response().await, Some(Ok(_)))
                {
                    return Err(ProtocolError::Connection("Missing IMAP greeting".into()));
                }
                let auth = Xoauth2Authenticator {
                    user: username.to_string(),
                    token: token.clone(),
                };
                client
                    .authenticate("XOAUTH2", &auth)
                    .await
                    .map_err(|(err, _client)| map_auth_error(err))?
            }
        };

        let mut conn = ImapConnection {
            session: Some(session),
            capabilities: Vec::new(),
            selected: None,
        };
        conn.refresh_capabilities_inner().await?;
        conn.enable_extensions_inner().await;
        Ok(conn)
    }

    async fn refresh_capabilities_inner(&mut self) -> Result<Vec<String>> {
        let names = with_deadline!(self, "CAPABILITY", CAPABILITY_TIMEOUT, |session| {
            let caps = session.capabilities().await?;
            let mut names: Vec<String> = Vec::new();
            for cap in caps.iter() {
                match cap {
                    Capability::Imap4rev1 => names.push("IMAP4REV1".to_string()),
                    Capability::Auth(mech) => names.push(format!("AUTH={}", mech)),
                    Capability::Atom(atom) => names.push(atom.clone()),
                }
            }
            Ok(names)
        })
        .await?;
        self.capabilities = names.clone();
        Ok(names)
    }

    async fn enable_extensions_inner(&mut self) {
        // Best effort: async-imap has no ENABLE() helper; send the raw
        // command (untagged ENABLED responses are discarded by the crate).
        let wanted = if has_capability(&self.capabilities, "QRESYNC") {
            Some("QRESYNC")
        } else if has_capability(&self.capabilities, "CONDSTORE") {
            Some("CONDSTORE")
        } else {
            None
        };
        if let (Some(wanted), true) = (wanted, has_capability(&self.capabilities, "ENABLE")) {
            let command = format!("ENABLE {}", wanted);
            let _ = with_deadline!(self, "ENABLE", CAPABILITY_TIMEOUT, |session| {
                session.run_command_and_check_ok(&command).await?;
                Ok(())
            })
            .await;
        }
    }

    /// Server capabilities (upper-case atoms, AUTH=* included verbatim).
    pub async fn capabilities(&mut self) -> Result<Vec<String>> {
        self.refresh_capabilities_inner().await
    }

    /// Cached capabilities from connect time (no round-trip).
    pub fn cached_capabilities(&self) -> &[String] {
        &self.capabilities
    }

    /// Whether the named capability was reported (case-insensitive).
    pub fn has_capability(&self, name: &str) -> bool {
        has_capability(&self.capabilities, name)
    }

    /// Path of the currently selected mailbox, if any.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// LIST "" "*" mapped to folder entries (flags verbatim).
    pub async fn list_folders(&mut self) -> Result<Vec<ListEntry>> {
        with_deadline!(self, "LIST", LIST_TIMEOUT, |session| {
            let mut stream = Box::pin(session.list(Some(""), Some("*")).await?);
            let mut entries = Vec::new();
            while let Some(item) = stream.next().await {
                let name = item?;
                let flags: Vec<String> = name
                    .attributes()
                    .iter()
                    .map(name_attribute_to_string)
                    .filter(|f| !f.is_empty())
                    .collect();
                entries.push(ListEntry {
                    path: name.name().to_string(),
                    delimiter: name.delimiter().map(str::to_string),
                    flags,
                });
            }
            Ok(entries)
        })
        .await
    }

    /// STATUS with the given items, for example UIDNEXT UIDVALIDITY
    /// MESSAGES HIGHESTMODSEQ.
    pub async fn status(&mut self, path: &str, items: &[&str]) -> Result<StatusInfo> {
        let joined = items.join(" ");
        let query = format!("({})", joined);
        with_deadline!(self, "STATUS", STATUS_TIMEOUT, |session| {
            let mailbox = session.status(path, query.as_str()).await?;
            Ok(StatusInfo {
                uidvalidity: mailbox.uid_validity.map(u64::from).unwrap_or(0),
                uidnext: mailbox.uid_next.unwrap_or(0),
                messages: mailbox.exists,
                highest_modseq: mailbox.highest_modseq,
            })
        })
        .await
    }

    /// SELECT (or EXAMINE when read_only). When condstore is available the
    /// (CONDSTORE) select form is used so highest_modseq is populated.
    /// QRESYNC parameters cannot be expressed with async-imap 0.10:
    /// qresync_applied is always false and needs_rescan mirrors whether
    /// the caller asked for QRESYNC resume.
    pub async fn select(
        &mut self,
        path: &str,
        read_only: bool,
        qresync: Option<QresyncParams>,
    ) -> Result<SelectInfo> {
        let condstore = self.has_capability("CONDSTORE") || self.has_capability("QRESYNC");
        let info = with_deadline!(self, "SELECT", SELECT_TIMEOUT, |session| {
            let mailbox = if read_only {
                session.examine(path).await?
            } else if condstore {
                session.select_condstore(path).await?
            } else {
                session.select(path).await?
            };
            Ok(SelectInfo {
                uidvalidity: mailbox.uid_validity.map(u64::from).unwrap_or(0),
                uidnext: mailbox.uid_next.unwrap_or(0),
                exists: mailbox.exists,
                highest_modseq: mailbox.highest_modseq,
                flags: mailbox.flags.iter().map(flag_to_string).collect(),
                permanent_flags: mailbox.permanent_flags.iter().map(flag_to_string).collect(),
                read_only,
                qresync_applied: false,
                needs_rescan: qresync.is_some(),
                changed: Vec::new(),
                vanished: Vec::new(),
            })
        })
        .await?;
        self.selected = Some(path.to_string());
        Ok(info)
    }

    /// Creates a mailbox (test fixtures / label creation).
    pub async fn create_mailbox(&mut self, name: &str) -> Result<()> {
        with_deadline!(self, "CREATE", CREATE_TIMEOUT, |session| {
            session.create(name).await?;
            Ok(())
        })
        .await
    }

    /// UID SEARCH with a raw criteria string (see search::translate_search).
    pub async fn uid_search(&mut self, criteria: &str) -> Result<Vec<u32>> {
        let mut uids = with_deadline!(self, "UID SEARCH", SEARCH_TIMEOUT, |session| {
            let uids: Vec<u32> = session.uid_search(criteria).await?.into_iter().collect();
            Ok(uids)
        })
        .await?;
        uids.sort_unstable();
        Ok(uids)
    }

    /// UID FETCH of header blocks (+ flags/date/size/modseq) for the given
    /// UIDs. Falls back to BODY.PEEK[HEADER] for any message whose
    /// HEADER.FIELDS block came back empty.
    pub async fn uid_fetch_headers(
        &mut self,
        uids: &[u32],
        items: &FetchItems,
    ) -> Result<Vec<FetchedMessage>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = to_sequence_set(uids);
        let fields = items.header_fields.join(" ");
        let modseq_item = if items.include_modseq { " MODSEQ" } else { "" };
        let query = format!(
            "(UID FLAGS INTERNALDATE RFC822.SIZE{} BODY.PEEK[HEADER.FIELDS ({})])",
            modseq_item, fields
        );
        let mut fetched = self.fetch_uids(&set, &query).await?;
        let missing: Vec<u32> = fetched
            .iter()
            .filter(|m| m.header_block.is_empty())
            .map(|m| m.uid)
            .filter(|uid| *uid > 0)
            .collect();
        if !missing.is_empty() {
            let fallback_query = format!(
                "(UID FLAGS INTERNALDATE RFC822.SIZE{} BODY.PEEK[HEADER])",
                modseq_item
            );
            let fallback = self
                .fetch_uids(&to_sequence_set(&missing), &fallback_query)
                .await?;
            for replacement in fallback {
                if let Some(slot) = fetched.iter_mut().find(|m| m.uid == replacement.uid) {
                    if !replacement.header_block.is_empty() {
                        slot.header_block = replacement.header_block;
                    }
                }
            }
        }
        Ok(fetched)
    }

    /// UID FETCH of full messages (BODY.PEEK[]), returned in FetchedMessage.body.
    pub async fn uid_fetch_raw(&mut self, uids: &[u32]) -> Result<Vec<FetchedMessage>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = to_sequence_set(uids);
        self.fetch_uids(&set, "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[])")
            .await
    }

    async fn fetch_uids(&mut self, set: &str, query: &str) -> Result<Vec<FetchedMessage>> {
        with_deadline!(self, "UID FETCH", FETCH_TIMEOUT, |session| {
            let mut stream = session.uid_fetch(set, query).await?;
            let mut out = Vec::new();
            while let Some(item) = stream.next().await {
                let fetch = item?;
                let header_block = fetch.header().map(<[u8]>::to_vec).unwrap_or_default();
                let body = fetch.body().map(<[u8]>::to_vec);
                out.push(FetchedMessage {
                    uid: fetch.uid.unwrap_or(0),
                    flags: fetch.flags().map(|f| flag_to_string(&f)).collect(),
                    internal_date: fetch.internal_date().map(|d| d.to_rfc3339()),
                    size: fetch.size.map(u64::from),
                    modseq: fetch.modseq,
                    header_block,
                    body,
                });
            }
            Ok(out)
        })
        .await
    }

    /// UID STORE with +FLAGS/-FLAGS/FLAGS (.SILENT). Returns the updated
    /// flag state the server echoed back (header blocks empty).
    pub async fn uid_store(
        &mut self,
        uids: &[u32],
        mode: StoreMode,
        flags: &[String],
    ) -> Result<Vec<FetchedMessage>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let query = store_query(mode, flags, None);
        self.store_uids(&to_sequence_set(uids), &query).await
    }

    /// UID STORE guarded by UNCHANGEDSINCE (CONDSTORE): the change applies
    /// only when the message modseq is still older than unchanged_since.
    pub async fn uid_store_modseq(
        &mut self,
        uids: &[u32],
        mode: StoreMode,
        flags: &[String],
        unchanged_since: u64,
    ) -> Result<Vec<FetchedMessage>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let query = store_query(mode, flags, Some(unchanged_since));
        self.store_uids(&to_sequence_set(uids), &query).await
    }

    async fn store_uids(&mut self, set: &str, query: &str) -> Result<Vec<FetchedMessage>> {
        with_deadline!(self, "UID STORE", STORE_TIMEOUT, |session| {
            let mut stream = Box::pin(session.uid_store(set, query).await?);
            let mut out = Vec::new();
            while let Some(item) = stream.next().await {
                let fetch = item?;
                out.push(FetchedMessage {
                    uid: fetch.uid.unwrap_or(0),
                    flags: fetch.flags().map(|f| flag_to_string(&f)).collect(),
                    internal_date: None,
                    size: fetch.size.map(u64::from),
                    modseq: fetch.modseq,
                    header_block: Vec::new(),
                    body: None,
                });
            }
            Ok(out)
        })
        .await
    }

    /// APPEND a raw RFC 5322 message. The APPENDUID code is not surfaced
    /// by async-imap, so the returned ids are always None (see AppendInfo).
    pub async fn append(
        &mut self,
        mailbox: &str,
        flags: &[String],
        internal_date: Option<DateTime<Utc>>,
        raw: &[u8],
    ) -> Result<AppendInfo> {
        let flags_arg = if flags.is_empty() {
            None
        } else {
            Some(format!("({})", flags.join(" ")))
        };
        let date_arg = internal_date.map(|dt| format!("\"{}\"", dt.format("%d-%b-%Y %H:%M:%S %z")));
        with_deadline!(self, "APPEND", APPEND_TIMEOUT, |session| {
            session
                .append(mailbox, flags_arg.as_deref(), date_arg.as_deref(), raw)
                .await?;
            Ok(AppendInfo {
                uid_validity: None,
                uid: None,
            })
        })
        .await
    }

    /// UID EXPUNGE the given UIDs (requires UIDPLUS).
    pub async fn uid_expunge(&mut self, uids: &[u32]) -> Result<Vec<u32>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set = to_sequence_set(uids);
        with_deadline!(self, "UID EXPUNGE", EXPUNGE_TIMEOUT, |session| {
            let mut stream = Box::pin(session.uid_expunge(set.as_str()).await?);
            let mut out = Vec::new();
            while let Some(item) = stream.next().await {
                out.push(item?);
            }
            Ok(out)
        })
        .await
    }

    /// Check before copying or marking anything deleted. Plain EXPUNGE
    /// could permanently remove unrelated messages marked by another client.
    pub fn require_uid_expunge(&self) -> Result<()> {
        if self.has_capability("UIDPLUS") || self.has_capability("IMAP4REV2") {
            Ok(())
        } else {
            Err(ProtocolError::Connection(
                "Server does not support targeted deletion (UIDPLUS)".into(),
            ))
        }
    }

    /// Moves messages to another mailbox: UID MOVE when the server
    /// advertises it, otherwise COPY + STORE \Deleted + EXPUNGE (the
    /// RFC 6851 equivalence sequence). Each message ends up in at
    /// least one mailbox even on partial failure.
    pub async fn uid_move(&mut self, uids: &[u32], mailbox: &str) -> Result<()> {
        if uids.is_empty() {
            return Ok(());
        }
        let set = to_sequence_set(uids);
        if self.has_capability("MOVE") {
            with_deadline!(self, "UID MOVE", MOVE_TIMEOUT, |session| {
                session.uid_mv(set.as_str(), mailbox).await?;
                Ok(())
            })
            .await?;
            return Ok(());
        }
        self.require_uid_expunge()?;
        with_deadline!(self, "UID COPY", MOVE_TIMEOUT, |session| {
            session.uid_copy(set.as_str(), mailbox).await?;
            Ok(())
        })
        .await?;
        self.uid_store(uids, StoreMode::Add, &["\\Deleted".to_string()])
            .await?;
        self.uid_expunge(uids).await?;
        Ok(())
    }

    /// Waits up to duration for a change notification on the selected
    /// mailbox (IDLE + DONE). Requires a selected mailbox. When the wait
    /// ends (change or timeout) the session is restored for reuse; on
    /// disconnect the session is dropped and the caller must reconnect
    /// (the sync layer's job, per IMAP_PORT_SPEC).
    pub async fn idle(&mut self, duration: Duration) -> IdleOutcome {
        if self.selected.is_none() {
            return IdleOutcome::Unsupported;
        }
        if !self.has_capability("IDLE") {
            return IdleOutcome::Unsupported;
        }
        let Some(session) = self.session.take() else {
            return IdleOutcome::Disconnected;
        };
        let mut handle = session.idle();
        if !matches!(
            tokio::time::timeout(IDLE_HANDSHAKE_TIMEOUT, handle.init()).await,
            Ok(Ok(()))
        ) {
            return IdleOutcome::Disconnected;
        }
        let (future, _stop) = handle.wait_with_timeout(duration);
        let wait_limit = duration.saturating_add(IDLE_HANDSHAKE_TIMEOUT);
        let outcome = match tokio::time::timeout(wait_limit, future).await {
            Ok(Ok(async_imap::extensions::idle::IdleResponse::NewData(data))) => {
                classify_idle_data(data.parsed())
            }
            Ok(Ok(async_imap::extensions::idle::IdleResponse::Timeout))
            | Ok(Ok(async_imap::extensions::idle::IdleResponse::ManualInterrupt)) => {
                IdleOutcome::Timeout
            }
            _ => return IdleOutcome::Disconnected,
        };
        match tokio::time::timeout(IDLE_HANDSHAKE_TIMEOUT, handle.done()).await {
            Ok(Ok(restored)) => {
                self.session = Some(restored);
                outcome
            }
            _ => IdleOutcome::Disconnected,
        }
    }

    /// True while the underlying session is alive.
    pub fn is_connected(&self) -> bool {
        self.session.is_some()
    }

    /// LOGOUT and drop the session.
    pub async fn logout(&mut self) -> Result<()> {
        if let Some(mut session) = self.session.take() {
            match tokio::time::timeout(LOGOUT_TIMEOUT, session.logout()).await {
                Ok(result) => result?,
                Err(_) => {
                    return Err(ProtocolError::Connection(format!(
                        "IMAP LOGOUT timed out after {LOGOUT_TIMEOUT:?}"
                    )));
                }
            }
        }
        Ok(())
    }
}

fn map_auth_error(err: async_imap::error::Error) -> ProtocolError {
    match err {
        async_imap::error::Error::No(msg) | async_imap::error::Error::Bad(msg) => {
            ProtocolError::Auth(msg)
        }
        async_imap::error::Error::Io(io) => ProtocolError::Connection(io.to_string()),
        other => ProtocolError::Auth(other.to_string()),
    }
}

fn store_query(mode: StoreMode, flags: &[String], unchanged_since: Option<u64>) -> String {
    let verb = match mode {
        StoreMode::Add => "+FLAGS.SILENT",
        StoreMode::Remove => "-FLAGS.SILENT",
        StoreMode::Set => "FLAGS.SILENT",
    };
    let flag_list = flags.join(" ");
    match unchanged_since {
        Some(modseq) => format!("(UNCHANGEDSINCE {}) {} ({})", modseq, verb, flag_list),
        None => format!("{} ({})", verb, flag_list),
    }
}

/// Compresses UIDs into an IMAP sequence set ("1:3,7"). Port of upstream
/// toSequenceSet (parser.ts): dedupe, drop non-positive, sort, collapse
/// contiguous runs into ranges.
pub fn to_sequence_set(uids: &[u32]) -> String {
    let mut sorted: Vec<u32> = uids.iter().copied().filter(|n| *n > 0).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < sorted.len() {
        let mut j = i;
        while j + 1 < sorted.len() && sorted[j + 1] == sorted[j] + 1 {
            j += 1;
        }
        if i == j {
            parts.push(format!("{}", sorted[i]));
        } else {
            parts.push(format!("{}:{}", sorted[i], sorted[j]));
        }
        i = j + 1;
    }
    parts.join(",")
}

/// Expands a UID set like "1:3,7,9:10" into numbers. "*" is not allowed
/// (port of upstream expandSequenceSet).
pub fn expand_sequence_set(set: &str) -> Vec<u32> {
    expand_sequence_set_capped(set, 1_000_000)
}

/// expand_sequence_set with an explicit cap (defensive vs hostile servers).
pub fn expand_sequence_set_capped(set: &str, max: usize) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for part in set.split(',') {
        if part.is_empty() {
            continue;
        }
        let mut pieces = part.split(':');
        let start: u32 = match pieces.next().and_then(|p| p.parse().ok()) {
            Some(value) => value,
            None => continue,
        };
        let end: u32 = match pieces.next() {
            Some(text) => match text.parse().ok() {
                Some(value) => value,
                None => continue,
            },
            None => start,
        };
        let (lo, hi) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let mut n = lo;
        while n <= hi && out.len() < max {
            out.push(n);
            n = n.saturating_add(1);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn greeting_before_xoauth2_continuation() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut sock = BufReader::new(sock);
            sock.write_all(b"* OK ready\r\n").await.unwrap();
            let mut line = String::new();
            sock.read_line(&mut line).await.unwrap();
            assert!(line.contains("AUTHENTICATE XOAUTH2"));
            let tag = line.split_whitespace().next().unwrap().to_owned();
            sock.write_all(b"+ \r\n").await.unwrap();
            line.clear();
            sock.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim(), "dXNlcj1hQGIuYwFhdXRoPUJlYXJlciBmaXh0dXJlAQE=");
            sock.write_all(format!("{tag} NO denied\r\n").as_bytes())
                .await
                .unwrap();
        });
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            ImapConnection::connect(
                "127.0.0.1",
                port,
                TlsMode::PlainAllowedForTests,
                "a@b.c",
                &AuthSecret::OAuth2("fixture".into()),
            ),
        )
        .await
        .unwrap();
        assert!(result.is_err());
        server.await.unwrap();
    }

    #[test]
    fn sequence_set_round_trip() {
        assert_eq!(to_sequence_set(&[5, 1, 2, 3, 9, 10, 2]), "1:3,5,9:10");
        assert_eq!(expand_sequence_set("1:3,5,9:10"), vec![1, 2, 3, 5, 9, 10]);
        assert_eq!(to_sequence_set(&[]), "");
        assert_eq!(to_sequence_set(&[0, 4]), "4");
        assert!(expand_sequence_set("").is_empty());
        assert!(expand_sequence_set("*:5").is_empty());
    }

    #[test]
    fn store_query_shapes() {
        assert_eq!(
            store_query(StoreMode::Add, &["\\Seen".to_string()], None),
            "+FLAGS.SILENT (\\Seen)"
        );
        assert_eq!(
            store_query(
                StoreMode::Remove,
                &["\\Seen".to_string(), "Emayl_x".to_string()],
                Some(42)
            ),
            "(UNCHANGEDSINCE 42) -FLAGS.SILENT (\\Seen Emayl_x)"
        );
    }

    #[test]
    fn auth_secret_debug_is_redacted() {
        let rendered = format!("{:?}", AuthSecret::Password("hunter2".to_string()));
        assert!(!rendered.contains("hunter2"));
        assert!(rendered.contains("redacted"));
    }

    #[tokio::test]
    async fn status_timeout_returns_connection_error_and_drops_session() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut sock = BufReader::new(sock);
            sock.write_all(b"* OK ready\r\n").await.unwrap();
            let mut line = String::new();
            sock.read_line(&mut line).await.unwrap();
            let tag = line.split_whitespace().next().unwrap().to_owned();
            sock.write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes())
                .await
                .unwrap();
            line.clear();
            sock.read_line(&mut line).await.unwrap();
            assert!(line.to_ascii_uppercase().contains("CAPABILITY"));
            let tag = line.split_whitespace().next().unwrap().to_owned();
            sock.write_all(
                format!("* CAPABILITY IMAP4rev1\r\n{tag} OK CAPABILITY completed\r\n").as_bytes(),
            )
            .await
            .unwrap();
            line.clear();
            sock.read_line(&mut line).await.unwrap();
            assert!(line.to_ascii_uppercase().contains("STATUS"));
            // Hold the socket open without answering STATUS: only the
            // client-side deadline can end the read.
            tokio::time::sleep(Duration::from_secs(2)).await;
            let _ = sock;
        });
        let mut conn = ImapConnection::connect(
            "127.0.0.1",
            port,
            TlsMode::PlainAllowedForTests,
            "alice@test.emayl",
            &AuthSecret::Password("pw".into()),
        )
        .await
        .expect("connect");
        let err = conn
            .status("INBOX", &["UIDNEXT"])
            .await
            .expect_err("status must time out");
        assert!(
            matches!(err, ProtocolError::Timeout(ref message) if message.contains("timed out")),
            "err: {err:?}"
        );
        assert!(!conn.is_connected(), "timed out session is dropped");
        server.abort();
    }

    #[test]
    fn idle_wake_classification_surfaces_expunge() {
        use async_imap::imap_proto::{MailboxDatum, Response};
        assert_eq!(
            classify_idle_data(&Response::Expunge(3)),
            IdleOutcome::Expunged
        );
        assert_eq!(
            classify_idle_data(&Response::Vanished {
                earlier: false,
                uids: vec![],
            }),
            IdleOutcome::Expunged
        );
        assert_eq!(
            classify_idle_data(&Response::MailboxData(MailboxDatum::Exists(5))),
            IdleOutcome::Changed
        );
    }
}
