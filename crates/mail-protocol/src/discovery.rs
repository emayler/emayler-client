//! Server autodiscovery -- port of upstream discovery.ts, plus MS
//! autodiscover (task addition) and the Yandex/Proton presets.
//!
//! Order: (1) well-known presets by domain, (2) presets by MX host via
//! Cloudflare DoH, (3) Thunderbird autoconfig, (4) MS autodiscover,
//! (5) DNS SRV via DoH, (6) imap./smtp. guess. The first successful stage
//! wins; a Guess and a Manual suggestion are always appended so the UI
//! can still offer manual entry. (Using DoH over HTTPS avoids a native
//! DNS resolver dependency; upstream does the same.)
//!
//! Security: reqwest with rustls only, 5s timeouts. Plaintext
//! (socketType other than SSL/STARTTLS) results are marked insecure and
//! the caller (UI) must warn. Upstream skips plaintext servers entirely;
//! Emayler keeps them (last-resort) but flagged -- see parse_autoconfig_xml.

use crate::error::{ProtocolError, Result};
use std::time::Duration;

/// Transport security for a discovered server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverySecurity {
    /// Implicit TLS.
    Tls,
    /// STARTTLS.
    StartTls,
    /// Plaintext (insecure; UI must warn).
    Plain,
}

/// One discovered server endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSettings {
    /// Hostname.
    pub host: String,
    /// Port.
    pub port: u16,
    /// Transport security.
    pub security: DiscoverySecurity,
    /// True when the endpoint is plaintext (never for Tls/StartTls).
    pub insecure: bool,
}

impl ServerSettings {
    fn new(host: &str, port: u16, security: DiscoverySecurity) -> Self {
        ServerSettings {
            host: host.to_string(),
            port,
            security,
            insecure: matches!(security, DiscoverySecurity::Plain),
        }
    }
}

/// Username convention for the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsernameMode {
    /// Full email address (%EMAILADDRESS%).
    Email,
    /// Local part only (%EMAILLOCALPART%).
    LocalPart,
}

/// OAuth provider preference, when the preset prefers XOAUTH2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OAuthProvider {
    /// Google (Gmail).
    Google,
    /// Microsoft (Outlook).
    Microsoft,
}

/// Where a suggestion came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionSource {
    /// Built-in preset matched by domain.
    Preset,
    /// Built-in preset matched by MX host.
    MxPreset,
    /// Thunderbird autoconfig XML.
    Autoconfig,
    /// MS autodiscover XML.
    MsAutodiscover,
    /// DNS SRV records (RFC 6186).
    Srv,
    /// imap. / smtp. domain guess.
    Guess,
    /// Manual-entry fallback (UI prompts for hosts).
    Manual,
}

/// One ranked discovery result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSuggestion {
    /// Display label (provider name, "Autoconfig", ...).
    pub label: String,
    /// IMAP endpoint.
    pub imap: ServerSettings,
    /// SMTP endpoint.
    pub smtp: ServerSettings,
    /// Provenance of this suggestion.
    pub source: SuggestionSource,
    /// Username convention (%EMAILADDRESS% vs %EMAILLOCALPART%).
    pub username_mode: UsernameMode,
    /// Whether the server saves copies to Sent itself.
    pub server_saves_sent: bool,
    /// Help text (for example app-password guidance).
    pub note: Option<String>,
    /// Help URL, when known.
    pub help_url: Option<String>,
    /// Preferred OAuth provider, when applicable.
    pub oauth_provider: Option<OAuthProvider>,
    /// True when either endpoint is plaintext.
    pub insecure: bool,
}

impl ProviderSuggestion {
    fn finish(mut self) -> Self {
        self.insecure = self.imap.insecure || self.smtp.insecure;
        self
    }
}

struct Preset {
    provider: &'static str,
    domains: &'static [&'static str],
    mx_suffixes: &'static [&'static str],
    imap: (&'static str, u16, DiscoverySecurity),
    smtp: (&'static str, u16, DiscoverySecurity),
    server_saves_sent: bool,
    note: Option<&'static str>,
    help_url: Option<&'static str>,
    oauth: Option<OAuthProvider>,
}

/// Built-in presets. First eight rows are verbatim from upstream
/// discovery.ts PRESETS. Yandex and Proton rows are additions (upstream
/// has none): Yandex uses its standard public mail endpoints; Proton
/// Mail has no direct IMAP -- the row points at the local Proton Mail
/// Bridge proxy and carries the bridge note, with plaintext flagged
/// insecure (even loopback plaintext should be surfaced to the user).
const PRESETS: &[Preset] = &[
    Preset {
        provider: "iCloud",
        domains: &["icloud.com", "me.com", "mac.com"],
        mx_suffixes: &[".mail.icloud.com"],
        imap: ("imap.mail.me.com", 993, DiscoverySecurity::Tls),
        smtp: ("smtp.mail.me.com", 587, DiscoverySecurity::StartTls),
        server_saves_sent: true,
        note: Some("iCloud requires an app-specific password."),
        help_url: Some("https://support.apple.com/en-us/102654"),
        oauth: None,
    },
    Preset {
        provider: "Fastmail",
        domains: &["fastmail.com", "fastmail.fm", "messagingengine.com"],
        mx_suffixes: &[".messagingengine.com"],
        imap: ("imap.fastmail.com", 993, DiscoverySecurity::Tls),
        smtp: ("smtp.fastmail.com", 465, DiscoverySecurity::Tls),
        server_saves_sent: false,
        note: Some("Fastmail requires an app password."),
        help_url: Some("https://www.fastmail.help/hc/en-us/articles/360058752854"),
        oauth: None,
    },
    Preset {
        provider: "Yahoo",
        domains: &["yahoo.com", "ymail.com", "rocketmail.com", "yahoo.co.uk", "yahoo.fr", "yahoo.de"],
        mx_suffixes: &["yahoodns.net"],
        imap: ("imap.mail.yahoo.com", 993, DiscoverySecurity::Tls),
        smtp: ("smtp.mail.yahoo.com", 465, DiscoverySecurity::Tls),
        server_saves_sent: true,
        note: Some("Yahoo requires an app password."),
        help_url: Some("https://help.yahoo.com/kb/SLN15241.html"),
        oauth: None,
    },
    Preset {
        provider: "AOL",
        domains: &["aol.com", "aim.com"],
        mx_suffixes: &[],
        imap: ("imap.aol.com", 993, DiscoverySecurity::Tls),
        smtp: ("smtp.aol.com", 465, DiscoverySecurity::Tls),
        server_saves_sent: true,
        note: Some("AOL requires an app password."),
        help_url: None,
        oauth: None,
    },
    Preset {
        provider: "Zoho",
        domains: &["zoho.com", "zohomail.com"],
        mx_suffixes: &[".zoho.com", ".zoho.eu", ".zoho.in"],
        imap: ("imap.zoho.com", 993, DiscoverySecurity::Tls),
        smtp: ("smtp.zoho.com", 465, DiscoverySecurity::Tls),
        server_saves_sent: false,
        note: None,
        help_url: None,
        oauth: None,
    },
    Preset {
        provider: "GMX",
        domains: &["gmx.com", "gmx.net", "gmx.de"],
        mx_suffixes: &[],
        imap: ("imap.gmx.com", 993, DiscoverySecurity::Tls),
        smtp: ("mail.gmx.com", 587, DiscoverySecurity::StartTls),
        server_saves_sent: false,
        note: None,
        help_url: None,
        oauth: None,
    },
    Preset {
        provider: "Gmail",
        domains: &["gmail.com", "googlemail.com"],
        mx_suffixes: &["google.com", "googlemail.com", ".google.com", ".googlemail.com"],
        imap: ("imap.gmail.com", 993, DiscoverySecurity::Tls),
        smtp: ("smtp.gmail.com", 465, DiscoverySecurity::Tls),
        server_saves_sent: true,
        note: Some("Gmail needs an app password, which requires 2-Step Verification on your Google account."),
        help_url: Some("https://support.google.com/accounts/answer/185833"),
        oauth: Some(OAuthProvider::Google),
    },
    Preset {
        provider: "Outlook",
        domains: &["outlook.com", "hotmail.com", "live.com", "msn.com", "outlook.de", "hotmail.co.uk"],
        mx_suffixes: &[".protection.outlook.com", ".olc.protection.outlook.com"],
        imap: ("outlook.office365.com", 993, DiscoverySecurity::Tls),
        smtp: ("smtp.office365.com", 587, DiscoverySecurity::StartTls),
        server_saves_sent: true,
        note: Some("Outlook.com and Microsoft 365 no longer accept password sign-in, so they cannot be added yet."),
        help_url: None,
        oauth: Some(OAuthProvider::Microsoft),
    },
    Preset {
        provider: "Yandex",
        domains: &["yandex.com", "yandex.ru", "yandex.by", "yandex.kz", "yandex.com.tr"],
        mx_suffixes: &[".yandex.net"],
        imap: ("imap.yandex.com", 993, DiscoverySecurity::Tls),
        smtp: ("smtp.yandex.com", 465, DiscoverySecurity::Tls),
        server_saves_sent: true,
        note: Some("Yandex Mail requires an app password for IMAP."),
        help_url: None,
        oauth: None,
    },
    Preset {
        // Emayler (https://emayler.com) is an optional mail host. Its
        // published server settings: @emayler.email free addresses and
        // custom-domain mailboxes both use these hosts with mailbox
        // email + password credentials. Custom domains reach this row
        // via their MX host (mx1.emayler.com) below.
        provider: "Emayler",
        domains: &["emayler.com", "emayler.email"],
        mx_suffixes: &["emayler.com"],
        imap: ("imap.emayler.com", 993, DiscoverySecurity::Tls),
        smtp: ("smtp.emayler.com", 465, DiscoverySecurity::Tls),
        server_saves_sent: false,
        note: Some(
            "Emayler: enter the email address and mailbox password you already use for Emayler, including custom-domain mailboxes.",
        ),
        help_url: Some("https://emayler.com"),
        oauth: None,
    },
    Preset {
        provider: "Proton Mail (Bridge)",
        domains: &["protonmail.com", "proton.me", "pm.me"],
        mx_suffixes: &[".protonmail.ch", ".proton.me"],
        imap: ("127.0.0.1", 1143, DiscoverySecurity::Plain),
        smtp: ("127.0.0.1", 1025, DiscoverySecurity::Plain),
        server_saves_sent: false,
        note: Some("Proton Mail has no direct IMAP/SMTP. Run Proton Mail Bridge locally and point OpenMayl at 127.0.0.1 (IMAP 1143, SMTP 1025 by default)."),
        help_url: None,
        oauth: None,
    },
];

fn suggestion_from_preset(preset: &Preset, source: SuggestionSource) -> ProviderSuggestion {
    ProviderSuggestion {
        label: preset.provider.to_string(),
        imap: ServerSettings::new(preset.imap.0, preset.imap.1, preset.imap.2),
        smtp: ServerSettings::new(preset.smtp.0, preset.smtp.1, preset.smtp.2),
        source,
        username_mode: UsernameMode::Email,
        server_saves_sent: preset.server_saves_sent,
        note: preset.note.map(str::to_string),
        help_url: preset.help_url.map(str::to_string),
        oauth_provider: preset.oauth,
        insecure: false,
    }
    .finish()
}

fn domain_of(email: &str) -> String {
    email
        .rsplit('@')
        .next()
        .map(|d| d.trim().to_lowercase())
        .unwrap_or_default()
}

fn guess_suggestion(domain: &str, source: SuggestionSource) -> ProviderSuggestion {
    ProviderSuggestion {
        label: if matches!(source, SuggestionSource::Manual) {
            "Manual entry".to_string()
        } else {
            format!("{} (guessed)", domain)
        },
        imap: ServerSettings::new(&format!("imap.{}", domain), 993, DiscoverySecurity::Tls),
        smtp: ServerSettings::new(&format!("smtp.{}", domain), 465, DiscoverySecurity::Tls),
        source,
        username_mode: UsernameMode::Email,
        server_saves_sent: false,
        note: None,
        help_url: None,
        oauth_provider: None,
        insecure: false,
    }
    .finish()
}

/// Result of parsing one autoconfig document (either dialect).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoconfigSettings {
    /// IMAP endpoint.
    pub imap: ServerSettings,
    /// SMTP endpoint.
    pub smtp: ServerSettings,
    /// Username convention from the document, when stated.
    pub username_mode: UsernameMode,
    /// Whether the document says the server saves Sent copies.
    pub server_saves_sent: bool,
}

fn tag_re(tag: &str) -> regex::Regex {
    regex::Regex::new(&format!("<{}>\\s*([^<]*?)\\s*</{}>", tag, tag)).expect("tag regex is valid")
}

fn field(body: &str, name: &str) -> String {
    tag_re(name)
        .captures(body)
        .and_then(|cap| cap.get(1).map(|m| m.as_str().to_string()))
        .unwrap_or_default()
}

fn server_blocks<'a>(xml: &'a str, tag: &str, server_type: &str) -> Vec<&'a str> {
    let re = regex::Regex::new(&format!(
        "<{}[^>]*type=\"{}\"[^>]*>([\\s\\S]*?)</{}>",
        tag, server_type, tag
    ))
    .expect("server block regex is valid");
    re.captures_iter(xml)
        .filter_map(|cap| cap.get(1).map(|m| m.as_str()))
        .collect()
}

struct ParsedServer {
    settings: ServerSettings,
}

fn parse_autoconfig_servers(xml: &str, tag: &str, server_type: &str) -> Vec<ParsedServer> {
    let mut out = Vec::new();
    for body in server_blocks(xml, tag, server_type) {
        let host = field(body, "hostname").to_lowercase();
        let port: u16 = field(body, "port").parse().unwrap_or(0);
        let socket = field(body, "socketType").to_uppercase();
        let security = match socket.as_str() {
            "SSL" => DiscoverySecurity::Tls,
            "STARTTLS" => DiscoverySecurity::StartTls,
            _ => DiscoverySecurity::Plain,
        };
        if host.is_empty() || port == 0 {
            continue;
        }
        out.push(ParsedServer {
            settings: ServerSettings::new(&host, port, security),
        });
    }
    out
}

fn pick_server(servers: &[ParsedServer]) -> Option<ServerSettings> {
    // Upstream pick: first secure entry with a usable port (port 25 is the
    // submission-relay trap in autoconfig docs and is skipped). Emayler
    // extension: if only plaintext entries exist, return the first of
    // those (flagged insecure) rather than failing discovery.
    let usable = |s: &ParsedServer| s.settings.port != 25;
    servers
        .iter()
        .find(|s| usable(s) && !s.settings.insecure)
        .or_else(|| servers.iter().find(|s| usable(s)))
        .map(|s| s.settings.clone())
}

/// Parses a Thunderbird autoconfig XML document (upstream parseAutoconfig).
/// Pure function (unit-tested with fixture XML). Plaintext socketTypes
/// produce insecure settings instead of being dropped (see module docs).
pub fn parse_autoconfig_xml(xml: &str) -> Option<AutoconfigSettings> {
    let imap_servers = parse_autoconfig_servers(xml, "incomingServer", "imap");
    let smtp_servers = parse_autoconfig_servers(xml, "outgoingServer", "smtp");
    let imap = pick_server(&imap_servers)?;
    let smtp = pick_server(&smtp_servers)?;
    let username_mode = imap_servers
        .iter()
        .find(|s| s.settings.host == imap.host && s.settings.port == imap.port)
        .and_then(|_| {
            // Re-read the username field of the winning block.
            server_blocks(xml, "incomingServer", "imap")
                .into_iter()
                .find(|body| {
                    field(body, "hostname").eq_ignore_ascii_case(&imap.host)
                        && field(body, "port").parse::<u16>().unwrap_or(0) == imap.port
                })
                .map(|body| field(body, "username"))
        })
        .map(|username| {
            if username.contains("%EMAILLOCALPART%") {
                UsernameMode::LocalPart
            } else {
                UsernameMode::Email
            }
        })
        .unwrap_or(UsernameMode::Email);
    Some(AutoconfigSettings {
        imap,
        smtp,
        username_mode,
        server_saves_sent: false,
    })
}

/// Parses an MS autodiscover response (minimal, namespace-agnostic).
/// Looks for Protocol blocks with Type IMAP/SMTP (or POP-less variants).
/// Pure function (unit-tested with fixture XML).
pub fn parse_ms_autodiscover_xml(xml: &str) -> Option<AutoconfigSettings> {
    let protocol_re = regex::Regex::new(r"(?s)<Protocol>(.*?)</Protocol>").ok()?;
    let mut imap: Option<ServerSettings> = None;
    let mut smtp: Option<ServerSettings> = None;
    for cap in protocol_re.captures_iter(xml) {
        let body = cap.get(1)?.as_str();
        let kind = field(body, "Type").to_uppercase();
        let host = field(body, "Server").to_lowercase();
        let port: u16 = field(body, "Port").parse().unwrap_or(0);
        if host.is_empty() || port == 0 {
            continue;
        }
        let ssl = field(body, "SSL").to_lowercase();
        let security = if matches!(ssl.as_str(), "on" | "true" | "1") {
            DiscoverySecurity::Tls
        } else if port == 587 {
            DiscoverySecurity::StartTls
        } else {
            DiscoverySecurity::Plain
        };
        let settings = ServerSettings::new(&host, port, security);
        match kind.as_str() {
            "IMAP" if imap.is_none() => imap = Some(settings),
            "SMTP" if smtp.is_none() => smtp = Some(settings),
            _ => {}
        }
    }
    Some(AutoconfigSettings {
        imap: imap?,
        smtp: smtp?,
        username_mode: UsernameMode::Email,
        server_saves_sent: false,
    })
}

fn doh_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|err| ProtocolError::Connection(err.to_string()))
}

async fn doh_query(client: &reqwest::Client, name: &str, record_type: &str) -> Vec<String> {
    let url = format!(
        "https://cloudflare-dns.com/dns-query?name={}&type={}",
        urlencoding_component(name),
        urlencoding_component(record_type)
    );
    let Ok(response) = client
        .get(&url)
        .header("accept", "application/dns-json")
        .send()
        .await
    else {
        return Vec::new();
    };
    if !response.status().is_success() {
        return Vec::new();
    }
    let Ok(body) = response.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    body.get("Answer")
        .and_then(|answers| answers.as_array())
        .map(|answers| {
            answers
                .iter()
                .filter_map(|answer| {
                    answer
                        .get("data")
                        .and_then(|data| data.as_str())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn urlencoding_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{:02X}", byte)),
        }
    }
    out
}

async fn lookup_mx_hosts(client: &reqwest::Client, domain: &str) -> Vec<String> {
    let answers = doh_query(client, domain, "MX").await;
    let mut records: Vec<(u32, String)> = answers
        .iter()
        .filter_map(|data| {
            let mut parts = data.split_whitespace();
            let priority: u32 = parts.next()?.parse().ok()?;
            let host = parts.next()?.trim_end_matches('.').to_lowercase();
            if host.is_empty() {
                None
            } else {
                Some((priority, host))
            }
        })
        .collect();
    records.sort();
    records.into_iter().map(|(_, host)| host).collect()
}

async fn lookup_srv(client: &reqwest::Client, name: &str) -> Option<(String, u16)> {
    let answers = doh_query(client, name, "SRV").await;
    let mut best: Option<(u32, String, u16)> = None;
    for data in &answers {
        let mut parts = data.split_whitespace();
        let priority: u32 = parts
            .next()
            .and_then(|p| p.parse().ok())
            .unwrap_or(u32::MAX);
        let _weight = parts.next();
        let port: u16 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let host = parts
            .next()
            .unwrap_or("")
            .trim_end_matches('.')
            .to_lowercase();
        if host.is_empty() || host == "." || port == 0 {
            continue;
        }
        if best.as_ref().map(|(p, _, _)| priority < *p).unwrap_or(true) {
            best = Some((priority, host, port));
        }
    }
    best.map(|(_, host, port)| (host, port))
}

async fn fetch_text(client: &reqwest::Client, url: &str) -> Option<String> {
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.text().await.ok()
}

async fn try_autoconfig(
    client: &reqwest::Client,
    domain: &str,
    email: &str,
) -> Option<AutoconfigSettings> {
    let urls = [
        format!(
            "https://autoconfig.{}/mail/config-v1.1.xml?emailaddress={}",
            domain,
            urlencoding_component(email)
        ),
        format!(
            "https://{}/.well-known/autoconfig/mail/config-v1.1.xml",
            domain
        ),
        format!("https://autoconfig.thunderbird.net/v1.1/{}", domain),
    ];
    for url in &urls {
        if let Some(text) = fetch_text(client, url).await {
            if let Some(settings) = parse_autoconfig_xml(&text) {
                return Some(settings);
            }
        }
    }
    None
}

async fn try_ms_autodiscover(
    client: &reqwest::Client,
    domain: &str,
    email: &str,
) -> Option<AutoconfigSettings> {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><Autodiscover xmlns=\"http://schemas.microsoft.com/exchange/autodiscover/outlook/requestschema/2006\"><Request><EMailAddress>{}</EMailAddress><AcceptableResponseSchema>http://schemas.microsoft.com/exchange/autodiscover/outlook/responseschema/2006a</AcceptableResponseSchema></Request></Autodiscover>",
        email.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    );
    for path in ["autodiscover.xml", "Autodiscover.xml"] {
        let url = format!("https://autodiscover.{}/autodiscover/{}", domain, path);
        let Ok(response) = client
            .post(&url)
            .header("content-type", "text/xml; charset=utf-8")
            .header("accept", "application/xml")
            .body(body.clone())
            .send()
            .await
        else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        if let Ok(text) = response.text().await {
            if let Some(settings) = parse_ms_autodiscover_xml(&text) {
                return Some(settings);
            }
        }
    }
    None
}

fn suggestion_from_autoconfig(
    settings: AutoconfigSettings,
    source: SuggestionSource,
    label: &str,
) -> ProviderSuggestion {
    ProviderSuggestion {
        label: label.to_string(),
        imap: settings.imap,
        smtp: settings.smtp,
        source,
        username_mode: settings.username_mode,
        server_saves_sent: settings.server_saves_sent,
        note: None,
        help_url: None,
        oauth_provider: None,
        insecure: false,
    }
    .finish()
}

/// Discovers IMAP/SMTP settings for an email address. Returns ranked
/// suggestions (best first); Guess and Manual fallbacks are always last.
pub async fn discover(email: &str) -> Result<Vec<ProviderSuggestion>> {
    let domain = domain_of(email);
    if domain.is_empty() || !email.contains('@') {
        return Err(ProtocolError::InvalidInput(
            "invalid email address".to_string(),
        ));
    }

    let mut suggestions: Vec<ProviderSuggestion> = Vec::new();
    let push_unique = |suggestion: ProviderSuggestion, list: &mut Vec<ProviderSuggestion>| {
        let key = (
            suggestion.imap.host.clone(),
            suggestion.imap.port,
            suggestion.smtp.host.clone(),
            suggestion.smtp.port,
        );
        let exists = list.iter().any(|existing| {
            (
                existing.imap.host.clone(),
                existing.imap.port,
                existing.smtp.host.clone(),
                existing.smtp.port,
            ) == key
        });
        if !exists {
            list.push(suggestion);
        }
    };

    if let Some(preset) = PRESETS
        .iter()
        .find(|preset| preset.domains.contains(&domain.as_str()))
    {
        push_unique(
            suggestion_from_preset(preset, SuggestionSource::Preset),
            &mut suggestions,
        );
    }

    if suggestions.is_empty() {
        let client = doh_client()?;
        let mx_hosts = lookup_mx_hosts(&client, &domain).await;
        if let Some(preset) = PRESETS.iter().find(|preset| {
            !preset.mx_suffixes.is_empty()
                && mx_hosts.iter().any(|host| {
                    preset.mx_suffixes.iter().any(|suffix| {
                        if suffix.strip_prefix('.').is_some() {
                            host.ends_with(suffix)
                        } else {
                            host == *suffix || host.ends_with(&format!(".{}", suffix))
                        }
                    })
                })
        }) {
            push_unique(
                suggestion_from_preset(preset, SuggestionSource::MxPreset),
                &mut suggestions,
            );
        }

        if suggestions.is_empty() {
            if let Some(settings) = try_autoconfig(&client, &domain, email).await {
                push_unique(
                    suggestion_from_autoconfig(
                        settings,
                        SuggestionSource::Autoconfig,
                        "Autoconfig",
                    ),
                    &mut suggestions,
                );
            }
        }
        if suggestions.is_empty() {
            if let Some(settings) = try_ms_autodiscover(&client, &domain, email).await {
                push_unique(
                    suggestion_from_autoconfig(
                        settings,
                        SuggestionSource::MsAutodiscover,
                        "Microsoft autodiscover",
                    ),
                    &mut suggestions,
                );
            }
        }
        if suggestions.is_empty() {
            if let Some(mx_host) = mx_hosts.first() {
                let parts: Vec<&str> = mx_host.split('.').collect();
                if parts.len() >= 2 {
                    let mx_domain = parts[parts.len() - 2..].join(".");
                    if mx_domain != domain {
                        if let Some(settings) = try_autoconfig(&client, &mx_domain, email).await {
                            push_unique(
                                suggestion_from_autoconfig(
                                    settings,
                                    SuggestionSource::Autoconfig,
                                    "Autoconfig (mail provider)",
                                ),
                                &mut suggestions,
                            );
                        }
                    }
                }
            }
        }
        if suggestions.is_empty() {
            let imaps = lookup_srv(&client, &format!("_imaps._tcp.{}", domain)).await;
            let submissions = lookup_srv(&client, &format!("_submissions._tcp.{}", domain)).await;
            let submission = lookup_srv(&client, &format!("_submission._tcp.{}", domain)).await;
            if let (Some((imap_host, imap_port)), Some(smtp)) = (imaps, submissions.or(submission))
            {
                let (smtp_host, smtp_port) = smtp;
                let smtp_security = if smtp_port == 465 {
                    DiscoverySecurity::Tls
                } else {
                    DiscoverySecurity::StartTls
                };
                push_unique(
                    ProviderSuggestion {
                        label: "DNS SRV".to_string(),
                        imap: ServerSettings::new(&imap_host, imap_port, DiscoverySecurity::Tls),
                        smtp: ServerSettings::new(&smtp_host, smtp_port, smtp_security),
                        source: SuggestionSource::Srv,
                        username_mode: UsernameMode::Email,
                        server_saves_sent: false,
                        note: None,
                        help_url: None,
                        oauth_provider: None,
                        insecure: false,
                    }
                    .finish(),
                    &mut suggestions,
                );
            }
        }
    }

    push_unique(
        guess_suggestion(&domain, SuggestionSource::Guess),
        &mut suggestions,
    );
    push_unique(
        guess_suggestion(&domain, SuggestionSource::Manual),
        &mut suggestions,
    );
    Ok(suggestions)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTOCONFIG_FIXTURE: &str = include_str!("../tests/fixtures/autoconfig.xml");
    const MS_FIXTURE: &str = include_str!("../tests/fixtures/ms-autodiscover.xml");

    #[test]
    fn parses_autoconfig_skipping_port25_and_pop() {
        let parsed = parse_autoconfig_xml(AUTOCONFIG_FIXTURE).expect("autoconfig parses");
        assert_eq!(parsed.imap.host, "mail.example.org");
        assert_eq!(parsed.imap.port, 993);
        assert_eq!(parsed.imap.security, DiscoverySecurity::Tls);
        assert_eq!(parsed.smtp.host, "mail.example.org");
        assert_eq!(parsed.smtp.port, 587);
        assert_eq!(parsed.smtp.security, DiscoverySecurity::StartTls);
        assert_eq!(parsed.username_mode, UsernameMode::LocalPart);
        assert!(!parsed.imap.insecure && !parsed.smtp.insecure);
    }

    #[test]
    fn parses_ms_autodiscover_fixture() {
        let parsed = parse_ms_autodiscover_xml(MS_FIXTURE).expect("ms xml parses");
        assert_eq!(parsed.imap.host, "imap.contoso.com");
        assert_eq!(parsed.imap.port, 993);
        assert_eq!(parsed.imap.security, DiscoverySecurity::Tls);
        assert_eq!(parsed.smtp.host, "smtp.contoso.com");
        assert_eq!(parsed.smtp.port, 587);
    }

    #[test]
    fn plaintext_autoconfig_is_kept_but_flagged() {
        let xml = "<clientConfig><emailProvider><incomingServer type=\"imap\"><hostname>mail.plain.example</hostname><port>143</port><socketType>plain</socketType></incomingServer><outgoingServer type=\"smtp\"><hostname>mail.plain.example</hostname><port>587</port><socketType>STARTTLS</socketType></outgoingServer></emailProvider></clientConfig>";
        let parsed = parse_autoconfig_xml(xml).expect("plaintext parses");
        assert!(parsed.imap.insecure);
        assert_eq!(parsed.imap.security, DiscoverySecurity::Plain);
        assert!(!parsed.smtp.insecure);
    }

    #[test]
    fn presets_cover_well_known_domains() {
        let cases: &[(&str, &str)] = &[
            ("a@gmail.com", "Gmail"),
            ("a@googlemail.com", "Gmail"),
            ("a@outlook.com", "Outlook"),
            ("a@hotmail.com", "Outlook"),
            ("a@live.com", "Outlook"),
            ("a@msn.com", "Outlook"),
            ("a@icloud.com", "iCloud"),
            ("a@me.com", "iCloud"),
            ("a@fastmail.com", "Fastmail"),
            ("a@yahoo.com", "Yahoo"),
            ("a@aol.com", "AOL"),
            ("a@zoho.com", "Zoho"),
            ("a@gmx.de", "GMX"),
            ("a@yandex.com", "Yandex"),
            ("a@emayler.com", "Emayler"),
            ("a@emayler.email", "Emayler"),
        ];
        for (email, label) in cases {
            let domain = domain_of(email);
            let preset = PRESETS
                .iter()
                .find(|preset| preset.domains.contains(&domain.as_str()))
                .unwrap_or_else(|| panic!("preset for {}", email));
            assert_eq!(preset.provider, *label, "{}", email);
        }
        let gmail = PRESETS
            .iter()
            .find(|p| p.provider == "Gmail")
            .expect("gmail preset");
        assert_eq!(gmail.imap.0, "imap.gmail.com");
        assert_eq!(gmail.imap.1, 993);
        assert_eq!(gmail.oauth, Some(OAuthProvider::Google));
        let icloud = PRESETS
            .iter()
            .find(|p| p.provider == "iCloud")
            .expect("icloud preset");
        assert_eq!(icloud.smtp.0, "smtp.mail.me.com");
        assert_eq!(icloud.smtp.2, DiscoverySecurity::StartTls);
        let emayler = PRESETS
            .iter()
            .find(|p| p.provider == "Emayler")
            .expect("emayler preset");
        assert_eq!(emayler.imap.0, "imap.emayler.com");
        assert_eq!(emayler.imap.1, 993);
        assert_eq!(emayler.imap.2, DiscoverySecurity::Tls);
        assert_eq!(emayler.smtp.0, "smtp.emayler.com");
        assert_eq!(emayler.smtp.1, 465);
        assert_eq!(emayler.smtp.2, DiscoverySecurity::Tls);
        assert_eq!(emayler.oauth, None);
        // Custom-domain mailboxes are matched by their MX host
        // (mx1.emayler.com).
        assert!(emayler.mx_suffixes.contains(&"emayler.com"));
    }

    #[test]
    fn guess_hosts_follow_domain() {
        let guess = guess_suggestion("example.org", SuggestionSource::Guess);
        assert_eq!(guess.imap.host, "imap.example.org");
        assert_eq!(guess.smtp.host, "smtp.example.org");
        assert_eq!(guess.imap.port, 993);
        assert_eq!(guess.smtp.port, 465);
    }

    #[tokio::test]
    async fn discover_rejects_invalid_email_without_network() {
        assert!(discover("not-an-email").await.is_err());
        assert!(discover("").await.is_err());
    }
}
