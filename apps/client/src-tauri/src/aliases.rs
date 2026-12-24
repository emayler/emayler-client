//! Temporary senders are issued by the provider, never generated locally.
use crate::ipc::AppState;
use mail_protocol::imap::AuthSecret;
use mail_sync::aliases::{self, Alias};
use std::time::Duration;

const API: &str = "https://api.emayler.com/v1/mail-client/temp-aliases";
const UNAVAILABLE: &str = "Emayler couldn’t create an alias. Try again later.";
const CHANGED: &str = "Mailbox changed. Reopen the composer.";
const INVALID: &str = "Choose an active alias for this mailbox.";

fn mailbox(state: &AppState, account: &str) -> Result<String, &'static str> {
    if state.active_account().map_err(|_| CHANGED)? != account {
        return Err(CHANGED);
    }
    let primary = state
        .storage
        .get_account(account)
        .ok()
        .flatten()
        .ok_or(CHANGED)?
        .email;
    let settings = state
        .storage
        .get_imap_settings(account)
        .ok()
        .flatten()
        .ok_or(CHANGED)?;
    if aliases::provider(&settings, &primary) != Some("EMayler") {
        return Err(CHANGED);
    }
    Ok(primary)
}

#[derive(serde::Deserialize)]
struct Created {
    mailbox: String,
    address: String,
    can_send: bool,
    expires_at: Option<i64>,
}

impl Created {
    fn checked(self, primary: &str) -> Result<Alias, &'static str> {
        if !self.can_send || !self.mailbox.eq_ignore_ascii_case(primary) {
            return Err(INVALID);
        }
        Ok(Alias {
            email: self.address.to_ascii_lowercase(),
            expires_at: self.expires_at,
        })
    }
}

#[tauri::command]
pub async fn create_alias(
    state: tauri::State<'_, AppState>,
    account: String,
    request_id: uuid::Uuid,
    recipient_domain: Option<String>,
) -> Result<String, String> {
    let (primary, auth) = {
        let _guard = state.create_lock.lock().await;
        let primary = mailbox(&state, &account)?;
        let secret = state
            .secrets
            .get(&account)
            .map_err(|_| CHANGED)?
            .ok_or(CHANGED)?;
        let settings = state
            .storage
            .get_imap_settings(&account)
            .map_err(|_| CHANGED)?
            .ok_or(CHANGED)?;
        let auth = mail_sync::manager::secret_to_auth(&secret, &settings)
            .await
            .map_err(|_| UNAVAILABLE)?;
        (primary, auth)
    };
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| UNAVAILABLE)?;
    let request = client
        .post(API)
        .header("Idempotency-Key", request_id.to_string());
    let mut request = match auth {
        AuthSecret::Password(password) => request.basic_auth(&primary, Some(password)),
        AuthSecret::OAuth2(token) => request
            .bearer_auth(token)
            .header("X-Mailbox-Address", &primary),
    };
    if let Some(domain) = recipient_domain.filter(|d| {
        d.len() <= 100
            && d.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
    }) {
        request = request.header("X-Recipient-Domain", domain);
    }
    let response = request.send().await.map_err(|_| UNAVAILABLE)?;
    if !response.status().is_success() {
        return Err(match response.status().as_u16() {
            401 => "Emayler couldn’t verify this mailbox.",
            403 => "This mailbox can’t create sending aliases.",
            402 | 429 => "You’ve reached Emayler’s alias limit.",
            404 | 405 => "In-app alias creation isn’t available on Emayler yet.",
            _ => UNAVAILABLE,
        }
        .into());
    }
    let alias = response
        .json::<Created>()
        .await
        .map_err(|_| UNAVAILABLE)?
        .checked(&primary)?;
    let _guard = state.create_lock.lock().await;
    if mailbox(&state, &account)? != primary {
        return Err(CHANGED.into());
    }
    let email = alias.email.clone();
    aliases::remember(&state.storage, &account, &primary, alias).map_err(|e| e.to_string())?;
    Ok(email)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_authorized_sender_for_same_mailbox() {
        let created = |allowed| Created {
            mailbox: "me@example.test".into(),
            address: "private@example.test".into(),
            can_send: allowed,
            expires_at: None,
        };
        assert!(created(true).checked("other@example.test").is_err());
        assert!(created(false).checked("me@example.test").is_err());
        assert_eq!(
            created(true).checked("me@example.test").unwrap().email,
            "private@example.test"
        );
    }
}
