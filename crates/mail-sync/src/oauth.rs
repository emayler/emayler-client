//! One rotating refresh token per browser consent, shared by its mailboxes.
use crate::engine::{SyncError, SyncResult};
use mail_security::secrets::Secret;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::LazyLock,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

#[derive(Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
}
#[derive(Serialize, Deserialize)]
struct Grant {
    client_id: String,
    refresh_token: String,
    addresses: Vec<String>,
}
struct Active {
    access: String,
    expires: Instant,
    addresses: Vec<String>,
}
static CACHE: LazyLock<Mutex<HashMap<String, Active>>> = LazyLock::new(Default::default);
/// Longest any caller queues for the cache lock. The holder may be mid token
/// refresh (20 s) or stuck in a keychain call; waiters must fail, not hang
/// (a sign-in holding its own lock would otherwise wedge every later one).
#[cfg(not(test))]
const CACHE_WAIT: Duration = Duration::from_secs(30);
#[cfg(test)]
const CACHE_WAIT: Duration = Duration::from_secs(5);
async fn lock_within<T>(
    mutex: &'static Mutex<T>,
    wait: Duration,
) -> SyncResult<tokio::sync::MutexGuard<'static, T>> {
    tokio::time::timeout(wait, mutex.lock())
        .await
        .map_err(|_| SyncError::Connection("OpenMayl token cache is busy".into()))
}
async fn cache_lock() -> SyncResult<tokio::sync::MutexGuard<'static, HashMap<String, Active>>> {
    lock_within(&CACHE, CACHE_WAIT).await
}
const PROVIDER: &str = "emayler-grant";
fn entry(id: &str) -> SyncResult<keyring::Entry> {
    keyring::Entry::new("com.emayler.emayl.oauth", id).map_err(|_| SyncError::Auth)
}
fn read(id: &str) -> SyncResult<Grant> {
    let data = mail_security::vault::grant_read(id, || {
        keyring::Entry::new("com.emayler.emayl.oauth", id)
            .and_then(|e| e.get_password())
            .map_err(|_| mail_security::SecurityError::CorruptEntry)
    })
    .map_err(|_| SyncError::Auth)?;
    serde_json::from_str(&data).map_err(|_| SyncError::Auth)
}
fn save(id: &str, g: &Grant) -> SyncResult<()> {
    mail_security::vault::grant_write(
        id,
        Some(serde_json::to_string(g).map_err(|_| SyncError::Auth)?),
    )
    .map_err(|_| SyncError::Auth)
}
fn persist(
    cache: &mut HashMap<String, Active>,
    id: &str,
    client_id: String,
    addresses: Vec<String>,
    tokens: Tokens,
) -> SyncResult<()> {
    if tokens.refresh_token.is_empty() || tokens.access_token.is_empty() || tokens.expires_in <= 45
    {
        return Err(SyncError::Auth);
    }
    let grant = Grant {
        client_id,
        refresh_token: tokens.refresh_token,
        addresses,
    };
    save(id, &grant)?;
    cache.insert(
        id.to_owned(),
        Active {
            access: tokens.access_token,
            expires: Instant::now() + Duration::from_secs(tokens.expires_in.min(86400) - 45),
            addresses: grant.addresses,
        },
    );
    Ok(())
}
pub async fn register(
    id: String,
    client_id: String,
    addresses: Vec<String>,
    tokens: Tokens,
) -> SyncResult<Secret> {
    persist(&mut *cache_lock().await?, &id, client_id, addresses, tokens)?;
    // The account slot holds a reference. Never copy a rotating refresh token across accounts.
    Ok(Secret::OAuthRefresh {
        provider: PROVIDER.into(),
        token: id,
    })
}
pub async fn disconnect(secret: &Secret, address: &str) -> SyncResult<()> {
    let Secret::OAuthRefresh {
        provider,
        token: id,
    } = secret
    else {
        return Ok(());
    };
    if provider != PROVIDER {
        return Ok(());
    }
    let mut cache = cache_lock().await?;
    cache.remove(id);
    let mut grant = read(id)?;
    if !release(&mut grant, address) {
        return save(id, &grant);
    }
    mail_security::vault::grant_write(id, None).map_err(|_| SyncError::Auth)?;
    entry(id)?
        .delete_credential()
        .or_else(|e| match e {
            keyring::Error::NoEntry => Ok(()),
            _ => Err(e),
        })
        .map_err(|_| SyncError::Auth)?;
    Ok(())
}
/// `disconnect` for cleanup paths: a busy token cache (`Connection`) is
/// transient, so wait briefly and try once more before giving up, rather than
/// leaving the address on the grant (and its refresh token in the vault) for good.
pub async fn disconnect_retrying(secret: &Secret, address: &str) -> SyncResult<()> {
    retry_busy(2, DISCONNECT_RETRY_PAUSE, || disconnect(secret, address)).await
}
#[cfg(not(test))]
const DISCONNECT_RETRY_PAUSE: Duration = Duration::from_secs(2);
#[cfg(test)]
const DISCONNECT_RETRY_PAUSE: Duration = Duration::from_millis(5);
async fn retry_busy<F, Fut>(attempts: u32, pause: Duration, mut op: F) -> SyncResult<()>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = SyncResult<()>>,
{
    let mut tried = 1;
    loop {
        match op().await {
            Err(SyncError::Connection(_)) if tried < attempts => {
                tried += 1;
                tokio::time::sleep(pause).await;
            }
            other => return other,
        }
    }
}
/// Drops one address from a local grant. True when nothing references the
/// grant any more, so the caller deletes its stored refresh token.
fn release(grant: &mut Grant, address: &str) -> bool {
    grant.addresses.retain(|a| !a.eq_ignore_ascii_case(address));
    grant.addresses.is_empty()
}
fn pinned(s: &mail_storage::ImapSettings) -> bool {
    s.auth_method == "xoauth2"
        && s.imap_host == "imap.emayler.com"
        && s.smtp_host == "smtp.emayler.com"
        && s.imap_port == 993
        && s.smtp_port == 465
        && s.imap_security == "tls"
        && s.smtp_security == "tls"
        && s.imap_username == s.smtp_username
}
pub(crate) async fn access(
    provider: &str,
    id: &str,
    s: &mail_storage::ImapSettings,
) -> SyncResult<String> {
    if provider != PROVIDER || !pinned(s) {
        return Err(SyncError::Auth);
    }
    let mut cache = cache_lock().await?;
    if let Some(a) = cache.get(id) {
        if !a.addresses.contains(&s.imap_username) {
            return Err(SyncError::Auth);
        }
        if Instant::now() < a.expires {
            return Ok(a.access.clone());
        }
    }
    let g = read(id)?;
    if !g.addresses.contains(&s.imap_username) {
        return Err(SyncError::Auth);
    }
    let offline = || SyncError::Connection("OpenMayl token refresh unavailable".into());
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| offline())?
        .post("https://api.emayler.com/v1/oauth/token")
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", &g.client_id),
            ("refresh_token", &g.refresh_token),
        ])
        .send()
        .await
        .map_err(|_| offline())?;
    if matches!(response.status().as_u16(), 400 | 401 | 403) {
        return Err(SyncError::Auth);
    }
    if !response.status().is_success() {
        return Err(offline());
    }
    let t: Tokens = response.json().await.map_err(|_| offline())?;
    let access = t.access_token.clone();
    persist(&mut cache, id, g.client_id, g.addresses, t)?;
    Ok(access)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_old_grant_is_dropped_only_when_its_last_account_moves_away() {
        let mut g = Grant {
            client_id: "c".into(),
            refresh_token: "r".into(),
            addresses: vec!["a@example.org".into(), "b@example.org".into()],
        };
        assert!(!release(&mut g, "A@example.org"));
        assert_eq!(g.addresses, vec!["b@example.org".to_string()]);
        assert!(!release(&mut g, "unknown@example.org"));
        assert!(release(&mut g, "b@example.org"));
    }
    #[tokio::test]
    async fn cleanup_retries_a_busy_cache_but_not_a_real_failure() {
        let calls = std::sync::atomic::AtomicU32::new(0);
        let r = retry_busy(2, Duration::from_millis(1), || async {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                Err(SyncError::Connection("busy".into()))
            } else {
                Ok(())
            }
        })
        .await;
        assert!(r.is_ok());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        let auth_calls = std::sync::atomic::AtomicU32::new(0);
        let r = retry_busy(2, Duration::from_millis(1), || async {
            auth_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(SyncError::Auth)
        })
        .await;
        assert!(r.is_err());
        assert_eq!(auth_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn waiting_for_a_stuck_cache_holder_times_out_instead_of_hanging() {
        static STUCK: Mutex<()> = Mutex::const_new(());
        let held = STUCK.lock().await;
        assert!(lock_within(&STUCK, Duration::from_millis(50)).await.is_err());
        drop(held);
        assert!(lock_within(&STUCK, Duration::from_millis(50)).await.is_ok());
    }
    #[tokio::test]
    async fn shared_access_is_restricted_to_selected_addresses_and_tls_servers() {
        let mut s = mail_storage::ImapSettings {
            account_id: "a".into(),
            imap_host: "imap.emayler.com".into(),
            imap_port: 993,
            imap_security: "tls".into(),
            smtp_host: "smtp.emayler.com".into(),
            smtp_port: 465,
            smtp_security: "tls".into(),
            imap_username: "me@example.org".into(),
            smtp_username: "me@example.org".into(),
            auth_method: "xoauth2".into(),
            server_saves_sent: false,
        };
        CACHE.lock().await.insert(
            "test".into(),
            Active {
                access: "access".into(),
                expires: Instant::now() + Duration::from_secs(60),
                addresses: vec![s.imap_username.clone()],
            },
        );
        let (a, b) = tokio::join!(access(PROVIDER, "test", &s), access(PROVIDER, "test", &s));
        assert_eq!(a.unwrap(), "access");
        assert_eq!(b.unwrap(), "access");
        s.smtp_host.push_str(".example.org");
        assert!(!pinned(&s));
        s.smtp_host = "smtp.emayler.com".into();
        s.imap_security = "plain".into();
        assert!(!pinned(&s));
        s.imap_security = "tls".into();
        s.imap_username = "other@example.org".into();
        s.smtp_username = s.imap_username.clone();
        assert!(access(PROVIDER, "test", &s).await.is_err());
        CACHE.lock().await.remove("test");
    }
}
