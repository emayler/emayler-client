use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use tauri_plugin_opener::OpenerExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};
static CANCEL: tokio::sync::Notify = tokio::sync::Notify::const_new();
const DECLINED: &str = "Access was declined. No provider connected.";

#[derive(Clone, Copy)]
pub(super) enum Flow<'a> {
    Chatgpt(Option<&'a str>),
    Openrouter,
}
pub(super) fn random() -> Result<String> {
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| INVALID)?;
    Ok(B64.encode(bytes))
}
fn callback(path: &str, state: &str, flow: Flow<'_>) -> Result<(String, String)> {
    if !path.starts_with("/auth/callback?") {
        return Err(INVALID);
    }
    let url = reqwest::Url::parse(&format!("http://127.0.0.1{path}")).map_err(|_| INVALID)?;
    let mut args = std::collections::HashMap::new();
    for (k, v) in url.query_pairs() {
        if args.insert(k.to_string(), v.to_string()).is_some() {
            return Err(INVALID);
        }
    }
    if args.get("state").map(String::as_str) != Some(state) {
        return Err(INVALID);
    }
    if args.contains_key("error") {
        return Err(DECLINED);
    }
    let code = args
        .remove("code")
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)?;
    let Flow::Chatgpt(prior) = flow else {
        return Ok((code, String::new()));
    };
    let client = args
        .remove("client_id")
        .or_else(|| prior.map(str::to_owned))
        .ok_or(INVALID)?;
    if client.is_empty() || client == "dynamic_agent_client" || prior.is_some_and(|p| p != client) {
        return Err(INVALID);
    }
    Ok((code, client))
}
async fn listen(listener: TcpListener, state: &str, flow: Flow<'_>) -> Result<(String, String)> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|_| NETWORK)?;
        let mut buf = [0; 16384];
        let request = timeout(Duration::from_secs(3), async {
            let mut n = 0;
            while n < buf.len() {
                let count = stream.read(&mut buf[n..]).await.ok()?;
                if count == 0 {
                    break;
                }
                n += count;
                if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let line = std::str::from_utf8(&buf[..n]).ok()?.lines().next()?;
            Some(
                line.strip_prefix("GET ")?
                    .split_whitespace()
                    .next()?
                    .to_owned(),
            )
        })
        .await;
        let Ok(Some(path)) = request else { continue };
        let result = callback(&path, state, flow);
        let reply = if result.is_ok() {
            "Return to OpenMayl to finish connecting your provider."
        } else {
            "Sign-in was not completed. Return to OpenMayl."
        };
        let _=stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{reply}").as_bytes()).await;
        if result != Err(INVALID) {
            return result;
        }
    }
}
pub(super) fn cancel() {
    CANCEL.notify_waiters();
}

pub(super) async fn authorize(
    app: &AppHandle,
    url: reqwest::Url,
    listener: TcpListener,
    state: &str,
    flow: Flow<'_>,
) -> Result<(String, String)> {
    let cancelled = CANCEL.notified();
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|_| "Could not open your browser.")?;
    let (code, client) = tokio::select! {
     _=cancelled=>return Err("Sign-in cancelled."),
     result=timeout(Duration::from_secs(180),listen(listener,state,flow))=>result.map_err(|_|"Sign-in timed out. Try again.")??
    };

    Ok((code, client))
}

pub(super) async fn openrouter(app: &AppHandle) -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| "Could not start local sign-in.")?;
    let callback = format!(
        "http://localhost:{}/auth/callback",
        listener.local_addr().map_err(|_| INVALID)?.port()
    );
    let state = random()?;
    let verifier = random()?;
    let challenge = B64.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
    let mut url = reqwest::Url::parse("https://openrouter.ai/auth").map_err(|_| INVALID)?;
    url.query_pairs_mut().extend_pairs([
        ("callback_url", callback.as_str()),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", &state),
        ("key_label", "OpenMayl"),
    ]);
    let (code, _) = authorize(app, url, listener, &state, Flow::Openrouter).await?;
    let response = json_response(
        client()?
            .post("https://openrouter.ai/api/v1/auth/keys")
            .json(&json!({"code":code,"code_verifier":verifier,"code_challenge_method":"S256"})),
    )
    .await?;
    Ok(response["key"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)?
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn openrouter_requires_state_but_no_client_id() {
        let url = "/auth/callback?state=my-state&code=my-code";
        assert_eq!(
            callback(url, "my-state", Flow::Openrouter).unwrap().0,
            "my-code"
        );
        assert!(callback(url, "different", Flow::Openrouter).is_err());
    }
    #[test]
    fn state_and_issued_client_are_bound_to_registration() {
        let path = "/auth/callback?code=abc&state=xyz&client_id=issued";
        assert_eq!(
            callback(path, "xyz", Flow::Chatgpt(None)).unwrap(),
            ("abc".into(), "issued".into())
        );
        assert!(callback(path, "other", Flow::Chatgpt(None)).is_err());
        assert!(callback(path, "xyz", Flow::Chatgpt(Some("different"))).is_err());
        assert!(callback(&format!("{path}&state=xyz"), "xyz", Flow::Chatgpt(None)).is_err());
        assert!(callback(
            "/auth/callback?code=abc&state=xyz",
            "xyz",
            Flow::Chatgpt(None)
        )
        .is_err());
        assert_eq!(
            callback(
                "/auth/callback?code=abc&state=xyz",
                "xyz",
                Flow::Chatgpt(Some("issued"))
            )
            .unwrap()
            .1,
            "issued"
        );
        assert_eq!(
            callback(
                "/auth/callback?state=xyz&error=access_denied",
                "xyz",
                Flow::Chatgpt(None)
            ),
            Err(DECLINED)
        );
    }
    #[tokio::test]
    async fn loopback_ignores_unrelated_requests_and_accepts_exact_callback() {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        let task = tokio::spawn(listen(socket, "fresh", Flow::Chatgpt(None)));
        for path in [
            "/favicon.ico",
            "/auth/callback?state=wrong&code=bad&client_id=bad",
            "/auth/callback?state=fresh&code=good&client_id=app",
        ] {
            let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
            s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
                .await
                .unwrap();
            let mut reply = String::new();
            s.read_to_string(&mut reply).await.unwrap();
            assert!(!reply.contains("code="));
        }
        assert_eq!(
            timeout(Duration::from_secs(3), task)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            ("good".into(), "app".into())
        );
    }
}
