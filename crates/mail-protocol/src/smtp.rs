//! SMTP submission via lettre (Tokio1 executor, rustls TLS).
//!
//! Semantics mirror upstream smtp/client.ts: EHLO, STARTTLS required when
//! the server offers it (StartTls mode), MAIL FROM, one RCPT per envelope
//! recipient, DATA with dot-stuffing, QUIT. The Bcc header is stripped
//! from the raw message before DATA (recipients still get it via RCPT).
//!
//! lettre 0.11 supports XOAUTH2 natively (Mechanism::Xoauth2 with the
//! access token as the Credentials secret), so no hand-rolled session is
//! needed. Require every RCPT to succeed before DATA. The outbox tracks
//! delivery per message, so a partial send cannot be retried safely.

use crate::error::{ProtocolError, Result};
use crate::imap::AuthSecret;
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{AsyncSmtpConnection, TlsParameters};
use lettre::transport::smtp::commands::{Data, Mail, Rcpt};
use lettre::transport::smtp::extension::{ClientId, Extension, MailBodyParameter, MailParameter};
use lettre::{Address, AsyncSmtpTransport, Tokio1Executor};
use std::str::FromStr;
use std::time::Duration;

/// How the SMTP connection is secured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpSecurity {
    /// Implicit TLS (port 465 style).
    Tls,
    /// Plaintext connect, then STARTTLS upgrade.
    StartTls,
    /// Plaintext socket. Refused outside tests; only available to tests
    /// (cfg(test) / greenmail feature) against local test servers.
    #[cfg(any(test, feature = "greenmail"))]
    PlainAllowedForTests,
}

/// Message envelope (distinct from headers: Bcc lives here only).
#[derive(Debug, Clone, Default)]
pub struct Envelope {
    /// MAIL FROM address (bare addr-spec).
    pub from: String,
    /// Primary recipients.
    pub to: Vec<String>,
    /// Cc recipients.
    pub cc: Vec<String>,
    /// Bcc recipients (envelope only; never a header on send).
    pub bcc: Vec<String>,
}

impl Envelope {
    /// All envelope recipients, To + Cc + Bcc in order.
    pub fn recipients(&self) -> Vec<String> {
        let mut all = Vec::new();
        all.extend(self.to.iter().cloned());
        all.extend(self.cc.iter().cloned());
        all.extend(self.bcc.iter().cloned());
        all
    }
}

/// Outcome of a successful submission.
#[derive(Debug, Clone, Default)]
pub struct SendReport {
    /// Recipients the server accepted (all of them on success; see the
    /// module note on lettre per-recipient reporting).
    pub accepted: Vec<String>,
    /// Recipients the server refused, when known.
    pub rejected: Vec<String>,
    /// Server reply text for the DATA completion.
    pub message: String,
}

/// Error type for one SMTP submission attempt. Recipient-level replies
/// are kept structured so callers can tell permanent 5xx rejections
/// (never retry the same envelope automatically) from transient 4xx
/// rejections (retryable) and from protocol/transport failures.
#[derive(Debug, thiserror::Error)]
pub enum SmtpSendError {
    /// One or more recipients were permanently rejected (5xx reply to
    /// RCPT). The envelope is aborted before DATA (all-or-nothing), and
    /// every rejected address is named here for the UI.
    #[error("recipients rejected permanently: {}; {message}", rejected.join(", "))]
    PermanentRecipientRejection {
        /// Rejected recipient addresses, in envelope order.
        rejected: Vec<String>,
        /// Server reply text.
        message: String,
    },
    /// One or more recipients were temporarily rejected (4xx reply to
    /// RCPT). The envelope is aborted before DATA; the send is
    /// retryable later.
    #[error("recipients temporarily rejected: {}; {message}", rejected.join(", "))]
    TransientRecipientRejection {
        /// Rejected recipient addresses, in envelope order.
        rejected: Vec<String>,
        /// Server reply text.
        message: String,
    },
    /// Any other protocol/transport failure, mapped with the same
    /// definite-vs-ambiguous classification as before.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
}

/// Removes the Bcc header from a raw RFC 5322 message (upstream
/// stripBccHeader in smtp/client.ts). Continuation lines of a kept header
/// are preserved; continuation lines of a removed Bcc header are removed
/// with it (otherwise a folded Bcc list would leak into the preceding
/// header). Only the header block before the blank line is touched; the
/// body bytes are passed through verbatim.
pub fn strip_bcc_header(raw: &[u8]) -> Vec<u8> {
    let split = find_subslice(raw, b"\r\n\r\n").or_else(|| find_subslice(raw, b"\n\n"));
    let Some(split) = split else {
        return raw.to_vec();
    };
    let (header_bytes, body) = raw.split_at(split);
    let headers = String::from_utf8_lossy(header_bytes);
    let mut kept: Vec<&str> = Vec::new();
    let mut dropping = false;
    for raw_line in headers.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let is_continuation = line.starts_with(' ') || line.starts_with('\t');
        if is_continuation {
            if !dropping {
                kept.push(line);
            }
            continue;
        }
        dropping = line
            .get(..4)
            .is_some_and(|name| name.eq_ignore_ascii_case("bcc:"));
        if !dropping {
            kept.push(line);
        }
    }
    let mut out = kept.join("\r\n").into_bytes();
    out.extend_from_slice(body);
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Sends one message. raw_mime must be a complete RFC 5322 message; any
/// Bcc header it contains is stripped before transmission while the
/// envelope recipients (including Bcc) are used for RCPT TO.
///
/// All-or-nothing envelope: every recipient must be accepted by RCPT
/// before DATA is issued (`allow_partial_recipients(false)` semantics).
/// Recipient RCPT replies are collected individually so a permanent 5xx
/// rejection is reported with the rejected address(es) instead of one
/// opaque error, while a transient 4xx remains retryable.
pub async fn send(
    host: &str,
    port: u16,
    security: SmtpSecurity,
    username: &str,
    secret: &AuthSecret,
    envelope: &Envelope,
    raw_mime: &[u8],
) -> std::result::Result<SendReport, SmtpSendError> {
    let recipients = envelope.recipients();
    if recipients.is_empty() {
        return Err(SmtpSendError::Protocol(ProtocolError::InvalidInput(
            "at least one recipient is required".to_string(),
        )));
    }
    let stripped = strip_bcc_header(raw_mime);

    let (credentials, mechanisms) = match secret {
        AuthSecret::Password(password) => (
            Credentials::new(username.to_string(), password.clone()),
            vec![Mechanism::Plain, Mechanism::Login],
        ),
        AuthSecret::OAuth2(token) => (
            Credentials::new(username.to_string(), token.clone()),
            vec![Mechanism::Xoauth2],
        ),
    };

    let from_addr = Address::from_str(&envelope.from).map_err(|err| {
        SmtpSendError::Protocol(ProtocolError::InvalidInput(format!(
            "invalid from address: {}",
            err
        )))
    })?;
    let mut to_addrs: Vec<(String, Address)> = Vec::new();
    for recipient in &recipients {
        let addr = Address::from_str(recipient).map_err(|err| {
            SmtpSendError::Protocol(ProtocolError::InvalidInput(format!(
                "invalid recipient {}: {}",
                recipient, err
            )))
        })?;
        to_addrs.push((recipient.clone(), addr));
    }

    let hello = ClientId::default();
    let timeout = Some(Duration::from_secs(30));
    let mut conn = connect_for_send(host, port, security, &hello, timeout).await?;
    if let Err(err) = conn.auth(&mechanisms, &credentials).await {
        conn.abort().await;
        return Err(SmtpSendError::Protocol(map_smtp_error_before_data(err)));
    }

    // MAIL FROM, preserving the ESMTP requirements lettre checked.
    let mut mail_options: Vec<MailParameter> = Vec::new();
    if to_addrs
        .iter()
        .any(|(_, addr)| !addr.to_string().is_ascii())
    {
        if !conn.server_info().supports_feature(Extension::SmtpUtfEight) {
            conn.abort().await;
            return Err(SmtpSendError::Protocol(ProtocolError::Rejected(
                "Envelope contains non-ascii chars but server does not support SMTPUTF8"
                    .to_string(),
            )));
        }
        mail_options.push(MailParameter::SmtpUtfEight);
    }
    if !stripped.is_ascii() {
        if !conn.server_info().supports_feature(Extension::EightBitMime) {
            conn.abort().await;
            return Err(SmtpSendError::Protocol(ProtocolError::Rejected(
                "Message contains non-ascii chars but server does not support 8BITMIME".to_string(),
            )));
        }
        mail_options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
    }
    if let Err(err) = conn
        .command(Mail::new(Some(from_addr.clone()), mail_options))
        .await
    {
        conn.abort().await;
        return Err(SmtpSendError::Protocol(map_smtp_error_before_data(err)));
    }

    // One RCPT per envelope recipient. Collect every recipient-level
    // rejection so the error can name all of them, but never issue DATA
    // unless every recipient was accepted (all-or-nothing envelope).
    let mut permanent_rejected: Vec<(String, String)> = Vec::new();
    let mut transient_rejected: Vec<(String, String)> = Vec::new();
    for (recipient, addr) in &to_addrs {
        match conn.command(Rcpt::new(addr.clone(), Vec::new())).await {
            Ok(_) => {}
            Err(err) if err.is_permanent() => {
                permanent_rejected.push((recipient.clone(), err.to_string()));
            }
            Err(err) if err.is_transient() => {
                transient_rejected.push((recipient.clone(), err.to_string()));
            }
            Err(err) => {
                conn.abort().await;
                if !permanent_rejected.is_empty() {
                    let (rejected, message) = rejection_detail(&permanent_rejected);
                    return Err(SmtpSendError::PermanentRecipientRejection { rejected, message });
                }
                if !transient_rejected.is_empty() {
                    let (rejected, message) = rejection_detail(&transient_rejected);
                    return Err(SmtpSendError::TransientRecipientRejection { rejected, message });
                }
                return Err(SmtpSendError::Protocol(map_smtp_error_before_data(err)));
            }
        }
    }
    if !permanent_rejected.is_empty() {
        conn.abort().await;
        let (rejected, message) = rejection_detail(&permanent_rejected);
        return Err(SmtpSendError::PermanentRecipientRejection { rejected, message });
    }
    if !transient_rejected.is_empty() {
        conn.abort().await;
        let (rejected, message) = rejection_detail(&transient_rejected);
        return Err(SmtpSendError::TransientRecipientRejection { rejected, message });
    }

    if let Err(err) = conn.command(Data).await {
        conn.abort().await;
        return Err(SmtpSendError::Protocol(map_smtp_error_before_data(err)));
    }
    let response = match conn.message(&stripped).await {
        Ok(response) => response,
        Err(err) => {
            conn.abort().await;
            return Err(SmtpSendError::Protocol(map_smtp_error(err)));
        }
    };
    let message = response.message().collect::<Vec<_>>().join(" ");
    let _ = conn.quit().await;
    Ok(SendReport {
        accepted: recipients,
        rejected: Vec::new(),
        message,
    })
}

fn rejection_detail(rejected: &[(String, String)]) -> (Vec<String>, String) {
    let addresses = rejected
        .iter()
        .map(|(address, _)| address.clone())
        .collect::<Vec<_>>();
    let message = rejected
        .iter()
        .map(|(address, reply)| format!("{address}: {reply}"))
        .collect::<Vec<_>>()
        .join("; ");
    (addresses, message)
}

async fn connect_for_send(
    host: &str,
    port: u16,
    security: SmtpSecurity,
    hello: &ClientId,
    timeout: Option<Duration>,
) -> std::result::Result<AsyncSmtpConnection, SmtpSendError> {
    // Every failure here is pre-DATA by construction (no envelope has
    // been issued), so connection-kind errors are definite refusals.
    let connect = |tls: Option<TlsParameters>| {
        AsyncSmtpConnection::connect_tokio1((host, port), timeout, hello, tls, None)
    };
    match security {
        SmtpSecurity::Tls => {
            let tls = TlsParameters::new(host.to_string()).map_err(map_smtp_error_before_data)?;
            connect(Some(tls))
                .await
                .map_err(|err| SmtpSendError::Protocol(map_smtp_error_before_data(err)))
        }
        SmtpSecurity::StartTls => {
            let tls = TlsParameters::new(host.to_string()).map_err(map_smtp_error_before_data)?;
            let mut conn = connect(None)
                .await
                .map_err(|err| SmtpSendError::Protocol(map_smtp_error_before_data(err)))?;
            if let Err(err) = conn.starttls(tls, hello).await {
                conn.abort().await;
                return Err(SmtpSendError::Protocol(map_smtp_error_before_data(err)));
            }
            Ok(conn)
        }
        #[cfg(any(test, feature = "greenmail"))]
        SmtpSecurity::PlainAllowedForTests => connect(None)
            .await
            .map_err(|err| SmtpSendError::Protocol(map_smtp_error_before_data(err))),
    }
}

/// Explicit server replies (structured lettre kinds only): 535 is auth,
/// transient 4xx is retryable-not-accepted, permanent 5xx can never
/// succeed unchanged and must wait for the user.
fn map_smtp_reply_error(err: &lettre::transport::smtp::Error, text: String) -> ProtocolError {
    let is_auth_rejected = err
        .status()
        .map(|code| code.to_string() == "535")
        .unwrap_or(false);
    if is_auth_rejected {
        ProtocolError::Auth(text)
    } else if err.is_transient() {
        ProtocolError::Rejected(text)
    } else {
        ProtocolError::PermanentRejected(text)
    }
}

fn map_smtp_error(err: lettre::transport::smtp::Error) -> ProtocolError {
    let text = err.to_string();
    // Structured classification ONLY, from lettre's error Kind via its
    // predicates — never from message substrings (phase-blind text
    // matching misclassifies both ways: a plain "554" reply has no
    // marker words, and DATA-phase TLS/auth wording would look
    // "definite" while the message may already be accepted).
    //
    // Definite (message known NOT accepted => ProtocolError::Rejected,
    // or Auth for 535; permanent 5xx => PermanentRejected):
    // - Transient/Permanent: the server answered a command with an
    //   explicit 4xx/5xx. For DATA that means the block was refused,
    //   not queued; accepting requires a 250 after the terminator.
    // - Tls: handshake failure happens before DATA.
    // - Client: internal client error before acceptance.
    // Ambiguous (=> ProtocolError::Connection, callers must assume the
    // message MAY have been delivered):
    // - Connection/Network kinds (no predicate; the default), timeouts,
    //   transport shutdown, and Response (unparseable reply, phase
    //   unknown). This mapping is only sound once the DATA body has
    //   been sent; pre-DATA phases use map_smtp_error_before_data.
    if err.is_transient() || err.is_permanent() {
        map_smtp_reply_error(&err, text)
    } else if err.is_tls() || err.is_client() {
        ProtocolError::Rejected(text)
    } else {
        ProtocolError::Connection(text)
    }
}

/// Phase-aware mapping for failures BEFORE the DATA body is sent
/// (connect/EHLO/TLS, AUTH, MAIL FROM, RCPT, DATA command). At these
/// points the server cannot have accepted the message — DATA was
/// never issued — so even connection-kind failures (refused, DNS,
/// connect timeout, transport shutdown) are definite not-accepted
/// and safe to retry automatically. Only an explicit 5xx reply is
/// permanent; everything else here is retryable. Phase, not text,
/// carries the evidence.
fn map_smtp_error_before_data(err: lettre::transport::smtp::Error) -> ProtocolError {
    let text = err.to_string();
    if err.is_transient() || err.is_permanent() {
        map_smtp_reply_error(&err, text)
    } else {
        ProtocolError::Rejected(text)
    }
}

/// Verifies the SMTP endpoint is reachable and TLS works.
///
/// Credential validation happens at send time on purpose: lettre has no
/// AUTH-only API, and sending a probe message would be worse. The IMAP side
/// of the connection test validates credentials; this call validates the
/// submission path (connect + EHLO + TLS).
pub async fn test_connection(host: &str, port: u16, security: SmtpSecurity) -> Result<()> {
    let builder = match security {
        SmtpSecurity::Tls => {
            AsyncSmtpTransport::<Tokio1Executor>::relay(host).map_err(map_smtp_error)?
        }
        SmtpSecurity::StartTls => {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host).map_err(map_smtp_error)?
        }
        #[cfg(any(test, feature = "greenmail"))]
        SmtpSecurity::PlainAllowedForTests => {
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host.to_string())
        }
    };
    let mailer: AsyncSmtpTransport<Tokio1Executor> = builder
        .port(port)
        .timeout(Some(Duration::from_secs(20)))
        .build();
    mailer
        .test_connection()
        .await
        .map_err(map_smtp_error)
        .and_then(|ok| {
            if ok {
                Ok(())
            } else {
                Err(ProtocolError::Command(
                    "SMTP server rejected the connection".to_string(),
                ))
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn refused_recipient_aborts_before_data() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut lines = BufReader::new(reader).lines();
            writer.write_all(b"220 localhost ready\r\n").await.unwrap();
            let mut recipients = 0;
            while let Some(line) = lines.next_line().await.unwrap() {
                let reply = match line.split_whitespace().next().unwrap() {
                    "EHLO" => "250-localhost\r\n250 AUTH PLAIN\r\n",
                    "AUTH" => "235 authenticated\r\n",
                    "MAIL" => "250 ok\r\n",
                    "RCPT" => {
                        recipients += 1;
                        if recipients == 1 {
                            "250 ok\r\n"
                        } else {
                            "550 unknown recipient\r\n"
                        }
                    }
                    "QUIT" => {
                        writer.write_all(b"221 bye\r\n").await.unwrap();
                        break;
                    }
                    "DATA" => panic!("attempted partial delivery"),
                    _ => panic!("unexpected SMTP command"),
                };
                writer.write_all(reply.as_bytes()).await.unwrap();
            }
            assert_eq!(recipients, 2);
        });
        let envelope = Envelope {
            from: "sender@example.test".into(),
            to: vec!["first@example.test".into()],
            bcc: vec!["second@example.test".into()],
            ..Default::default()
        };
        let result = send(
            "127.0.0.1",
            port,
            SmtpSecurity::PlainAllowedForTests,
            "local",
            &AuthSecret::Password("fixture".into()),
            &envelope,
            b"Subject: test\r\n\r\nbody\r\n",
        )
        .await;
        server.await.unwrap();
        match result {
            Err(SmtpSendError::PermanentRecipientRejection { rejected, message }) => {
                assert_eq!(rejected, vec!["second@example.test".to_string()]);
                assert!(message.contains("second@example.test"), "{message}");
            }
            other => panic!("expected permanent recipient rejection, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn transient_recipient_rejection_is_classified_retryable() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut lines = BufReader::new(reader).lines();
            writer.write_all(b"220 localhost ready\r\n").await.unwrap();
            while let Some(line) = lines.next_line().await.unwrap() {
                let reply = match line.split_whitespace().next().unwrap() {
                    "EHLO" => "250-localhost\r\n250 AUTH PLAIN\r\n",
                    "AUTH" => "235 authenticated\r\n",
                    "MAIL" => "250 ok\r\n",
                    "RCPT" => "450 try again later\r\n",
                    "DATA" => panic!("must not issue DATA after recipient rejection"),
                    "QUIT" => {
                        writer.write_all(b"221 bye\r\n").await.unwrap();
                        break;
                    }
                    _ => panic!("unexpected SMTP command: {line}"),
                };
                writer.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let envelope = Envelope {
            from: "sender@example.test".into(),
            to: vec!["slow@example.test".into()],
            ..Default::default()
        };
        let result = send(
            "127.0.0.1",
            port,
            SmtpSecurity::PlainAllowedForTests,
            "local",
            &AuthSecret::Password("fixture".into()),
            &envelope,
            b"Subject: test\r\n\r\nbody\r\n",
        )
        .await;
        server.await.unwrap();
        match result {
            Err(SmtpSendError::TransientRecipientRejection { rejected, message }) => {
                assert_eq!(rejected, vec!["slow@example.test".to_string()]);
                assert!(message.contains("450"), "{message}");
            }
            other => panic!("expected transient recipient rejection, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn accepted_send_completes_data_and_reports_recipients() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut lines = BufReader::new(reader).lines();
            writer.write_all(b"220 localhost ready\r\n").await.unwrap();
            while let Some(line) = lines.next_line().await.unwrap() {
                let reply = match line.split_whitespace().next().unwrap() {
                    "EHLO" => "250-localhost\r\n250 AUTH PLAIN\r\n",
                    "AUTH" => "235 authenticated\r\n",
                    "MAIL" => "250 ok\r\n",
                    "RCPT" => "250 ok\r\n",
                    "DATA" => {
                        writer.write_all(b"354 go ahead\r\n").await.unwrap();
                        let mut body = String::new();
                        while let Some(part) = lines.next_line().await.unwrap() {
                            body.push_str(&part);
                            body.push('\n');
                            if part == "." {
                                break;
                            }
                        }
                        assert!(body.contains("Subject: test"), "{body}");
                        writer.write_all(b"250 queued as 1\r\n").await.unwrap();
                        continue;
                    }
                    "QUIT" => {
                        writer.write_all(b"221 bye\r\n").await.unwrap();
                        break;
                    }
                    _ => panic!("unexpected SMTP command: {line}"),
                };
                writer.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let envelope = Envelope {
            from: "sender@example.test".into(),
            to: vec!["first@example.test".into()],
            bcc: vec!["second@example.test".into()],
            ..Default::default()
        };
        let result = send(
            "127.0.0.1",
            port,
            SmtpSecurity::PlainAllowedForTests,
            "local",
            &AuthSecret::Password("fixture".into()),
            &envelope,
            b"Subject: test\r\n\r\nbody\r\n",
        )
        .await
        .expect("accepted send");
        server.await.unwrap();
        assert_eq!(
            result.accepted,
            vec![
                "first@example.test".to_string(),
                "second@example.test".to_string()
            ]
        );
        assert!(result.message.contains("queued as 1"), "{}", result.message);
    }

    #[test]
    fn strip_bcc_drops_header_keeps_body_and_envelope_recipients_stay() {
        let raw = "From: a@example.com\r\nTo: b@example.com\r\nBcc: hidden@example.com\r\nSubject: hi\r\n\r\nBody mentioning Bcc: not a header\r\n";
        let stripped = strip_bcc_header(raw.as_bytes());
        let text = String::from_utf8(stripped).expect("utf8");
        assert!(
            !text.contains("hidden@example.com"),
            "bcc address must not leak: {}",
            text
        );
        assert!(text.contains("Subject: hi"), "{}", text);
        assert!(
            text.contains("Body mentioning Bcc:"),
            "body untouched: {}",
            text
        );
        let envelope = Envelope {
            from: "a@example.com".to_string(),
            to: vec!["b@example.com".to_string()],
            cc: Vec::new(),
            bcc: vec!["hidden@example.com".to_string()],
        };
        assert_eq!(
            envelope.recipients(),
            vec![
                "b@example.com".to_string(),
                "hidden@example.com".to_string()
            ]
        );
    }

    #[test]
    fn strip_bcc_drops_folded_continuation_lines() {
        let raw = "From: a@example.com\r\nTo: b@example.com\r\nBcc: one@example.com,\r\n two@example.com,\r\n\tthree@example.com\r\nSubject: hi\r\n there\r\n\r\nbody\r\n";
        let text = String::from_utf8(strip_bcc_header(raw.as_bytes())).expect("utf8");
        assert_eq!(
            text,
            "From: a@example.com\r\nTo: b@example.com\r\nSubject: hi\r\n there\r\n\r\nbody\r\n"
        );
    }

    #[test]
    fn strip_bcc_passes_non_utf8_body_bytes_through() {
        let mut raw = b"From: a@x\r\nBcc: h@y\r\n\r\n".to_vec();
        raw.extend_from_slice(&[0xff, 0xfe, b'o', b'k']);
        let stripped = strip_bcc_header(&raw);
        assert_eq!(stripped, b"From: a@x\r\n\r\n\xff\xfeok".to_vec());
    }

    #[tokio::test]
    async fn connection_refused_before_data_is_definite_not_accepted() {
        use tokio::net::TcpListener;

        // Reserve then release a port so connects are refused.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let envelope = Envelope {
            from: "sender@example.test".into(),
            to: vec!["first@example.test".into()],
            ..Default::default()
        };
        let result = send(
            "127.0.0.1",
            port,
            SmtpSecurity::PlainAllowedForTests,
            "local",
            &AuthSecret::Password("fixture".into()),
            &envelope,
            b"Subject: test\r\n\r\nbody\r\n",
        )
        .await;
        match result {
            Err(SmtpSendError::Protocol(ProtocolError::Rejected(_))) => {}
            other => panic!("expected definite not-accepted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn drop_after_data_body_is_ambiguous() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut lines = BufReader::new(reader).lines();
            writer.write_all(b"220 localhost ready\r\n").await.unwrap();
            let mut in_data = false;
            while let Some(line) = lines.next_line().await.unwrap() {
                if in_data {
                    if line == "." {
                        break;
                    }
                    continue;
                }
                let reply = match line.split_whitespace().next().unwrap_or("") {
                    "EHLO" => "250-localhost\r\n250 AUTH PLAIN\r\n",
                    "AUTH" => "235 authenticated\r\n",
                    "MAIL" => "250 ok\r\n",
                    "RCPT" => "250 ok\r\n",
                    "DATA" => {
                        in_data = true;
                        "354 go ahead\r\n"
                    }
                    _ => "250 ok\r\n",
                };
                writer.write_all(reply.as_bytes()).await.unwrap();
            }
            // Close without the post-terminator 250: acceptance unknown.
        });
        let envelope = Envelope {
            from: "sender@example.test".into(),
            to: vec!["first@example.test".into()],
            ..Default::default()
        };
        let result = send(
            "127.0.0.1",
            port,
            SmtpSecurity::PlainAllowedForTests,
            "local",
            &AuthSecret::Password("fixture".into()),
            &envelope,
            b"Subject: test\r\n\r\nbody\r\n",
        )
        .await;
        let _ = server.await;
        match result {
            Err(SmtpSendError::Protocol(ProtocolError::Connection(_))) => {}
            Ok(_) => panic!("closed-before-250 must not report success"),
            other => panic!("expected ambiguous connection error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn permanent_data_rejection_is_permanent() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = socket.into_split();
            let mut lines = BufReader::new(reader).lines();
            writer.write_all(b"220 localhost ready\r\n").await.unwrap();
            while let Some(line) = lines.next_line().await.unwrap() {
                let reply = match line.split_whitespace().next().unwrap() {
                    "EHLO" => "250-localhost\r\n250 AUTH PLAIN\r\n",
                    "AUTH" => "235 authenticated\r\n",
                    "MAIL" => "250 ok\r\n",
                    "RCPT" => "250 ok\r\n",
                    "DATA" => "554 message refused\r\n",
                    "QUIT" => {
                        writer.write_all(b"221 bye\r\n").await.unwrap();
                        break;
                    }
                    _ => "250 ok\r\n",
                };
                writer.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let envelope = Envelope {
            from: "sender@example.test".into(),
            to: vec!["first@example.test".into()],
            ..Default::default()
        };
        let result = send(
            "127.0.0.1",
            port,
            SmtpSecurity::PlainAllowedForTests,
            "local",
            &AuthSecret::Password("fixture".into()),
            &envelope,
            b"Subject: test\r\n\r\nbody\r\n",
        )
        .await;
        let _ = server.await;
        match result {
            Err(SmtpSendError::Protocol(ProtocolError::PermanentRejected(text))) => {
                assert!(text.contains("554"), "{text}");
            }
            Ok(_) => panic!("554 DATA must not report success"),
            other => panic!("expected permanent rejection, got {other:?}"),
        }
    }

    #[test]
    fn strip_bcc_handles_lf_only_and_no_headers() {
        let stripped = strip_bcc_header(b"From: a@x\nBcc: h@y\n\nbody\n");
        let text = String::from_utf8(stripped).expect("utf8");
        assert!(!text.contains("h@y"), "{}", text);
        let plain = strip_bcc_header(b"no headers here");
        assert_eq!(plain, b"no headers here".to_vec());
    }
}
