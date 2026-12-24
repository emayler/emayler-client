use super::Result;
use crate::ipc::AppState;
use mail_core::{ListThreadsRequest, ParsedMessage};
use reqwest::Url;
use serde_json::{json, Value};
use std::{collections::HashSet, net::IpAddr, time::Duration};

const READ: &str = "Could not read recent mail. Refresh the mailbox and try again.";
const CHANGED: &str = "The active mailbox changed. Reopen Smart mail.";
const FAILED: &str = "Unsubscribe request failed. Review this newsletter in Mail.";

pub fn verify(state: &AppState, account: &str) -> Result<()> {
    if state.active_account().map_err(|_| CHANGED)? != account {
        return Err(CHANGED);
    }
    Ok(())
}

fn endpoint(m: &ParsedMessage) -> Option<Url> {
    if !m
        .list_unsubscribe_post
        .as_deref()?
        .trim()
        .eq_ignore_ascii_case("List-Unsubscribe=One-Click")
    {
        return None;
    }
    let raw = m
        .list_unsubscribe
        .as_deref()?
        .split(',')
        .map(str::trim)
        .find(|s| s.starts_with("<https://") && s.ends_with('>'))?;
    let url = Url::parse(&raw[1..raw.len() - 1]).ok()?;
    let domain = url.domain()?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !domain.contains('.')
        || domain.ends_with(".local")
        || domain.ends_with('.')
    {
        return None;
    }
    Some(url)
}

pub fn recent(storage: &mail_storage::Storage, account: &str) -> Result<Value> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for folder in ["inbox", "sent"] {
        let req = ListThreadsRequest {
            folder: folder.into(),
            max_results: Some(100),
            ..Default::default()
        };
        let page = storage
            .list_threads_for_account(account, &req, 100, None)
            .map_err(|_| READ)?;
        for thread in page.threads {
            let Some(summary) = thread.summary else {
                continue;
            };
            if !seen.insert(thread.id.clone())
                || summary
                    .labels
                    .iter()
                    .any(|l| matches!(l.id.as_str(), "TRASH" | "SPAM"))
            {
                continue;
            }
            let m = summary.latest;
            let Some(record) = storage.get_message(&m.id).map_err(|_| READ)? else {
                continue;
            };
            if record.account_id != account || record.draft {
                continue;
            }
            let body: String = record
                .body_text
                .as_deref()
                .unwrap_or_default()
                .chars()
                .take(1800)
                .collect();
            rows.push(json!({
                "id":thread.id,"message":m.id,"subject":m.subject,"from":m.sender.email,"name":m.sender.name,
                "to":m.to.first().map(|p|&p.email),"recipient":m.to.first().and_then(|p|p.name.as_ref()),
                "time":m.received_on,"unread":m.unread,"body":body,"important":record.important||record.flagged,
                "list":m.list_unsubscribe.is_some(),"host":endpoint(&m).and_then(|u|u.domain().map(str::to_owned)),
                "messageId":m.message_id,"references":m.references
            }));
        }
    }
    Ok(Value::Array(rows))
}

// Pin the checked public address for this POST. Never follow a newsletter redirect.
fn public(ip: IpAddr) -> bool {
    let IpAddr::V4(v) = ip else { return false };
    let [a, b, c, _] = v.octets();
    !v.is_private()
        && !v.is_loopback()
        && !v.is_link_local()
        && !v.is_documentation()
        && a != 0
        && a < 224
        && !(a == 100 && (64..128).contains(&b))
        && !(a == 198 && (18..20).contains(&b))
        && !(a == 192 && ((b == 0 && c == 0) || b == 88))
}

pub async fn unsubscribe(
    state: &AppState,
    account: &str,
    message: &str,
    host: &str,
    sender: &str,
) -> Result<Value> {
    verify(state, account)?;
    let row = state
        .storage
        .get_message(message)
        .map_err(|_| READ)?
        .filter(|r| r.account_id == account && !r.draft)
        .ok_or(READ)?;
    let mail = row.to_parsed_message(None).map_err(|_| READ)?;
    let url = endpoint(&mail)
        .filter(|u| u.domain() == Some(host) && mail.sender.email == sender)
        .ok_or(FAILED)?;
    let addr = tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host((host, 443)))
        .await
        .map_err(|_| FAILED)?
        .map_err(|_| FAILED)?
        .find(|a| public(a.ip()))
        .ok_or(FAILED)?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .resolve(host, addr)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| FAILED)?;
    verify(state, account)?;
    let response = client
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body("List-Unsubscribe=One-Click")
        .send()
        .await
        .map_err(|_| FAILED)?;
    if !response.status().is_success() {
        return Err(FAILED);
    }
    Ok(Value::Bool(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_click_https_lists() {
        let mut mail = ParsedMessage {
            list_unsubscribe: Some("<https://list.example.com/remove>".into()),
            ..Default::default()
        };
        assert!(endpoint(&mail).is_none());
        mail.list_unsubscribe_post = Some("List-Unsubscribe=One-Click".into());
        assert_eq!(endpoint(&mail).unwrap().domain(), Some("list.example.com"));
        for bad in [
            "<http://list.example.com>",
            "<https://127.0.0.1>",
            "<https://x:y@list.example.com>",
            "<https://list.example.com:8080>",
        ] {
            mail.list_unsubscribe = Some(bad.into());
            assert!(endpoint(&mail).is_none());
        }
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "169.254.169.254",
            "::1",
            "100.64.0.1",
            "192.168.1.1",
        ] {
            assert!(!public(ip.parse().unwrap()));
        }
    }
}
