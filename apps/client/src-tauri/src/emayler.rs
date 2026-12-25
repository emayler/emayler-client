//! Native public client. Only mail data crosses the webview boundary.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use mail_sync::oauth::Tokens;
use reqwest::{Client, Url};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

use tauri::{Emitter, Manager};
use tauri_plugin_opener::OpenerExt;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::Mutex,
    time::timeout,
};
const API: &str = "https://api.emayler.com/v1";
const CALLBACK: &str = "http://127.0.0.1:17322/oauth/callback";
const LOGIN: &str = "Sign in to Emayler again.";
const NETWORK: &str = "Could not reach Emayler. Check your connection and try again.";
const CANCELLED: &str = "Sign-in was cancelled because the mailbox was removed.";
/// Overall caps while the sign-in lock is held, so a hung keychain or network
/// call can't block every later sign-in.
const DROPPED_BUDGET: Duration = Duration::from_secs(60);
#[cfg(not(test))]
const BACKGROUND_BUDGET: Duration = Duration::from_secs(180);
#[cfg(test)]
const BACKGROUND_BUDGET: Duration = Duration::from_millis(200);
const STORE: &str = "Could not access Emayler sign-in in the credential vault.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Config {
    client_id: String,
    /// What the server lets this app ask for on top, once it offers it.
    #[serde(default)]
    optional_scopes: Vec<String>,
}
#[derive(Deserialize)]
pub(crate) struct MailConfig {
    pub(crate) mailboxes: Vec<Mailbox>,
}
#[derive(Deserialize)]
pub(crate) struct Mailbox {
    pub(crate) address: String,
    pub(crate) display_name: Option<String>,
}

impl MailConfig {
    fn name_for(&self, address: &str) -> Option<&str> {
        self.mailboxes
            .iter()
            .find(|m| m.address.trim().eq_ignore_ascii_case(address))?
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty() && !n.chars().any(char::is_control))
    }
}

/// What a successful sign-in did to the accounts that were already connected.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoginOutcome {
    pub id: String,
    /// Existing Emayler accounts the new consent no longer covers. They are
    /// already marked `auth_failed`; the UI names them and offers Reconnect.
    pub disconnected: Vec<Disconnected>,
    /// Selected mailboxes still being connected in the background. The inbox
    /// is usable without them; `emayler:mailboxes` events report progress.
    pub pending: Vec<String>,
}
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Disconnected {
    pub address: String,
    pub account_id: String,
}
/// Whether an existing grant still reaches a mailbox.
pub(crate) enum Coverage {
    /// The grant's live mailbox list.
    Covers(Vec<String>),
    /// The server refused the grant outright.
    Revoked,
    /// Network or server trouble: say nothing rather than guess.
    Unknown,
}

/// Held for the whole sign-in, including the background saves, so a second
/// sign-in cannot rewrite the accounts a first one is still saving.
static SIGN_IN: std::sync::LazyLock<std::sync::Arc<Mutex<()>>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(Mutex::new(())));

/// Sign-in generations. A removal records the generation current at that
/// moment; background saves of that generation or older skip the address.
static LOGIN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static REMOVED: std::sync::Mutex<Option<std::collections::HashMap<String, u64>>> =
    std::sync::Mutex::new(None);
static REMOVED_ALL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
pub(crate) fn next_login_for_tests() -> u64 {
    next_login()
}
fn next_login() -> u64 {
    LOGIN_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}
/// Called by `connections.delete` (under the create lock) so a pending
/// background save cannot bring the removed mailbox back.
pub(crate) fn note_removed(address: &str) {
    let now = LOGIN_GEN.load(std::sync::atomic::Ordering::SeqCst);
    REMOVED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default)
        .insert(address.trim().to_lowercase(), now);
}
/// No account is left: every sign-in started so far is abandoned.
pub(crate) fn note_all_removed() {
    REMOVED_ALL.fetch_max(
        LOGIN_GEN.load(std::sync::atomic::Ordering::SeqCst),
        std::sync::atomic::Ordering::SeqCst,
    );
}
pub(crate) fn is_cancelled(address: &str, login: u64) -> bool {
    if REMOVED_ALL.load(std::sync::atomic::Ordering::SeqCst) >= login {
        return true;
    }
    REMOVED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&address.trim().to_lowercase()))
        .is_some_and(|removed| *removed >= login)
}

/// Results of background mailbox saves, kept until the webview reads them so
/// a result is never lost to an event that fired before a listener existed.
#[derive(Default)]
struct Background {
    pending: usize,
    results: Vec<serde_json::Value>,
}
static BACKGROUND: std::sync::Mutex<Background> = std::sync::Mutex::new(Background {
    pending: 0,
    results: Vec::new(),
});
fn background() -> std::sync::MutexGuard<'static, Background> {
    BACKGROUND.lock().unwrap_or_else(|e| e.into_inner())
}
/// One running background save. Dropping it (even by a panic) ends it, so the
/// webview's pending count always reaches zero.
struct BackgroundJob(Option<serde_json::Value>);
impl BackgroundJob {
    fn begin() -> Self {
        background().pending += 1;
        Self(None)
    }
}
impl Drop for BackgroundJob {
    fn drop(&mut self) {
        let mut b = background();
        b.pending = b.pending.saturating_sub(1);
        if let Some(result) = self.0.take() {
            b.results.push(result);
        }
    }
}
/// Pending background saves and the results finished since the last call.
#[tauri::command]
pub fn emayler_background_status() -> serde_json::Value {
    let mut b = background();
    serde_json::json!({ "pending": b.pending, "results": std::mem::take(&mut b.results) })
}
fn client() -> Result<Client> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|_| NETWORK)
}
fn random() -> Result<String> {
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| LOGIN)?;
    Ok(B64.encode(bytes))
}
fn callback(request: &str, state: &str) -> Option<Result<String>> {
    let mut lines = request.lines();
    let mut parts = lines.next()?.split_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1:17322{}", parts.next()?)).ok()?;
    if url.as_str().split('?').next() != Some(CALLBACK)
        || !lines.any(|l| l.eq_ignore_ascii_case("Host: 127.0.0.1:17322"))
    {
        return None;
    }
    let values = |name: &str| {
        url.query_pairs()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .collect::<Vec<_>>()
    };
    if values("state") != [state] {
        return None;
    }
    let codes = values("code");
    Some(
        if !values("error").is_empty() || codes.len() != 1 || codes[0].is_empty() {
            Err("Emayler sign-in was cancelled.")
        } else {
            Ok(codes[0].clone())
        },
    )
}
async fn listen(listener: TcpListener, state: &str) -> Result<String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|_| LOGIN)?;
        let mut request = String::new();
        let read = async {
            let mut reader = BufReader::new((&mut stream).take(16384));
            while reader.read_line(&mut request).await? > 0 {
                if request.ends_with("\r\n\r\n") {
                    return Ok::<_, std::io::Error>(true);
                }
            }
            Ok(false)
        };
        if !matches!(timeout(Duration::from_secs(3), read).await, Ok(Ok(true))) {
            continue;
        }
        let outcome = callback(&request, state);
        let response = if outcome.is_some() {
            "200 OK\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!doctype html><meta name=viewport content='width=device-width,initial-scale=1'><title>Return to OpenMayl</title><script>history.replaceState(null,'','/oauth/callback')</script><style>body{margin:0;background:#101112;color:#fafafa;font:17px system-ui;display:grid;min-height:100vh;place-items:center}main{padding:32px}h1{font-size:clamp(32px,6vw,56px);letter-spacing:-.05em;margin:36px 0 10px}p{color:#b7bbbb;line-height:1.6}</style><main><strong>OpenMayl</strong><h1>Return to OpenMayl</h1><p>Check the app to finish signing in. You can close this tab.</p></main>"
        } else {
            "400 Bad Request\r\nConnection: close\r\n\r\n"
        };
        let _ = stream
            .write_all(format!("HTTP/1.1 {response}").as_bytes())
            .await;
        if let Some(result) = outcome {
            return result;
        }
    }
}
async fn exchange(config: &Config, params: &[(&str, &str)]) -> Result<Tokens> {
    let mut form = params.to_vec();
    form.push(("client_id", &config.client_id));
    let response = client()?
        .post(format!("{API}/oauth/token"))
        .form(&form)
        .send()
        .await
        .map_err(|_| NETWORK)?;
    if !response.status().is_success() {
        return Err(if response.status().is_server_error() {
            NETWORK
        } else {
            LOGIN
        });
    }
    let t: Tokens = response.json().await.map_err(|_| LOGIN)?;
    if t.refresh_token.is_empty() || t.access_token.is_empty() || t.expires_in == 0 {
        return Err(LOGIN);
    }
    Ok(t)
}
/// Whether Emayler serves this part to the app yet: "mail:dav", "mail:settings" or "mail:dryve".
#[tauri::command]
pub async fn emayler_offers(scope: String) -> Result<bool> {
    let config: Config = client()?
        .get(format!("{API}/emayl/oauth"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| NETWORK)?
        .json()
        .await
        .map_err(|_| NETWORK)?;
    Ok(config.optional_scopes.contains(&scope))
}
#[tauri::command]
pub async fn emayler_login(
    app: tauri::AppHandle,
    engine: tauri::State<'_, crate::ipc::AppState>,
    expected: Option<String>,
    progress: tauri::ipc::Channel<String>,
) -> Result<LoginOutcome> {
    let guard = SIGN_IN.clone().try_lock_owned().map_err(|_| {
        if background().pending > 0 {
            "Still connecting your other mailboxes. Try again in a moment."
        } else {
            "Finish sign-in in your browser."
        }
    })?;
    // Minted before any browser/network wait so a wipe or delete that happens
    // while sign-in is pending cancels it.
    let login = next_login();
    let config: Config = client()?
        .get(format!("{API}/emayl/oauth"))
        .send()
        .await
        .map_err(|_| NETWORK)?
        .error_for_status()
        .map_err(|_| "Native sign-in is not enabled on Emayler yet.")?
        .json()
        .await
        .map_err(|_| LOGIN)?;
    let listener = TcpListener::bind("127.0.0.1:17322")
        .await
        .map_err(|_| "Sign-in port 17322 is busy.")?;
    let state = random()?;
    let verifier = random()?;
    let challenge = B64.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
    let mut url = Url::parse("https://app.emayler.com/oauth/authorize").map_err(|_| LOGIN)?;
    let mut scope = "mail:config mail:imap mail:smtp mail:aliases".to_owned();
    // Asking for one an older server does not know would refuse the whole sign-in.
    for optional in ["mail:dav", "mail:settings", "mail:dryve"] {
        if config.optional_scopes.iter().any(|s| s == optional) {
            scope.push(' ');
            scope.push_str(optional);
        }
    }
    url.query_pairs_mut().extend_pairs([
        ("client_id", config.client_id.as_str()),
        ("scope", scope.as_str()),
        ("response_type", "code"),
        ("redirect_uri", CALLBACK),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    app.opener()
        .open_url(url.to_string(), None::<&str>)
        .map_err(|_| "Could not open your browser.")?;
    let _ = progress.send("Complete sign-in in your browser.".into());
    let code = timeout(Duration::from_secs(180), listen(listener, &state))
        .await
        .map_err(|_| "Sign-in timed out.")??;

    let _ = progress.send("Verifying your sign-in…".into());
    let tokens = exchange(
        &config,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", CALLBACK),
            ("code_verifier", &verifier),
        ],
    )
    .await?;
    let selected = mail_config(&tokens.access_token).await?;
    let mut addresses = Vec::new();
    for m in &selected.mailboxes {
        let email = m.address.trim().to_lowercase();
        if !email.contains('@') || email.chars().any(char::is_control) {
            return Err(LOGIN);
        }
        if !addresses.contains(&email) {
            addresses.push(email)
        }
    }
    if addresses.is_empty() {
        return Err("Choose a mailbox in your browser.");
    }
    let expected_none = expected.is_none();
    if let Some(addr) = expected {
        let i = addresses
            .iter()
            .position(|e| e.eq_ignore_ascii_case(&addr))
            .ok_or("Choose the original mailbox to reconnect it.")?;
        addresses.swap(0, i);
    }
    let started = std::time::Instant::now();
    let auth = mail_protocol::imap::AuthSecret::OAuth2(tokens.access_token.clone());
    let probe_mailbox = move |address: String| {
        let auth = auth.clone();
        async move { connect_probe(&address, &auth).await }
    };
    // Only the first mailbox gates the inbox. The others are probed at once
    // in the background while it is saved; each is saved only if it connects.
    let rest: Vec<String> = addresses[1..].to_vec();
    let rest_probes = tokio::spawn({
        let rest = rest.clone();
        let probe = probe_mailbox.clone();
        async move { probe_all(&rest, &probe).await }
    });
    let _ = progress.send("Connecting your mailbox…".into());
    // Coverage of existing accounts is read-only and must finish before any
    // account is rewritten, so it overlaps the first probe instead of
    // following the grant registration.
    let (first, dropped) = tokio::join!(
        probe_mailbox(addresses[0].clone()),
        // Sequential network checks per stale grant. The budget is checked
        // between grants, never by dropping a probe: cancelling one mid token
        // refresh could lose a rotated refresh token. A grant not reached in
        // time is treated as unknown, so nothing is marked dropped for it.
        find_dropped(&engine, &addresses, &probe_coverage, Some(tokio::time::Instant::now() + DROPPED_BUDGET))
    );
    if let Err(e) = first {
        rest_probes.abort();
        return Err(e);
    }
    tracing::debug!(elapsed_ms = started.elapsed().as_millis() as u64, mailboxes = addresses.len(), "emayler login: first mailbox probed");
    let _ = progress.send("Saving accounts and starting sync…".into());
    let grant = mail_sync::oauth::register(random()?, config.client_id, addresses.clone(), tokens)
        .await
        .map_err(|_| STORE)?;
    let (outcome, rest) = match adopt_first(&engine, grant.clone(), &addresses, &selected, dropped, expected_none, login).await {
        Ok(done) => done,
        Err(e) => {
            rest_probes.abort();
            return Err(e);
        }
    };
    tracing::debug!(elapsed_ms = started.elapsed().as_millis() as u64, pending = rest.len(), "emayler login: first account ready");
    let dropped_ids: Vec<String> = outcome.disconnected.iter().map(|d| d.account_id.clone()).collect();
    let handle = app.clone();
    let mut job = BackgroundJob::begin();
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        let engine = handle.state::<crate::ipc::AppState>();
        let total = rest.len();
        let done = run_background(&engine, &grant, &rest, rest_probes, &selected, &dropped_ids, login, BACKGROUND_BUDGET).await;
        tracing::debug!(elapsed_ms = started.elapsed().as_millis() as u64, saved = done.saved, failed = done.failed.len(), "emayler login: background mailboxes finished");
        let result = serde_json::json!({ "total": total, "saved": done.saved, "failed": done.failed });
        job.0 = Some(result.clone());
        drop(job);
        let _ = handle.emit("emayler:mailboxes", result);
    });
    Ok(outcome)
}

async fn connect_probe(address: &str, auth: &mail_protocol::imap::AuthSecret) -> Result<()> {
    timeout(
        Duration::from_secs(20),
        mail_protocol::imap::ImapConnection::connect(
            "imap.emayler.com",
            993,
            mail_protocol::imap::TlsMode::Tls,
            address,
            auth,
        ),
    )
    .await
    .map_err(|_| "The IMAP server timed out while opening your mailbox. Try again.")?
    .map_err(|_| "Emayler could not open the selected mailbox. Check access and try again.")?;
    Ok(())
}

/// Probes every address concurrently, results in address order.
pub(crate) async fn probe_all<P, F>(addresses: &[String], probe: &P) -> Vec<Result<()>>
where
    P: Fn(String) -> F,
    F: std::future::Future<Output = Result<()>>,
{
    futures::future::join_all(addresses.iter().cloned().map(probe)).await
}

/// Moves the first covered mailbox onto the new local grant and makes it the
/// default, so the inbox can open. The remaining addresses are returned for
/// `finish_rest`. Existing accounts the consent does not cover (`dropped`)
/// are marked `auth_failed` straight away and reported.
pub(crate) async fn adopt_first(
    engine: &crate::ipc::AppState,
    grant: mail_security::secrets::Secret,
    addresses: &[String],
    selected: &MailConfig,
    dropped: Vec<Disconnected>,
    make_default: bool,
    login: u64,
) -> Result<(LoginOutcome, Vec<String>)> {
    let Some(address) = addresses.first() else {
        return Err(LOGIN);
    };
    // The mailbox may have been removed (or the app wiped) while the probes ran;
    // the same check runs again under the create lock inside the save.
    let cancelled = || is_cancelled(address, login);
    if cancelled() {
        release_all(&grant, addresses).await;
        return Err(CANCELLED);
    }
    let id = match crate::ipc::save_emayler(engine, address.clone(), selected.name_for(address), grant.clone(), Some(&cancelled)).await {
        Ok(id) => id,
        Err(e) => {
            tracing::warn!(error = ?e, "emayler login: saving the first mailbox failed");
            release_all(&grant, addresses).await;
            if cancelled() {
                return Err(CANCELLED);
            }
            return Err("Could not save the selected mailbox. Check vault access and try again.");
        }
    };
    // Reconnecting a mailbox must not change which mailbox is the default.
    let has_default = engine
        .storage
        .list_accounts()
        .map(|a| a.iter().any(|a| a.is_default))
        .unwrap_or(false);
    if make_default || !has_default {
        // The account is saved and working either way: a failure here only
        // leaves the previous default in place.
        if let Err(e) = engine.storage.set_default_account(&id) {
            tracing::warn!(error = ?e, "emayler login: could not make the new mailbox the default");
        }
    }
    for d in &dropped {
        let _ = engine.storage.set_account_status(&d.account_id, "auth_failed");
    }
    let rest = addresses[1..].to_vec();
    Ok((
        LoginOutcome {
            id,
            disconnected: dropped,
            pending: rest.clone(),
        },
        rest,
    ))
}

/// Probes' join plus `finish_rest` under one deadline. Only the read-only
/// probe wait is cut off; a save in progress is never dropped mid-way (that
/// could leave an account saved without a watcher or a grant share
/// unreleased). `finish_rest` checks the deadline between mailboxes and
/// reports the ones it did not reach as failed, releasing their grant share.
pub(crate) async fn run_background(
    engine: &crate::ipc::AppState,
    grant: &mail_security::secrets::Secret,
    rest: &[String],
    mut rest_probes: tokio::task::JoinHandle<Vec<Result<()>>>,
    selected: &MailConfig,
    dropped_ids: &[String],
    login: u64,
    budget: Duration,
) -> RestOutcome {
    let deadline = tokio::time::Instant::now() + budget;
    let probes = match tokio::time::timeout_at(deadline, &mut rest_probes).await {
        Ok(done) => done.unwrap_or_else(|_| vec![Err(LOGIN); rest.len()]),
        Err(_) => {
            tracing::warn!("emayler login: background mailbox probes timed out");
            rest_probes.abort();
            vec![Err(LOGIN); rest.len()]
        }
    };
    finish_rest(engine, grant, rest, probes, selected, dropped_ids, login, Some(deadline)).await
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct RestOutcome {
    pub(crate) saved: usize,
    /// Addresses that did not connect or could not be saved. Their share of
    /// the grant is released so nothing dangles.
    pub(crate) failed: Vec<String>,
}

/// Background half of sign-in: saves the other selected mailboxes whose probe
/// passed and retires the accounts the consent dropped. Saves take the global
/// create lock one at a time (`save_emayler`), so they are ordered, not
/// parallel; the slow part, the probes, already ran concurrently.
pub(crate) async fn finish_rest(
    engine: &crate::ipc::AppState,
    grant: &mail_security::secrets::Secret,
    rest: &[String],
    probes: Vec<Result<()>>,
    selected: &MailConfig,
    dropped_ids: &[String],
    login: u64,
    deadline: Option<tokio::time::Instant>,
) -> RestOutcome {
    let retire = futures::future::join_all(dropped_ids.iter().map(|id| {
        engine
            .sync
            .remove_account_bounded(id, Duration::from_secs(10))
    }));
    let save = async {
        let mut out = RestOutcome::default();
        for (address, probe) in rest.iter().zip(probes) {
            // Checked between mailboxes, never inside a save.
            let probe = match deadline {
                Some(d) if tokio::time::Instant::now() >= d => Err(LOGIN),
                _ => probe,
            };
            if is_cancelled(address, login) {
                // Removed while connecting: release its share, report nothing.
                release(grant, address).await;
                continue;
            }
            let saved = match probe {
                Ok(()) => {
                    let cancelled = || is_cancelled(address, login);
                    match crate::ipc::save_emayler(engine, address.clone(), selected.name_for(address), grant.clone(), Some(&cancelled)).await {
                        Ok(_) => true,
                        Err(e) => {
                            tracing::warn!(error = ?e, "emayler login: saving a background mailbox failed");
                            false
                        }
                    }
                }
                Err(_) => false,
            };
            if saved {
                out.saved += 1;
            } else if is_cancelled(address, login) {
                release(grant, address).await;
            } else {
                release(grant, address).await;
                out.failed.push(address.clone());
            }
        }
        out
    };
    let (_, out) = tokio::join!(retire, save);
    out
}

async fn release_all(grant: &mail_security::secrets::Secret, addresses: &[String]) {
    for address in addresses {
        release(grant, address).await;
    }
}

async fn release(grant: &mail_security::secrets::Secret, address: &str) {
    if let Err(e) = mail_sync::oauth::disconnect_retrying(grant, address).await {
        tracing::warn!(error = ?e, "emayler login: releasing a grant address failed");
    }
}

/// Moves every covered mailbox onto the new local grant (a fresh refresh token
/// family), updating existing accounts in place so their mail and settings
/// stay. All-foreground form used by the tests; sign-in itself runs
/// `adopt_first` and `finish_rest` so the inbox opens after the first mailbox.
#[cfg(test)]
pub(crate) async fn adopt<P, F>(
    engine: &crate::ipc::AppState,
    grant: mail_security::secrets::Secret,
    addresses: &[String],
    selected: &MailConfig,
    probe: &P,
) -> Result<LoginOutcome>
where
    P: Fn(mail_security::secrets::Secret, mail_storage::ImapSettings) -> F,
    F: std::future::Future<Output = Coverage>,
{
    // Probe before anything is rewritten: which old accounts lost access?
    let dropped = find_dropped(engine, addresses, probe, None).await;
    let (outcome, rest) = adopt_first(engine, grant.clone(), addresses, selected, dropped, true, u64::MAX).await?;
    let ids: Vec<String> = outcome.disconnected.iter().map(|d| d.account_id.clone()).collect();
    let probes = vec![Ok(()); rest.len()];
    let done = finish_rest(engine, &grant, &rest, probes, selected, &ids, u64::MAX, None).await;
    if !done.failed.is_empty() {
        return Err("Could not save all selected mailboxes. Check vault access and try again.");
    }
    Ok(LoginOutcome { pending: Vec::new(), ..outcome })
}

/// Existing Emayler accounts that are not in `addresses` and whose own grant
/// no longer reaches them. An account whose grant still lists it belongs to
/// another Emayler login and is left alone.
async fn find_dropped<P, F>(
    engine: &crate::ipc::AppState,
    addresses: &[String],
    probe: &P,
    deadline: Option<tokio::time::Instant>,
) -> Vec<Disconnected>
where
    P: Fn(mail_security::secrets::Secret, mail_storage::ImapSettings) -> F,
    F: std::future::Future<Output = Coverage>,
{
    let mut out = Vec::new();
    let mut by_grant: std::collections::HashMap<String, Option<Vec<String>>> = Default::default();
    let accounts = match engine.storage.list_accounts() {
        Ok(accounts) => accounts,
        Err(e) => {
            tracing::warn!(error = ?e, "emayler login: could not list accounts to check coverage");
            return out;
        }
    };
    for account in accounts {
        if account.status == "auth_failed"
            || addresses
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&account.email))
        {
            continue;
        }
        let Ok(Some(settings)) = engine.storage.get_imap_settings(&account.id) else {
            continue;
        };
        if settings.auth_method != "xoauth2"
            || settings.imap_host != "imap.emayler.com"
            || !settings.imap_username.eq_ignore_ascii_case(&account.email)
        {
            continue;
        }
        let Ok(Some(secret)) = engine.secrets.get(&account.id) else {
            continue;
        };
        let mail_security::secrets::Secret::OAuthRefresh { provider, token } = &secret else {
            continue;
        };
        if provider != "emayler-grant" {
            continue;
        }
        if !by_grant.contains_key(token) {
            let out_of_time = deadline.is_some_and(|d| tokio::time::Instant::now() >= d);
            let live = if out_of_time {
                None
            } else {
                match probe(secret.clone(), settings.clone()).await {
                    Coverage::Covers(list) => Some(list),
                    Coverage::Revoked => Some(Vec::new()),
                    Coverage::Unknown => None,
                }
            };
            by_grant.insert(token.clone(), live);
        }
        let Some(Some(live)) = by_grant.get(token) else {
            continue;
        };
        if !live.iter().any(|a| a.eq_ignore_ascii_case(&account.email)) {
            out.push(Disconnected {
                address: account.email.clone(),
                account_id: account.id.clone(),
            });
        }
    }
    out
}

async fn probe_coverage(
    secret: mail_security::secrets::Secret,
    settings: mail_storage::ImapSettings,
) -> Coverage {
    let access = match mail_sync::manager::secret_to_auth(&secret, &settings).await {
        Ok(mail_protocol::imap::AuthSecret::OAuth2(access)) => access,
        Err(mail_sync::engine::SyncError::Auth) => return Coverage::Revoked,
        _ => return Coverage::Unknown,
    };
    let Ok(client) = client() else {
        return Coverage::Unknown;
    };
    let Ok(response) = client
        .get(format!("{API}/oauth/mail-config"))
        .bearer_auth(access)
        .send()
        .await
    else {
        return Coverage::Unknown;
    };
    let status = response.status().as_u16();
    if matches!(status, 400 | 401 | 403) {
        return Coverage::Revoked;
    }
    if !response.status().is_success() {
        return Coverage::Unknown;
    }
    match response.json::<MailConfig>().await {
        Ok(config) => Coverage::Covers(
            config
                .mailboxes
                .iter()
                .map(|m| m.address.trim().to_lowercase())
                .collect(),
        ),
        Err(_) => Coverage::Unknown,
    }
}
async fn mail_config(access: &str) -> Result<MailConfig> {
    client()?
        .get(format!("{API}/oauth/mail-config"))
        .bearer_auth(access)
        .send()
        .await
        .map_err(|_| NETWORK)?
        .error_for_status()
        .map_err(|_| LOGIN)?
        .json()
        .await
        .map_err(|_| LOGIN)
}

#[tauri::command]
pub async fn emayler_sync_names(engine: tauri::State<'_, crate::ipc::AppState>) -> Result<bool> {
    let mut changed = false;
    let mut configs = std::collections::HashMap::new();
    for account in engine.storage.list_accounts().map_err(|_| STORE)? {
        if account.status != "active" {
            continue;
        }
        let Ok(Some(settings)) = engine.storage.get_imap_settings(&account.id) else {
            continue;
        };
        if settings.auth_method != "xoauth2"
            || !settings.imap_username.eq_ignore_ascii_case(&account.email)
        {
            continue;
        }
        let Ok(Some(secret)) = engine.secrets.get(&account.id) else {
            continue;
        };
        let mail_security::secrets::Secret::OAuthRefresh { token, .. } = &secret else {
            continue;
        };
        let Ok(mail_protocol::imap::AuthSecret::OAuth2(access)) =
            mail_sync::manager::secret_to_auth(&secret, &settings).await
        else {
            continue;
        };
        let config = match configs.entry(token.clone()) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(mail_config(&access).await.ok())
            }
        };
        if let Some(name) = config.as_ref().and_then(|c| c.name_for(&account.email)) {
            changed |= engine
                .storage
                .update_oauth_name(&account.id, &account.email, name)
                .map_err(|_| STORE)?;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_are_matched_by_mailbox() {
        let config: MailConfig = serde_json::from_str(
            r#"{"mailboxes":[
            {"address":"one@test","display_name":" First "},
            {"address":"two@test","display_name":"Second"},
            {"address":"old@test"},
            {"address":"blank@test","display_name":" "}
        ]}"#,
        )
        .unwrap();
        assert_eq!(config.name_for("TWO@test"), Some("Second"));
        assert_eq!(config.name_for("one@test"), Some("First"));
        for email in ["old@test", "blank@test", "other@test"] {
            assert_eq!(config.name_for(email), None);
        }
    }
    #[test]
    fn callback_binds_browser_attempt() {
        let request =
            "GET /oauth/callback?code=abc&state=test HTTP/1.1\r\nHost: 127.0.0.1:17322\r\n\r\n";
        assert_eq!(callback(request, "test"), Some(Ok("abc".into())));
        assert_eq!(callback(request, "other"), None);
        assert_eq!(
            callback(
                &request.replace("state=test", "state=test&state=test"),
                "test"
            ),
            None
        );
    }

    #[test]
    fn background_results_survive_until_read_and_pending_always_clears() {
        let before = emayler_background_status();
        drop(before);
        let mut job = BackgroundJob::begin();
        assert_eq!(emayler_background_status()["pending"], 1);
        job.0 = Some(serde_json::json!({"total": 2, "saved": 1, "failed": ["x@y"]}));
        drop(job);
        let status = emayler_background_status();
        assert_eq!(status["pending"], 0);
        assert_eq!(status["results"][0]["failed"][0], "x@y");
        assert_eq!(emayler_background_status()["results"].as_array().unwrap().len(), 0);
        // A job that dies without a result (panic) still stops being pending.
        drop(BackgroundJob::begin());
        assert_eq!(emayler_background_status()["pending"], 0);
    }

    #[tokio::test]
    async fn mailboxes_are_probed_concurrently_in_address_order() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let running = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let probe = |address: String| {
            let (running, peak) = (&running, &peak);
            async move {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(60)).await;
                running.fetch_sub(1, Ordering::SeqCst);
                if address.starts_with("bad") { Err("no") } else { Ok(()) }
            }
        };
        let addresses: Vec<String> = ["a@x", "bad@x", "c@x", "d@x"].map(String::from).to_vec();
        let started = std::time::Instant::now();
        let results = probe_all(&addresses, &probe).await;
        assert_eq!(results, vec![Ok(()), Err("no"), Ok(()), Ok(())]);
        assert_eq!(peak.load(Ordering::SeqCst), 4, "all probes overlap");
        assert!(started.elapsed() < Duration::from_millis(200), "not serial: {:?}", started.elapsed());
    }
}
