//! CalDAV and CardDAV. The webview may not reach the network, so it hands each
//! request here; this side adds the sign-in and decides which server may be asked.
use crate::ipc::AppState;
use mail_protocol::imap::AuthSecret;
use mail_security::Secret;
use reqwest::{header, Method, Url};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const GONE: &str = "This mailbox is no longer connected.";
const OFFLINE: &str = "Could not reach the calendar server.";
const REFUSED: &str = "That address is not on this account’s calendar server.";
const MAX_REPLY: usize = 32 * 1024 * 1024;

/// A calendar server someone typed in, for a mailbox whose provider has none we know.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Custom {
    server: String,
    username: String,
}

#[derive(Debug, PartialEq)]
struct Known {
    calendars: &'static str,
    contacts: &'static str,
    /// A host starting with a dot covers everything under it.
    host: &'static str,
}

fn known(imap_host: &str) -> Option<Known> {
    Some(match imap_host.to_ascii_lowercase().as_str() {
        "imap.emayler.com" => Known {
            calendars: "https://dav.emayler.com/",
            contacts: "https://dav.emayler.com/",
            host: "dav.emayler.com",
        },
        "imap.mail.me.com" => Known {
            calendars: "https://caldav.icloud.com/",
            contacts: "https://contacts.icloud.com/",
            host: ".icloud.com",
        },
        "imap.fastmail.com" => Known {
            calendars: "https://caldav.fastmail.com/",
            contacts: "https://carddav.fastmail.com/",
            host: ".fastmail.com",
        },
        _ => return None,
    })
}

fn setting(account: &str) -> String {
    format!("dav.v1:{account}")
}
fn secret_id(account: &str) -> String {
    format!("dav:{account}")
}

fn custom(state: &AppState, account: &str) -> Option<Custom> {
    let value = state.storage.get_setting(&setting(account)).ok().flatten()?;
    serde_json::from_value(value).ok()
}

pub(crate) fn https(url: &str) -> Result<Url, String> {
    let url = Url::parse(url.trim()).map_err(|_| REFUSED)?;
    let plain = url.username().is_empty() && url.password().is_none();
    if url.scheme() != "https" || url.host_str().is_none() || !plain {
        return Err("Enter an address that starts with https://".into());
    }
    Ok(url)
}

/// The password goes along with every request, so only the account's own server gets one.
pub(crate) fn allowed(url: &Url, host: &str, port: Option<u16>) -> bool {
    let Some(asked) = url.host_str() else {
        return false;
    };
    let same = match host.strip_prefix('.') {
        Some(parent) => asked.ends_with(host) && asked.len() > parent.len() + 1,
        None => asked.eq_ignore_ascii_case(host),
    };
    same && url.port() == port
}

/// Called with the mail account: what was typed for its calendar goes too.
pub fn forget(state: &AppState, account: &str) {
    if custom(state, account).is_none() {
        return;
    }
    if state.secrets.delete(&secret_id(account)).is_err() {
        tracing::warn!("keychain delete failed for a calendar sign-in");
    }
    let _ = state.storage.delete_setting(&setting(account));
}

#[derive(Serialize)]
pub struct Server {
    account: String,
    email: String,
    /// Where to start looking; none when the provider needs a server typed in.
    calendars: Option<String>,
    contacts: Option<String>,
    /// Typed in by the person, so it can be removed again.
    custom: bool,
    emayler: bool,
}

#[tauri::command]
pub fn dav_servers(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<Server>, String> {
    only_main(&window)?;
    let accounts = state.storage.list_accounts().map_err(|_| GONE)?;
    Ok(accounts
        .into_iter()
        .map(|a| {
            let typed = custom(&state, &a.id);
            let known = state
                .storage
                .get_imap_settings(&a.id)
                .ok()
                .flatten()
                .and_then(|s| known(&s.imap_host));
            let emayler = known.as_ref().is_some_and(|k| k.host == "dav.emayler.com");
            Server {
                custom: typed.is_some(),
                calendars: typed
                    .as_ref()
                    .map(|c| c.server.clone())
                    .or(known.as_ref().map(|k| k.calendars.to_owned())),
                contacts: typed
                    .as_ref()
                    .map(|c| c.server.clone())
                    .or(known.as_ref().map(|k| k.contacts.to_owned())),
                account: a.id,
                email: a.email,
                emayler,
            }
        })
        .collect())
}

/// A sign-in being tried before it is saved.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trial {
    server: String,
    username: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    account: String,
    method: String,
    url: String,
    depth: Option<u8>,
    if_match: Option<String>,
    if_none_match: Option<String>,
    content_type: Option<String>,
    body: Option<String>,
    trial: Option<Trial>,
}

#[derive(Serialize)]
pub struct Reply {
    status: u16,
    etag: Option<String>,
    location: Option<String>,
    body: String,
}

pub(crate) fn only_main(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("Unavailable".into())
    }
}

fn method(name: &str) -> Result<Method, String> {
    match name {
        "PROPFIND" | "REPORT" | "GET" | "PUT" | "DELETE" => {
            Method::from_bytes(name.as_bytes()).map_err(|_| REFUSED.into())
        }
        _ => Err(REFUSED.into()),
    }
}

async fn sign_in(
    state: &AppState,
    request: &Request,
    url: &Url,
) -> Result<(String, String), String> {
    if let Some(t) = &request.trial {
        let server = https(&t.server)?;
        if !allowed(url, server.host_str().unwrap_or_default(), server.port()) {
            return Err(REFUSED.into());
        }
        return Ok((t.username.clone(), t.password.clone()));
    }
    let account = &request.account;
    if let Some(c) = custom(state, account) {
        let server = https(&c.server)?;
        if !allowed(url, server.host_str().unwrap_or_default(), server.port()) {
            return Err(REFUSED.into());
        }
        return match state.secrets.get(&secret_id(account)) {
            Ok(Some(Secret::Password(password))) => Ok((c.username, password)),
            _ => Err(GONE.into()),
        };
    }
    let email = state
        .storage
        .get_account(account)
        .ok()
        .flatten()
        .ok_or(GONE)?
        .email;
    let settings = state
        .storage
        .get_imap_settings(account)
        .ok()
        .flatten()
        .ok_or(GONE)?;
    let server = known(&settings.imap_host).ok_or(REFUSED)?;
    if !allowed(url, server.host, None) {
        return Err(REFUSED.into());
    }
    let secret = state.secrets.get(account).ok().flatten().ok_or(GONE)?;
    let auth = mail_sync::manager::secret_to_auth(&secret, &settings)
        .await
        .map_err(|_| OFFLINE)?;
    Ok((
        email,
        match auth {
            AuthSecret::Password(value) | AuthSecret::OAuth2(value) => value,
        },
    ))
}

#[tauri::command]
pub async fn dav_request(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    request: Request,
) -> Result<Reply, String> {
    only_main(&window)?;
    let url = https(&request.url)?;
    let method = method(&request.method)?;
    let (username, password) = sign_in(&state, &request, &url).await?;
    // A redirect is handed back, so a new address goes through the same check.
    let mut call = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(15))
        .user_agent(concat!("OpenMayl/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| OFFLINE)?
        .request(method, url)
        .basic_auth(username, Some(password));
    if let Some(depth) = request.depth {
        call = call.header("Depth", depth.min(1).to_string());
    }
    for (name, value) in [
        (header::IF_MATCH, request.if_match),
        (header::IF_NONE_MATCH, request.if_none_match),
        (header::CONTENT_TYPE, request.content_type),
    ] {
        if let Some(value) = value {
            call = call.header(name, value);
        }
    }
    if let Some(body) = request.body {
        call = call.body(body);
    }
    let mut response = call.send().await.map_err(|_| OFFLINE)?;
    let head = |name: header::HeaderName| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let (etag, location) = (head(header::ETAG), head(header::LOCATION));
    let status = response.status().as_u16();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| OFFLINE)? {
        if body.len() + chunk.len() > MAX_REPLY {
            return Err("The calendar server sent too much at once.".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Reply {
        status,
        etag,
        location,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// Saves a sign-in the page has just used successfully.
#[tauri::command]
pub async fn dav_connect(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    account: String,
    trial: Trial,
) -> Result<(), String> {
    only_main(&window)?;
    let server = https(&trial.server)?;
    let _guard = state.create_lock.lock().await;
    if !matches!(state.storage.get_account(&account), Ok(Some(_))) {
        return Err(GONE.into());
    }
    state
        .secrets
        .replace(&secret_id(&account), &Secret::Password(trial.password))
        .map_err(|_| "Could not save the password in your keychain.")?;
    let saved = Custom {
        server: server.to_string(),
        username: trial.username,
    };
    state
        .storage
        .set_setting(&setting(&account), &serde_json::json!(saved))
        .map_err(|_| "Storage unavailable".to_owned())
}

#[tauri::command]
pub async fn dav_disconnect(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    account: String,
) -> Result<(), String> {
    only_main(&window)?;
    let _guard = state.create_lock.lock().await;
    forget(&state, &account);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_only_goes_to_its_own_server() {
        let ok = |url: &str, host: &str, port| allowed(&https(url).unwrap(), host, port);
        assert!(ok("https://dav.emayler.com/x/", "dav.emayler.com", None));
        assert!(ok("https://p42-caldav.icloud.com/1/", ".icloud.com", None));
        assert!(ok("https://dav.example.com:8443/", "dav.example.com", Some(8443)));
        assert!(!ok("https://dav.example.com/", "dav.example.com", Some(8443)));
        assert!(!ok("https://dav.emayler.com.evil.test/", "dav.emayler.com", None));
        assert!(!ok("https://evilicloud.com/", ".icloud.com", None));
        assert!(!ok("https://icloud.com.evil.test/", ".icloud.com", None));
        assert!(https("http://dav.emayler.com/").is_err());
        assert!(https("https://me:pw@dav.emayler.com/").is_err());
    }

    #[test]
    fn only_calendar_methods_and_known_providers() {
        assert!(method("PROPFIND").is_ok());
        assert!(method("POST").is_err());
        assert!(known("IMAP.emayler.com").is_some());
        assert_eq!(known("imap.gmail.com"), None);
    }
}
