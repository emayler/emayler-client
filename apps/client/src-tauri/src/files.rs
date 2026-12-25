//! Files: Dryve for Emayler accounts, and any WebDAV server someone connects.
//! The webview may not reach the network, so it names what it wants and this
//! side decides which server is asked and adds the sign-in. File bytes go
//! straight between this Mac and the storage.
use crate::dav::{allowed, https, only_main};
use crate::ipc::AppState;
use crate::mail_settings;
use futures::StreamExt;
use mail_security::Secret;
use reqwest::{header, Method, RequestBuilder, Response, Url};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::ipc::{Channel, InvokeBody};
use tauri::Manager;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

const FAILED: &str = "failed";
const OFFLINE: &str = "offline";
/// What is attached or shown in the app sits in memory whole.
const MAX_OPEN: usize = 40 * 1024 * 1024;
const MAX_LISTING: usize = 32 * 1024 * 1024;
const SERVERS: &str = "files.v1";

fn main_only(window: &tauri::WebviewWindow) -> Result<(), String> {
    only_main(window).map_err(|_| FAILED.into())
}

/// No total time limit: a big file takes as long as it takes. Only a download
/// may give up on silence, as a server says nothing during a long upload.
fn client(sending: bool) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .tcp_keepalive(Duration::from_secs(30))
        .user_agent(concat!("OpenMayl/", env!("CARGO_PKG_VERSION")));
    if sending {
        builder
    } else {
        builder.read_timeout(Duration::from_secs(120))
    }
    .build()
    .map_err(|_| FAILED.into())
}

// ---------------------------------------------------------------- Dryve

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Only these requests exist; the page cannot reach anything else with the sign-in.
fn dryve_allowed(method: &str, path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    match (method, parts.as_slice()) {
        ("GET", ["dryve"]) | ("POST", ["files", "uploads"] | ["file-folders"]) => true,
        ("POST", ["files", "uploads", id, "finish"]) | ("DELETE", ["files", "uploads", id]) => {
            id_ok(id)
        }
        ("PATCH", ["files" | "file-folders", id]) => id_ok(id) && *id != "uploads",
        ("POST", ["files", id, "share" | "trash" | "restore"])
        | ("POST", ["file-folders", id, "trash" | "restore"]) => id_ok(id) && *id != "uploads",
        _ => false,
    }
}

/// The server's own code for a refusal, so the page can say what to do about it.
fn refusal((status, code): (u16, String)) -> String {
    match mail_settings::problem(status, &code) {
        FAILED if !code.is_empty() => code,
        other => other.to_owned(),
    }
}

#[tauri::command]
pub async fn dryve(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    account: String,
    method: String,
    path: String,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    main_only(&window)?;
    if !dryve_allowed(&method, &path) {
        return Err(FAILED.into());
    }
    mail_settings::request(&state, &account, &method, &path, body)
        .await
        .map_err(refusal)
}

/// A storage address from our own server. It never reaches the page and is
/// asked without the sign-in.
async fn storage_link(state: &AppState, account: &str, path: &str) -> Result<Url, String> {
    let reply = mail_settings::request(state, account, "POST", path, None)
        .await
        .map_err(refusal)?;
    https(reply["url"].as_str().unwrap_or_default()).map_err(|_| FAILED.into())
}

/// Sends one part of an upload that was started with `files/uploads`.
#[tauri::command]
pub async fn dryve_part(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    main_only(&window)?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(FAILED.into());
    };
    let (account, file) = (head(&request, "account"), head(&request, "file"));
    let part: u32 = head(&request, "part").parse().map_err(|_| FAILED)?;
    if !id_ok(&file) {
        return Err(FAILED.into());
    }
    let url = storage_link(&state, &account, &format!("files/uploads/{file}/parts/{part}")).await?;
    let reply = client(true)?
        .put(url)
        .timeout(Duration::from_secs(1800))
        .body(bytes.clone())
        .send()
        .await
        .map_err(|_| OFFLINE)?;
    if reply.status().is_success() {
        Ok(())
    } else {
        // An address that ran out, or a busy storage: worth another try.
        Err(OFFLINE.into())
    }
}

fn head(request: &tauri::ipc::Request<'_>, name: &str) -> String {
    request
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

// ---------------------------------------------------------------- WebDAV

#[derive(Clone, Deserialize, Serialize)]
pub struct FileServer {
    id: String,
    /// The folder everything starts from.
    url: String,
    username: String,
}

/// A sign-in being tried before it is saved.
#[derive(Deserialize)]
pub struct Trial {
    url: String,
    username: String,
    password: String,
}

fn secret_id(id: &str) -> String {
    format!("files:{id}")
}
fn servers(state: &AppState) -> Vec<FileServer> {
    let saved = state.storage.get_setting(SERVERS).ok().flatten();
    saved
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}
fn save(state: &AppState, list: &[FileServer]) -> Result<(), String> {
    state
        .storage
        .set_setting(SERVERS, &serde_json::json!(list))
        .map_err(|_| FAILED.into())
}

/// Wiping the app takes the file servers and their passwords along.
pub fn forget_all(state: &AppState) {
    for server in servers(state) {
        if state.secrets.delete(&secret_id(&server.id)).is_err() {
            tracing::warn!("keychain delete failed for a file server");
        }
    }
    let _ = state.storage.delete_setting(SERVERS);
}

#[tauri::command]
pub fn webdav_servers(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<FileServer>, String> {
    main_only(&window)?;
    Ok(servers(&state))
}

/// The password goes along with every request, so only its own server gets one.
fn on_server(url: &str, server: &str) -> Result<Url, String> {
    let (url, server) = (
        https(url).map_err(|_| FAILED)?,
        https(server).map_err(|_| FAILED)?,
    );
    if allowed(&url, server.host_str().unwrap_or_default(), server.port()) {
        Ok(url)
    } else {
        Err(FAILED.into())
    }
}

fn webdav(
    state: &AppState,
    server: &str,
    trial: Option<&Trial>,
    method: Method,
    url: &str,
    to: Option<&str>,
) -> Result<RequestBuilder, String> {
    let (base, username, password) = match trial {
        Some(t) => (t.url.clone(), t.username.clone(), t.password.clone()),
        None => {
            let s = servers(state)
                .into_iter()
                .find(|s| s.id == server)
                .ok_or(FAILED)?;
            match state.secrets.get(&secret_id(&s.id)) {
                Ok(Some(Secret::Password(password))) => (s.url, s.username, password),
                _ => return Err("auth".into()),
            }
        }
    };
    let mut call = client(method == Method::PUT)?
        .request(method, on_server(url, &base)?)
        .basic_auth(username, Some(password));
    if let Some(to) = to {
        // Never over something that is already there.
        call = call
            .header("Destination", on_server(to, &base)?.as_str())
            .header("Overwrite", "F");
    }
    Ok(call)
}

#[derive(Serialize)]
pub struct Reply {
    status: u16,
    location: Option<String>,
    body: String,
}

const LISTING: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/></d:prop></d:propfind>"#;

#[derive(Deserialize)]
pub struct Request {
    #[serde(default)]
    server: String,
    method: String,
    url: String,
    to: Option<String>,
    trial: Option<Trial>,
}

#[tauri::command]
pub async fn webdav_request(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    request: Request,
) -> Result<Reply, String> {
    main_only(&window)?;
    let method = file_method(&request.method, request.trial.is_some())?;
    let listing = method.as_str() == "PROPFIND";
    let mut call = webdav(
        &state,
        &request.server,
        request.trial.as_ref(),
        method,
        &request.url,
        request.to.as_deref(),
    )?;
    if listing {
        call = call
            .header("Depth", "1")
            .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(LISTING);
    }
    let response = call.send().await.map_err(|_| OFFLINE)?;
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = if listing {
        read(response, MAX_LISTING).await?
    } else {
        Vec::new()
    };
    Ok(Reply {
        status,
        location,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// A sign-in that is only being tried can look and nothing else.
fn file_method(name: &str, trying: bool) -> Result<Method, String> {
    match name {
        "PROPFIND" => {}
        "MKCOL" | "MOVE" | "DELETE" if !trying => {}
        _ => return Err(FAILED.into()),
    }
    Method::from_bytes(name.as_bytes()).map_err(|_| FAILED.into())
}

/// Saves a sign-in the page has just used successfully.
#[tauri::command]
pub async fn webdav_connect(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    trial: Trial,
) -> Result<String, String> {
    main_only(&window)?;
    let url = https(&trial.url).map_err(|_| FAILED)?.to_string();
    let _guard = state.create_lock.lock().await;
    let mut list = servers(&state);
    let same = |s: &&FileServer| s.url == url && s.username == trial.username;
    // Connecting the same folder again only renews its password.
    let id = match list.iter().find(same) {
        Some(s) => s.id.clone(),
        None => uuid::Uuid::new_v4().simple().to_string(),
    };
    state
        .secrets
        .replace(&secret_id(&id), &Secret::Password(trial.password))
        .map_err(|_| FAILED)?;
    if !list.iter().any(|s| s.id == id) {
        list.push(FileServer {
            id: id.clone(),
            url,
            username: trial.username,
        });
        save(&state, &list)?;
    }
    Ok(id)
}

#[tauri::command]
pub async fn webdav_disconnect(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    main_only(&window)?;
    let _guard = state.create_lock.lock().await;
    let mut list = servers(&state);
    list.retain(|s| s.id != id);
    save(&state, &list)?;
    if state.secrets.delete(&secret_id(&id)).is_err() {
        tracing::warn!("keychain delete failed for a file server");
    }
    Ok(())
}

// A WebDAV upload is one request, fed piece by piece so a big file never sits
// in memory whole.
struct Upload {
    to: mpsc::Sender<Result<Vec<u8>, std::io::Error>>,
    done: tokio::task::JoinHandle<Result<u16, String>>,
}
static UPLOADS: LazyLock<Mutex<HashMap<String, Upload>>> = LazyLock::new(Default::default);
fn uploads() -> std::sync::MutexGuard<'static, HashMap<String, Upload>> {
    UPLOADS.lock().unwrap_or_else(|e| e.into_inner())
}

fn streamed(
    call: RequestBuilder,
    size: u64,
    from: mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
) -> RequestBuilder {
    let body = futures::stream::unfold(from, |mut from| async move {
        from.recv().await.map(|piece| (piece, from))
    });
    // Never over a file that is already there.
    call.header(header::IF_NONE_MATCH, "*")
        .header(header::CONTENT_LENGTH, size)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(reqwest::Body::wrap_stream(body))
}

/// `step` in the headers: "start" opens the request, "piece" adds bytes, "end"
/// waits for the answer, "stop" gives up. Start answers with nothing sent yet.
#[tauri::command]
pub async fn webdav_put(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    request: tauri::ipc::Request<'_>,
) -> Result<u16, String> {
    main_only(&window)?;
    let id = head(&request, "upload");
    match head(&request, "step").as_str() {
        "start" => {
            let size: u64 = head(&request, "size").parse().map_err(|_| FAILED)?;
            let call = webdav(
                &state,
                &head(&request, "server"),
                None,
                Method::PUT,
                &head(&request, "url"),
                None,
            )?;
            let (to, from) = mpsc::channel::<Result<Vec<u8>, std::io::Error>>(2);
            let call = streamed(call, size, from);
            let done = tokio::spawn(async move {
                let reply = call.send().await.map_err(|_| OFFLINE.to_owned())?;
                Ok(reply.status().as_u16())
            });
            uploads().insert(id, Upload { to, done });
            Ok(0)
        }
        "piece" => {
            let InvokeBody::Raw(bytes) = request.body() else {
                return Err(FAILED.into());
            };
            let to = uploads().get(&id).map(|u| u.to.clone()).ok_or(FAILED)?;
            // The server may answer early, for example that it is full: "end" says so.
            let _ = to.send(Ok(bytes.clone())).await;
            Ok(0)
        }
        "end" => {
            let Upload { to, done } = uploads().remove(&id).ok_or(FAILED)?;
            drop(to);
            done.await.map_err(|_| FAILED)?
        }
        "stop" => {
            if let Some(u) = uploads().remove(&id) {
                u.done.abort();
            }
            Ok(0)
        }
        _ => Err(FAILED.into()),
    }
}

// ---------------------------------------------------------------- Bytes out

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Source {
    Dryve { account: String, id: String },
    Webdav { server: String, url: String },
}

async fn fetch(state: &AppState, source: &Source) -> Result<Response, String> {
    let call = match source {
        Source::Dryve { account, id } => {
            if !id_ok(id) {
                return Err(FAILED.into());
            }
            client(false)?.get(storage_link(state, account, &format!("files/{id}/download-link")).await?)
        }
        Source::Webdav { server, url } => webdav(state, server, None, Method::GET, url, None)?,
    };
    let response = call.send().await.map_err(|_| OFFLINE)?;
    match response.status().as_u16() {
        200 => Ok(response),
        401 => Err("auth".into()),
        404 => Err("not_found".into()),
        _ => Err(FAILED.into()),
    }
}

async fn read(mut response: Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(piece) = response.chunk().await.map_err(|_| OFFLINE)? {
        if out.len() + piece.len() > limit {
            return Err("too_large".into());
        }
        out.extend_from_slice(&piece);
    }
    Ok(out)
}

/// The bytes of a file, to attach it or show it here.
#[tauri::command]
pub async fn files_open(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    source: Source,
) -> Result<tauri::ipc::Response, String> {
    main_only(&window)?;
    let bytes = read(fetch(&state, &source).await?, MAX_OPEN).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// A name that stays inside the folder it is put in and is not hidden there.
fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':'))
        .collect();
    let mut clean = clean.trim().trim_start_matches('.').to_owned();
    while clean.len() > 200 {
        clean.pop();
    }
    if clean.is_empty() {
        "file".into()
    } else {
        clean
    }
}

fn numbered(folder: &Path, name: &str, n: u32) -> PathBuf {
    if n < 2 {
        return folder.join(name);
    }
    let path = Path::new(name);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    folder.join(match path.extension() {
        Some(ext) => format!("{stem} {n}.{}", ext.to_string_lossy()),
        None => format!("{stem} {n}"),
    })
}

/// Marks a file as downloaded, so macOS checks it before it is ever opened.
#[cfg(target_os = "macos")]
fn quarantine(path: &Path) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let marked = std::process::Command::new("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine"])
        .arg(format!("0083;{now:x};OpenMayl;"))
        .arg(path)
        .status();
    if !marked.is_ok_and(|s| s.success()) {
        tracing::warn!("a saved file could not be marked as downloaded");
    }
}
#[cfg(not(target_os = "macos"))]
fn quarantine(_: &Path) {}

/// Saves a file of any size to Downloads and answers with the name it got.
#[tauri::command]
pub async fn files_save(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    source: Source,
    name: String,
    progress: Channel<u64>,
) -> Result<String, String> {
    main_only(&window)?;
    let folder = window.path().download_dir().map_err(|_| "disk")?;
    let response = fetch(&state, &source).await?;
    // The file has its own name only once it is whole.
    let part = folder.join(format!(".{}.openmayl", uuid::Uuid::new_v4().simple()));
    let saved = save_to(&part, response, &progress).await;
    if let Err(problem) = saved {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(problem);
    }
    quarantine(&part);
    let name = safe_name(&name);
    let named = |to: &Path| {
        let name = to.file_name().unwrap_or_default();
        Ok(name.to_string_lossy().into_owned())
    };
    for n in 1..1000 {
        let to = numbered(&folder, &name, n);
        // Unlike a rename, a link never replaces what is there.
        match std::fs::hard_link(&part, &to) {
            Ok(()) => {
                let _ = std::fs::remove_file(&part);
                return named(&to);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            // Some disks have no links.
            Err(_) if !to.exists() && std::fs::rename(&part, &to).is_ok() => return named(&to),
            Err(_) => break,
        }
    }
    let _ = std::fs::remove_file(&part);
    Err("disk".into())
}

async fn save_to(path: &Path, response: Response, progress: &Channel<u64>) -> Result<(), String> {
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .await
        .map_err(|_| "disk")?;
    let (mut total, mut told) = (0u64, 0u64);
    let mut pieces = response.bytes_stream();
    while let Some(piece) = pieces.next().await {
        let piece = piece.map_err(|_| OFFLINE)?;
        file.write_all(&piece).await.map_err(|_| "disk")?;
        total += piece.len() as u64;
        if total - told > 1024 * 1024 {
            told = total;
            let _ = progress.send(total);
        }
    }
    file.flush().await.map_err(|_| "disk".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dryve_reaches_only_its_own_endpoints() {
        for (method, path) in [
            ("GET", "dryve"),
            ("POST", "files/uploads"),
            ("POST", "files/uploads/fil_1/finish"),
            ("PATCH", "files/fil_1"),
            ("POST", "file-folders/dir_1/trash"),
        ] {
            assert!(dryve_allowed(method, path), "{method} {path}");
        }
        for (method, path) in [
            ("DELETE", "files/fil_1"),
            ("DELETE", "dryve/trash"),
            // Storage addresses stay on this side.
            ("POST", "files/fil_1/download-link"),
            ("POST", "files/uploads/fil_1/parts/1"),
            ("POST", "files/../temp-aliases/trash"),
            ("PATCH", "files/a?b"),
            ("GET", "filters"),
        ] {
            assert!(!dryve_allowed(method, path), "{method} {path}");
        }
        assert_eq!(refusal((413, "storage_full".into())), "storage_full");
        assert_eq!(refusal((403, "insufficient_scope".into())), "approve");
        assert_eq!(refusal((0, "offline".into())), "offline");
    }

    #[test]
    fn a_file_password_stays_on_its_server() {
        let home = "https://cloud.example.com/dav/me/";
        assert!(on_server("https://cloud.example.com/dav/me/a.txt", home).is_ok());
        assert!(on_server("https://evil.example/a.txt", home).is_err());
        assert!(on_server("http://cloud.example.com/a.txt", home).is_err());
        assert!(file_method("DELETE", false).is_ok());
        assert!(file_method("DELETE", true).is_err());
        assert!(file_method("GET", false).is_err());
    }

    #[test]
    fn saved_names_stay_in_the_folder() {
        assert_eq!(safe_name("../../.ssh/config"), "sshconfig");
        assert_eq!(safe_name(" .. "), "file");
        assert_eq!(safe_name("été 2026.pdf"), "été 2026.pdf");
        let folder = Path::new("/d");
        assert_eq!(numbered(folder, "a.pdf", 1), Path::new("/d/a.pdf"));
        assert_eq!(numbered(folder, "a.pdf", 2), Path::new("/d/a 2.pdf"));
        assert_eq!(numbered(folder, "LICENSE", 3), Path::new("/d/LICENSE 3"));
    }

    #[tokio::test]
    async fn a_streamed_upload_says_its_size_and_arrives_whole() {
        use tokio::io::AsyncReadExt;
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/a.bin", server.local_addr().unwrap());
        let (to, from) = mpsc::channel(2);
        let sent = tokio::spawn(streamed(reqwest::Client::new().put(url), 6, from).send());
        to.send(Ok(b"abc".to_vec())).await.unwrap();
        to.send(Ok(b"def".to_vec())).await.unwrap();
        drop(to);
        let (mut socket, _) = server.accept().await.unwrap();
        let mut got = Vec::new();
        while !got.ends_with(b"abcdef") {
            assert_ne!(socket.read_buf(&mut got).await.unwrap(), 0);
        }
        socket
            .write_all(b"HTTP/1.1 201 Created\r\ncontent-length: 0\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(sent.await.unwrap().unwrap().status().as_u16(), 201);
        let head = String::from_utf8_lossy(&got).to_lowercase();
        // Some WebDAV servers refuse a body of unknown length.
        assert!(head.contains("content-length: 6") && !head.contains("transfer-encoding"));
    }
}
