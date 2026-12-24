//! Shared GreenMail fixture launcher for integration tests.
//!
//! Spawns the standalone GreenMail jar on offset ports (14143 IMAP /
//! 14025 SMTP by default) so it does not clash with a developer instance
//! on the standard 3025/3143 ports. Ports can be overridden with
//! EMAYL_TEST_IMAP_PORT / EMAYL_TEST_SMTP_PORT; the jar location with
//! EMAYL_GREENMAIL_JAR.

use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A running GreenMail instance (killed on drop).
pub struct GreenMail {
    child: Child,
    /// IMAP port.
    pub imap_port: u16,
    /// SMTP port.
    pub smtp_port: u16,
}

fn free_port_from_env(name: &str, default: u16) -> u16 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn jar_path() -> PathBuf {
    if let Ok(path) = std::env::var("EMAYL_GREENMAIL_JAR") {
        return PathBuf::from(path);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/tools/greenmail-standalone.jar")
}

impl GreenMail {
    /// Starts GreenMail and waits until both ports accept connections.
    pub fn start() -> GreenMail {
        let imap_port = free_port_from_env("EMAYL_TEST_IMAP_PORT", 14143);
        let smtp_port = free_port_from_env("EMAYL_TEST_SMTP_PORT", 14025);
        let jar = jar_path();
        assert!(jar.exists(), "GreenMail jar not found at {:?}; run tests/fixtures/launch_greenmail.sh once to download it", jar);
        // Sweeten the odds against a stale instance: if our ports are
        // already accepting (developer instance on the same offset), the
        // spawned process will fail to bind and exit; wait_ready() then
        // simply observes the existing server. Tests use unique subjects
        // so sharing an instance stays correct.
        // JVM -D properties MUST precede -jar (after -jar they become
        // application arguments and are ignored). Also do NOT pass
        // -Dgreenmail.setup.test.imap/smtp here: GreenMail treats each
        // greenmail.<proto>.port property as a service registration and
        // aborts with "Server 'smtp' was found at least twice" when
        // combined with setup.test.*.
        let child = Command::new("java")
            .arg("-Dgreenmail.users.login=email")
            .arg("-Dgreenmail.users=alice:password123@test.emayl,bob:password123@test.emayl")
            .arg(format!("-Dgreenmail.imap.port={}", imap_port))
            .arg(format!("-Dgreenmail.smtp.port={}", smtp_port))
            .arg("-Dgreenmail.imap.hostname=127.0.0.1")
            .arg("-Dgreenmail.smtp.hostname=127.0.0.1")
            .arg("-jar")
            .arg(&jar)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to spawn GreenMail");
        let server = GreenMail {
            child,
            imap_port,
            smtp_port,
        };
        server.wait_ready(Duration::from_secs(90));
        server
    }

    fn wait_ready(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            let imap_up = TcpStream::connect(("127.0.0.1", self.imap_port)).is_ok();
            let smtp_up = TcpStream::connect(("127.0.0.1", self.smtp_port)).is_ok();
            if imap_up && smtp_up {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "GreenMail did not come up on {}/{}",
                self.imap_port,
                self.smtp_port
            );
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Unique subject suffix so parallel/shared-instance runs stay isolated.
    pub fn unique_subject(&self, prefix: &str) -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!("{}-{}-{}", prefix, std::process::id(), nanos)
    }
}

impl Drop for GreenMail {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
