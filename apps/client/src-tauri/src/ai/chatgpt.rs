use super::oauth::{self, random, Flow};
use super::*;
use crate::ipc::AppState;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::{digest, signature};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri_plugin_opener::OpenerExt;
use tokio::net::TcpListener;

const RESOURCE: &str = "https://api.openai.com/v1";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const SCOPE: &str = "chatgpt.tokens.use.direct";
const DENIED: &str =
    "ChatGPT plan access was not granted. Check your account and workspace permissions.";
const PROFILES: &str = "localAiProfiles";

#[derive(Serialize, Deserialize)]
pub(super) struct Session {
    pub email: Option<String>,
    client_id: String,
    refresh: String,
    expires: u64,
}
#[derive(Serialize, Deserialize)]
struct Profile {
    id: String,
    client_id: String,
    sub: String,
    email: Option<String>,
}
fn profiles(app: &AppHandle) -> Result<Vec<Profile>> {
    let rows = app
        .state::<AppState>()
        .storage
        .get_setting(PROFILES)
        .map_err(|_| VAULT)?
        .unwrap_or(json!([]));
    serde_json::from_value(rows).map_err(|_| VAULT)
}
pub(super) fn accounts(app: &AppHandle) -> Result<Value> {
    Ok(Value::Array(
        profiles(app)?
            .iter()
            .map(|p| json!({"id":p.id,"email":p.email}))
            .collect(),
    ))
}
pub(super) fn forget(app: &AppHandle) -> Result<()> {
    app.state::<AppState>()
        .storage
        .delete_setting(PROFILES)
        .map_err(|_| VAULT)?;
    Ok(())
}
pub(super) fn usage(app: &AppHandle) -> Result<Value> {
    app.opener()
        .open_url("https://chatgpt.com/settings/usage", None::<&str>)
        .map_err(|_| "Could not open the browser.")?;
    Ok(Value::Null)
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)
}
fn verify_claims(claims: &Value, client: &str, nonce: &str) -> Result<()> {
    let aud = &claims["aud"];
    let audience = aud == client
        || aud.as_array().is_some_and(|a| {
            a.iter().any(|v| v == client) && (a.len() == 1 || claims["azp"] == client)
        });
    if !audience
        || claims["iss"] != "https://auth.openai.com"
        || claims["nonce"] != nonce
        || claims["exp"].as_u64().unwrap_or(0) <= now()
        || claims["azp"].as_str().is_some_and(|v| v != client)
    {
        return Err(SIGN_IN);
    }
    string(claims, "sub")?;
    Ok(())
}
async fn identity(http: &Client, jwt: &str, client: &str, nonce: &str) -> Result<Value> {
    let (signed, sig) = jwt.rsplit_once('.').ok_or(INVALID)?;
    let (header, body) = signed.split_once('.').ok_or(INVALID)?;
    let decode = |s: &str| B64.decode(s).map_err(|_| INVALID);
    let header: Value = serde_json::from_slice(&decode(header)?).map_err(|_| INVALID)?;
    if header["alg"] != "RS256" {
        return Err(SIGN_IN);
    }
    let kid = string(&header, "kid")?;
    let jwks = json_response(http.get("https://auth.openai.com/.well-known/jwks.json")).await?;
    let key = jwks["keys"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .find(|k| k["kty"] == "RSA" && k["kid"] == kid)
        .ok_or(SIGN_IN)?;
    let rsa = signature::RsaPublicKeyComponents {
        n: decode(string(key, "n")?)?,
        e: decode(string(key, "e")?)?,
    };
    rsa.verify(
        &signature::RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &decode(sig)?,
    )
    .map_err(|_| SIGN_IN)?;
    let claims: Value = serde_json::from_slice(&decode(body)?).map_err(|_| INVALID)?;
    verify_claims(&claims, client, nonce)?;
    Ok(claims)
}
pub(super) async fn login(app: &AppHandle, profile: Option<String>) -> Result<Connection> {
    let mut profiles = profiles(app)?;
    let prior = match profile {
        Some(id) => Some(profiles.iter().find(|p| p.id == id).ok_or(CHANGED)?),
        None => None,
    };
    let data = app.state::<AppState>();
    let host = match data.storage.get_setting("aiHost").map_err(|_| VAULT)? {
        Some(Value::String(s)) => s,
        _ => {
            let id = format!("urn:uuid:{}", Uuid::new_v4());
            data.storage
                .set_setting("aiHost", &json!(id))
                .map_err(|_| VAULT)?;
            id
        }
    };
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| "Could not start local sign-in.")?;
    let redirect = format!(
        "http://127.0.0.1:{}/auth/callback",
        listener.local_addr().map_err(|_| INVALID)?.port()
    );
    let state = random()?;
    let nonce = random()?;
    let verifier = random()?;
    let challenge = B64.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
    let mut url = reqwest::Url::parse("https://auth.openai.com/api/accounts/authorize")
        .map_err(|_| INVALID)?;
    let prior_id = prior.map(|p| p.client_id.as_str());
    url.query_pairs_mut().extend_pairs([
        ("client_id", prior_id.unwrap_or("dynamic_agent_client")),
        ("ext_agent_host_id", &host),
        ("response_type", "code"),
        ("redirect_uri", &redirect),
        (
            "scope",
            "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
        ),
        ("resource", RESOURCE),
        ("state", &state),
        ("nonce", &nonce),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ]);
    if prior.is_none() {
        url.query_pairs_mut()
            .append_pair("agent_name_hint", "OpenMayl");
    }
    let (code, client) =
        oauth::authorize(app, url, listener, &state, Flow::Chatgpt(prior_id)).await?;
    let http = super::client()?;
    let tokens = json_response(http.post(TOKEN).form(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("client_id", &client),
        ("code_verifier", &verifier),
        ("redirect_uri", &redirect),
        ("resource", RESOURCE),
    ]))
    .await?;
    if !string(&tokens, "scope")?
        .split_whitespace()
        .any(|s| s == SCOPE)
    {
        return Err(DENIED);
    }
    let claims = identity(&http, string(&tokens, "id_token")?, &client, &nonce).await?;
    let sub = string(&claims, "sub")?;
    if prior.is_some_and(|p| p.sub != sub) {
        return Err(SIGN_IN);
    }
    let email = claims["email"].as_str().map(str::to_owned);
    if prior.is_none() {
        profiles.push(Profile {
            id: Uuid::new_v4().to_string(),
            email: email.clone(),
            sub: sub.to_owned(),
            client_id: client.clone(),
        });
        data.storage
            .set_setting(PROFILES, &json!(profiles))
            .map_err(|_| VAULT)?;
    }
    let token = string(&tokens, "access_token")?.to_owned();
    let session = Session {
        email,
        client_id: client,
        refresh: string(&tokens, "refresh_token")?.into(),
        expires: now().saturating_add(tokens["expires_in"].as_u64().unwrap_or(3600)),
    };
    let list = models(&http, &token).await?;
    let model = string(list.first().ok_or(DENIED)?, "id")?.into();
    Ok(Connection {
        id: Uuid::new_v4().to_string(),
        provider: Provider::Chatgpt,
        token,
        model,
        session: Some(session),
    })
}
pub(super) async fn models(http: &Client, token: &str) -> Result<Vec<Value>> {
    let v = json_response(http.get(format!("{RESOURCE}/models")).bearer_auth(token)).await?;
    Ok(v["models"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| {
            let id = model_id(m["slug"].as_str()?).ok()?;
            Some(json!({"id":id,"name":m["display_name"].as_str().unwrap_or(&id)}))
        })
        .collect())
}
pub(super) async fn refresh(http: &Client, c: &mut Connection) -> Result<()> {
    let session = c.session.as_mut().ok_or(SIGN_IN)?;
    if session.expires > now() + 120 {
        return Ok(());
    }
    let tokens = json_response(http.post(TOKEN).form(&[
        ("grant_type", "refresh_token"),
        ("client_id", &session.client_id),
        ("refresh_token", &session.refresh),
        ("resource", RESOURCE),
    ]))
    .await
    .map_err(|_| SIGN_IN)?;
    if let Some(scopes) = tokens["scope"].as_str() {
        if !scopes.split_whitespace().any(|s| s == SCOPE) {
            return Err(DENIED);
        }
    }
    c.token = string(&tokens, "access_token")?.into();
    if let Some(new) = tokens["refresh_token"].as_str() {
        session.refresh = new.to_owned();
    }
    session.expires = now().saturating_add(tokens["expires_in"].as_u64().unwrap_or(3600));
    c.save()
}
pub(super) async fn revoke(s: &Session) -> bool {
    let Ok(http) = client() else { return false };
    http.post("https://auth.openai.com/api/accounts/oauth/revoke")
        .timeout(Duration::from_secs(8))
        .form(&[
            ("token", s.refresh.as_str()),
            ("token_type_hint", "refresh_token"),
            ("client_id", &s.client_id),
        ])
        .send()
        .await
        .is_ok_and(|r| r.status() == 200)
}
pub(super) fn completed(data: &[u8]) -> Result<String> {
    let mut deltas = String::new();
    for line in std::str::from_utf8(data).map_err(|_| INVALID)?.lines() {
        let Some(raw) = line.strip_prefix("data:") else {
            continue;
        };
        let event: Value = serde_json::from_str(raw.trim()).map_err(|_| INVALID)?;
        match event["type"].as_str() {
            Some("response.output_text.delta") => deltas.push_str(string(&event, "delta")?),
            Some("response.completed") => {
                if !deltas.is_empty() {
                    return Ok(deltas);
                }
                return Ok(event["response"]["output"]
                    .as_array()
                    .ok_or(INVALID)?
                    .iter()
                    .filter_map(|item| item["content"].as_array())
                    .flatten()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n"));
            }
            Some("error" | "response.failed" | "response.incomplete") => {
                return Err(
                    "ChatGPT could not complete this request. Check your plan usage or try again.",
                )
            }
            _ => (),
        }
    }
    Err(INVALID)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_nonce_issuer_expiry_subject_and_audience() {
        let good = json!({"iss":"https://auth.openai.com","aud":"client","sub":"subject","exp":now()+60,"nonce":"nonce"});
        assert!(verify_claims(&good, "client", "nonce").is_ok());
        for name in ["iss", "aud", "sub", "exp", "nonce"] {
            let mut bad = good.clone();
            bad[name] = Value::Null;
            assert!(verify_claims(&bad, "client", "nonce").is_err());
        }
    }
    #[test]
    fn incomplete_stream_never_replaces_a_draft() {
        let partial = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hi\"}\r\n\r\n";
        assert!(completed(partial.as_bytes()).is_err());
        assert_eq!(
            completed(format!("{partial}data: {{\"type\":\"response.completed\"}}\n").as_bytes())
                .unwrap(),
            "Hi"
        );
        assert!(
            completed(format!("{partial}data: {{\"type\":\"response.failed\"}}\n").as_bytes())
                .is_err()
        );
    }
}
