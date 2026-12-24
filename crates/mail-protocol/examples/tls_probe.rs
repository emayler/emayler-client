//! Step-isolated connection probe against a real IMAPS server.

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[tokio::main]
async fn main() {
    let host = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "imap.emayler.com".into());
    let port: u16 = std::env::args()
        .nth(2)
        .and_then(|p| p.parse().ok())
        .unwrap_or(993);
    let t = |label: String| println!("[{:?}] {}", std::time::Instant::now(), label);

    let tcp0 = std::time::Instant::now();
    let stream = TcpStream::connect((host.as_str(), port))
        .await
        .expect("tcp connect");
    t(format!("TCP connected in {:?}", tcp0.elapsed()));

    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .expect("versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_name = rustls::pki_types::ServerName::try_from(host.clone()).expect("server name");
    let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config));
    let tls0 = std::time::Instant::now();
    let mut tls = connector
        .connect(server_name, stream)
        .await
        .expect("tls handshake");
    t(format!("TLS handshake done in {:?}", tls0.elapsed()));

    let mut buf = vec![0u8; 4096];
    match tokio::time::timeout(Duration::from_secs(10), tls.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => t(format!(
            "GREETING ({} bytes): {:?}",
            n,
            String::from_utf8_lossy(&buf[..n.min(120)])
        )),
        Ok(Ok(_)) => t("GREETING empty (0 bytes)".into()),
        Ok(Err(e)) => t(format!("GREETING read error: {e}")),
        Err(_) => t("GREETING read TIMEOUT".into()),
    }

    let w0 = std::time::Instant::now();
    tls.write_all(
        b"A1 CAPABILITY
",
    )
    .await
    .expect("write cap");
    tls.flush().await.expect("flush");
    buf.clear();
    buf.resize(4096, 0);
    match tokio::time::timeout(Duration::from_secs(10), tls.read(&mut buf)).await {
        Ok(Ok(n)) if n > 0 => t(format!(
            "CAP reply ({} bytes, {:?}): {:?}",
            n,
            w0.elapsed(),
            String::from_utf8_lossy(&buf[..n.min(200)])
        )),
        Ok(Ok(_)) => t("CAP reply EMPTY".into()),
        Ok(Err(e)) => t(format!("CAP read error: {e}")),
        Err(_) => t("CAP read TIMEOUT".into()),
    }

    // async-imap path (fresh stream)
    let stream2 = TcpStream::connect((host.as_str(), port))
        .await
        .expect("tcp2");
    let tls2 = connector
        .connect(
            rustls::pki_types::ServerName::try_from(host.clone()).unwrap(),
            stream2,
        )
        .await
        .expect("tls2");
    t("second TLS stream ready; async-imap Client::new...".into());
    let imap0 = std::time::Instant::now();
    let client = async_imap::Client::new(tls2);
    t(format!(
        "async-imap Client::new (sync) in {:?}",
        imap0.elapsed()
    ));
    let user = std::env::var("PROBE_USER").unwrap_or_default();
    let pass = std::env::var("PROBE_PASS").unwrap_or_default();
    let mut session = match client.login(user, pass).await {
        Ok(s) => {
            t("LOGIN ok".into());
            s
        }
        Err(e) => {
            t(format!("LOGIN error: {e:?}"));
            return;
        }
    };
    let list_result = session.list(Some(""), Some("*")).await;
    match list_result {
        Ok(mut stream) => {
            use futures::StreamExt;
            let mut n = 0usize;
            while let Some(item) = stream.next().await {
                if let Ok(name) = item {
                    println!("  mailbox: {}", name.name());
                    n += 1;
                }
            }
            t(format!("LIST ok: {n} mailboxes"));
        }
        Err(e) => t(format!("LIST error: {e:?}")),
    }
}
