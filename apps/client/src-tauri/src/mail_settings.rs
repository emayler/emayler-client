//! Filters, blocked senders and the vacation reply. OpenMayl keeps and runs
//! them, so they work while this Mac sleeps; the app only shows and changes them.
use crate::ipc::AppState;
use mail_protocol::imap::AuthSecret;
use std::time::Duration;

const API: &str = "https://api.emayler.com/v1/mail-client";
const FAILED: &str = "failed";
const OFFLINE: &str = "offline";

/// Only these requests exist; the page cannot reach anything else with the sign-in.
fn allowed(method: &str, path: &str) -> bool {
    match (method, path) {
        ("GET" | "POST", "filters") | ("GET" | "PUT", "vacation") => true,
        ("DELETE", path) => path.strip_prefix("filters/").is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }),
        _ => false,
    }
}

/// What the page needs to know about a refusal.
pub(crate) fn problem(status: u16, code: &str) -> &'static str {
    match (status, code) {
        (401, _) | (403, "insufficient_scope") => "approve",
        (0, OFFLINE) => OFFLINE,
        _ => FAILED,
    }
}

#[tauri::command]
pub async fn mail_settings(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    account: String,
    method: String,
    path: String,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value, &'static str> {
    if crate::dav::only_main(&window).is_err() || !allowed(&method, &path) {
        return Err(FAILED);
    }
    match request(&state, &account, &method, &path, body).await {
        Ok(reply) => Ok(reply),
        // Never set up, or already deleted elsewhere.
        Err((_, code)) if code == "vacation_not_found" || code == "filter_not_found" => {
            Ok(serde_json::Value::Null)
        }
        Err((status, code)) => Err(problem(status, &code)),
    }
}

/// One request to Emayler's server with this account's sign-in. A refusal comes
/// back as its status and code; status 0 means it never got that far.
pub(crate) async fn request(
    state: &AppState,
    account: &str,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value, (u16, String)> {
    let failed = || (0, FAILED.to_owned());
    let (address, auth) = {
        let _guard = state.create_lock.lock().await;
        let address = state
            .storage
            .get_account(account)
            .ok()
            .flatten()
            .ok_or_else(failed)?
            .email;
        let settings = state
            .storage
            .get_imap_settings(account)
            .ok()
            .flatten()
            .filter(|s| s.imap_host.eq_ignore_ascii_case("imap.emayler.com"))
            .ok_or_else(failed)?;
        let secret = state
            .secrets
            .get(account)
            .map_err(|_| failed())?
            .ok_or((401, String::new()))?;
        let auth = mail_sync::manager::secret_to_auth(&secret, &settings)
            .await
            .map_err(|_| (0, OFFLINE.to_owned()))?;
        (address, auth)
    };
    // An account added by password never approved this.
    let AuthSecret::OAuth2(token) = auth else {
        return Err((401, String::new()));
    };
    // Finishing an upload waits for its virus scan.
    let wait = if path.ends_with("/finish") { 180 } else { 20 };
    let mut request = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(wait))
        .build()
        .map_err(|_| failed())?
        .request(
            method.parse().map_err(|_| failed())?,
            format!("{API}/{path}"),
        )
        .bearer_auth(token)
        .header("X-Mailbox-Address", address)
        .header("Idempotency-Key", uuid::Uuid::new_v4().to_string());
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request
        .send()
        .await
        .map_err(|_| (0, OFFLINE.to_owned()))?;
    let status = response.status();
    if status.as_u16() == 204 {
        return Ok(serde_json::Value::Null);
    }
    let reply: serde_json::Value = response
        .json()
        .await
        .map_err(|_| (status.as_u16(), FAILED.to_owned()))?;
    if status.is_success() {
        return Ok(reply);
    }
    let code = reply["code"].as_str().unwrap_or(FAILED).to_owned();
    Err((status.as_u16(), code))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reaches_only_its_own_endpoints() {
        assert!(allowed("GET", "filters"));
        assert!(allowed("DELETE", "filters/flt_01ABC"));
        assert!(allowed("PUT", "vacation"));
        for (method, path) in [
            ("DELETE", "filters"),
            ("DELETE", "filters/"),
            ("DELETE", "filters/../vacation"),
            ("DELETE", "vacation"),
            ("POST", "temp-aliases"),
            ("GET", "filters?x=1"),
        ] {
            assert!(!allowed(method, path), "{method} {path}");
        }
        assert_eq!(problem(403, "insufficient_scope"), "approve");
        assert_eq!(problem(403, "mailbox_unavailable"), FAILED);
    }
}
