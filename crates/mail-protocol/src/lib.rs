//! IMAP and SMTP protocol adapters over async TLS (rustls only).
//!
//! Ports of the upstream project's IMAP engine (apps/server/src/lib/imap) following
//! docs/IMAP_PORT_SPEC.md. Module map:
//!
//! - folders: IMAP LIST mapping to system/user labels (folders.ts)
//! - keywords: IMAP flag keywords as tag labels (keywords.ts)
//! - categorize: Personal/Promotions/Updates header classifier (categorize.ts)
//! - search: Gmail-style query to IMAP SEARCH translation (search.ts)
//! - utf7: modified UTF-7 mailbox names (utf7.ts)
//! - imap: async-imap transport wrapper (client.ts semantics)
//! - smtp: lettre-based submission client (smtp/client.ts semantics)
//! - mime: mail-parser based parsing + hand-built MIME (message.ts / outgoing-mime.ts)
//! - discovery: server autodiscovery presets + autoconfig (discovery.ts)
//! - provider: MailProvider trait mirroring upstream MailManager (driver/types.ts)
//!
//! Security: TLS uses rustls with webpki-roots (strict validation, no
//! danger_accept). Plaintext sockets are refused at the API level outside
//! tests (see imap::TlsMode / smtp::SmtpSecurity).

/// Header-based mail categorization (categorize.ts).
pub mod categorize;
/// Server autodiscovery.
pub mod discovery;
/// Error type for the protocol crate.
pub mod error;
/// IMAP folder mapping (folders.ts).
pub mod folders;
/// IMAP transport over async-imap + rustls.
pub mod imap;
/// IMAP keyword labels (keywords.ts).
pub mod keywords;
/// MIME parsing and building.
pub mod mime;
/// Provider trait (upstream MailManager mirror).
pub mod provider;
/// Gmail-style search translation (search.ts).
pub mod search;
/// SMTP submission via lettre.
pub mod smtp;
/// Modified UTF-7 mailbox name codec (utf7.ts).
pub mod utf7;

pub use error::ProtocolError;
pub use provider::{MailProvider, ProviderCapabilities, ProviderError, ProviderRegistry};
