//! Account-scoped sender choices. The provider remains authoritative at SMTP submission.
use crate::{SyncError, SyncResult};
use mail_storage::{ImapSettings, Storage};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Alias {
    pub email: String,
    pub expires_at: Option<i64>,
}

pub fn provider(settings: &ImapSettings, primary: &str) -> Option<&'static str> {
    (settings.imap_host.eq_ignore_ascii_case("imap.emayler.com")
        && settings.smtp_host.eq_ignore_ascii_case("smtp.emayler.com")
        && settings.smtp_username.eq_ignore_ascii_case(primary)
        && settings.imap_username.eq_ignore_ascii_case(primary)
        && !settings.smtp_security.eq_ignore_ascii_case("plain")
        && !primary.to_ascii_lowercase().ends_with("@emayler.email"))
    .then_some("EMayler")
}

fn key(id: &str, primary: &str) -> String {
    format!("senderAliases.v1:{id}:{}", primary.to_lowercase())
}

pub fn list(db: &Storage, id: &str, primary: &str) -> SyncResult<Vec<Alias>> {
    let Some(value) = db.get_setting(&key(id, primary))? else {
        return Ok(vec![]);
    };
    serde_json::from_value(value)
        .map_err(|_| SyncError::InvalidInput("Could not read saved aliases".into()))
}

fn valid(address: &str, primary: &str) -> bool {
    let Some((local, domain)) = address.split_once('@') else {
        return false;
    };
    !address.eq_ignore_ascii_case(primary)
        && !local.is_empty()
        && local.len() <= 64
        && local.as_bytes()[0].is_ascii_alphanumeric()
        && local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !local.ends_with('.')
        && !local.contains("..")
        && !domain.is_empty()
        && domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        && primary
            .split_once('@')
            .is_some_and(|(_, d)| d.eq_ignore_ascii_case(domain))
}

pub fn remember(db: &Storage, id: &str, primary: &str, alias: Alias) -> SyncResult<()> {
    if !valid(&alias.email, primary) || !alias.active() {
        return Err(SyncError::InvalidInput(
            "Choose an active alias on this mailbox’s domain.".into(),
        ));
    }
    let mut rows = list(db, id, primary)?;
    rows.retain(|a| !a.email.eq_ignore_ascii_case(&alias.email));
    rows.insert(0, alias);
    db.set_setting(&key(id, primary), &serde_json::json!(rows))?;
    Ok(())
}

impl Alias {
    pub fn active(&self) -> bool {
        self.expires_at
            .is_none_or(|t| t > chrono::Utc::now().timestamp_millis())
    }
}

/// Called both at enqueue and on every retry. Never substitute the primary for a stale alias.
pub fn resolve(
    db: &Storage,
    id: &str,
    primary: &str,
    requested: Option<&str>,
) -> SyncResult<String> {
    let Some(address) = requested else {
        return Ok(primary.to_owned());
    };
    if address.eq_ignore_ascii_case(primary) {
        return Ok(primary.to_owned());
    }
    if valid(address, primary)
        && db
            .get_imap_settings(id)?
            .is_some_and(|s| provider(&s, primary).is_some())
        && list(db, id, primary)?
            .iter()
            .any(|a| a.active() && a.email.eq_ignore_ascii_case(address))
    {
        return Ok(address.to_owned());
    }
    Err(SyncError::InvalidInput(
        "Sender unavailable or expired. Choose a From address again.".into(),
    ))
}
