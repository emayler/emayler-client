//! OS-keychain credential storage.
//!
//! Secrets (IMAP/SMTP passwords and OAuth refresh tokens) live ONLY in the
//! operating system keychain: macOS Keychain, Windows Credential Manager,
//! or Linux Secret Service, via the keyring crate. Each account's current
//! secret lives in a versioned keychain entry (service
//! "com.emayler.emayl", account "account:{id}:v{n}") whose password field
//! holds the JSON encoding of a Secret; a small pointer entry
//! ("account:{id}:current") names the current version. Writes always
//! create a fresh slot and flip the pointer last, so reconnecting never
//! rewrites the old slot in place (which would preserve its stale ACL /
//! partition binding) and never deletes the old credential before the new
//! one is safely stored. Installs predating versioning keep working: with
//! no pointer entry, the legacy "account:{id}" entry is the current slot.
//! On macOS, items live under the service "com.emayler.emayl.secrets";
//! items that builds before 0.1 wrote under the bare service name are
//! migrated and deleted on first use (see the macOS section below).
//! Secret values are never logged: Secret's Debug and Display render
//! them as "[redacted]".

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::{SecurityError, SecurityResult};

/// Keychain service name for all OpenMayl entries.
pub const KEYCHAIN_SERVICE: &str = "com.emayler.emayl";

/// One account secret. Serialized as JSON into a single keychain entry:
/// a password secret becomes an object with a Password field holding the
/// password string; an OAuth secret becomes an object with an OAuthRefresh
/// field holding provider and token members. The JSON form must never be
/// logged or written anywhere else.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Secret {
    /// An IMAP/SMTP password (or app password).
    Password(String),
    /// An OAuth refresh token for the named provider.
    OAuthRefresh {
        /// OAuth provider identifier, e.g. "google" or "microsoft".
        provider: String,
        /// The refresh token itself.
        token: String,
    },
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Secret::Password(_) => f.write_str("Password([redacted])"),
            Secret::OAuthRefresh { provider, .. } => {
                write!(
                    f,
                    "OAuthRefresh {{ provider: {provider:?}, token: [redacted] }}"
                )
            }
        }
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Display is redacted too: a secret must never reach a log line
        // through either formatting path.
        match self {
            Secret::Password(_) => f.write_str("Password([redacted])"),
            Secret::OAuthRefresh { provider, .. } => {
                write!(
                    f,
                    "OAuthRefresh {{ provider: {provider}, token: [redacted] }}"
                )
            }
        }
    }
}

/// What the version pointer named before a write. Rollback semantics
/// differ per state (see `restore_version`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviousSecret {
    /// No pointer existed: legacy-slot resolution (fresh account or
    /// pre-versioning install). Rollback drops the pointer so legacy
    /// resolution resumes.
    Absent,
    /// The pointer named this slot version. Rollback flips the pointer
    /// back to it (only when the slot still exists).
    Version(u64),
    /// A pointer existed but could not be read (corrupt/unreadable
    /// item); the write path recovered by allocating a fresh slot
    /// anyway. Rollback must NOT drop the pointer: that would fall
    /// back to the legacy slot — an ancient pre-versioning password
    /// paired with current settings while the real retired slot sits
    /// stranded. The freshly written (login-validated) credential
    /// stays current; the caller has already surfaced the persist
    /// error and the user can retry the reconnect.
    Unknown,
}

/// Receipt for a versioned write: what was current before and the
/// version just made current. Callers that persist account settings
/// after the write use `previous_version` with `restore_version` to
/// roll the pointer back if that persist fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PutReceipt {
    /// Pointer state before the write.
    pub previous_version: PreviousSecret,
    /// Version made current by the write.
    pub new_version: u64,
}

/// Storage for account secrets. Implementations must never log secret
/// contents. get returns Ok(None) when no secret is stored.
pub trait SecretStore: Send + Sync {
    /// Stores the secret for an account in a FRESH versioned slot, then
    /// flips the per-account pointer to it. The previously current slot
    /// is never rewritten in place and never read by this call; the flip
    /// happens last, so a failure before it leaves the old credential
    /// current. After a successful flip the retired slot is left
    /// physically in place (logically unreachable): touching a stale
    /// item could prompt on ACL mismatch and must not block or fail a
    /// completed write. `delete` removes every version.
    ///
    /// # Errors
    /// InvalidInput for an empty account id; keychain/backend errors are
    /// mapped into SecurityError variants that never contain the secret.
    fn put(&self, account_id: &str, secret: &Secret) -> SecurityResult<PutReceipt>;
    /// Replaces an account credential (reconnect semantics): the new
    /// secret goes to a fresh slot and becomes current only once fully
    /// written; on error the existing credential stays current.
    fn replace(&self, account_id: &str, secret: &Secret) -> SecurityResult<PutReceipt> {
        self.put(account_id, secret)
    }
    /// Rolls the pointer back to `previous` (the pre-write state from
    /// a `PutReceipt`) after a caller-side persist failure, so the
    /// still-current slot stays paired with the still-persisted
    /// settings. `Absent` (or legacy version 0) drops the pointer,
    /// restoring legacy-slot resolution; `Unknown` (unreadable
    /// pre-write pointer) keeps the freshly written credential current
    /// — never a legacy resurrection. Errors when a named slot no
    /// longer exists; the pointer is then left unchanged.
    fn restore_version(&self, account_id: &str, previous: PreviousSecret) -> SecurityResult<()>;
    /// Fetches the secret for an account, or None when absent. Resolves
    /// via the pointer; falls back to the legacy slot only when the
    /// pointer entry is absent, never on access errors.
    fn get(&self, account_id: &str) -> SecurityResult<Option<Secret>>;
    /// Deletes the secret for an account: pointer entry plus every slot
    /// version (including the legacy slot), so no orphan credential
    /// survives. Deleting a missing secret is Ok.
    fn delete(&self, account_id: &str) -> SecurityResult<()>;
    /// Drops any in-memory cached copy for the account so the next `get`
    /// re-resolves through the pointer (used after reconnect). Stores
    /// without a cache keep the default no-op.
    fn invalidate_cache(&self, _account_id: &str) {}
}

fn require_account_id(account_id: &str) -> SecurityResult<()> {
    if account_id.trim().is_empty() {
        return Err(SecurityError::InvalidInput(
            "account_id must not be empty".to_string(),
        ));
    }
    Ok(())
}

fn account_key(account_id: &str) -> String {
    format!("account:{account_id}")
}

/// Raw key for version `version` of an account secret. Version 0 is the
/// legacy pre-versioning entry; versioned writes start at 1.
fn slot_key(account_id: &str, version: u64) -> String {
    if version == 0 {
        account_key(account_id)
    } else {
        format!("account:{account_id}:v{version}")
    }
}

/// Raw key of the per-account pointer entry naming the current version.
fn pointer_key(account_id: &str) -> String {
    format!("account:{account_id}:current")
}

/// String-payload slots underneath the versioned scheme. Implementations
/// are the OS keychain (`KeychainStore`) and a plain map (`MemoryStore`,
/// tests); both speak in raw entry keys and uninterpreted payloads.
trait RawSlots: Send + Sync {
    fn raw_put(&self, key: &str, payload: &str) -> SecurityResult<()>;
    /// Ok(None) only when the entry is absent; access errors are Err.
    fn raw_get(&self, key: &str) -> SecurityResult<Option<String>>;
    /// Deleting an absent entry is Ok.
    fn raw_delete(&self, key: &str) -> SecurityResult<()>;
}

fn read_pointer<R: RawSlots>(raw: &R, account_id: &str) -> SecurityResult<Option<u64>> {
    // Access errors propagate: callers must never fall back to the legacy
    // slot when the pointer cannot be read.
    match raw.raw_get(&pointer_key(account_id))? {
        Some(payload) => payload
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| SecurityError::CorruptEntry),
        None => Ok(None),
    }
}

fn decode_secret(json: &str) -> SecurityResult<Secret> {
    serde_json::from_str(json).map_err(|_| SecurityError::CorruptEntry)
}

/// Encodes a secret as ASCII-only JSON: every non-ASCII character is
/// written as a `\uXXXX` escape (surrogate pairs above the BMP). JSON
/// decoders read it back unchanged. On macOS the payload round-trips
/// through `/usr/bin/security ... -w`, which prints a non-printable or
/// non-ASCII stored value as hex instead of the text, so a password such
/// as "pässwörd" stored raw would read back as a corrupt entry.
fn encode_secret(secret: &Secret) -> SecurityResult<String> {
    let json = serde_json::to_string(secret).map_err(|_| SecurityError::SecretEncoding)?;
    if json.is_ascii() {
        return Ok(json);
    }
    let mut out = String::with_capacity(json.len() + 16);
    let mut units = [0u16; 2];
    for c in json.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    Ok(out)
}

/// Resolves the current secret: pointer slot when a pointer exists, else
/// the legacy slot. A pointer naming a missing slot is corrupt — never a
/// reason to fall back to a retired credential.
fn resolve_current<R: RawSlots>(raw: &R, account_id: &str) -> SecurityResult<Option<Secret>> {
    require_account_id(account_id)?;
    match read_pointer(raw, account_id)? {
        Some(version) => match raw.raw_get(&slot_key(account_id, version))? {
            Some(json) => Ok(Some(decode_secret(&json)?)),
            None => Err(SecurityError::CorruptEntry),
        },
        None => match raw.raw_get(&slot_key(account_id, 0))? {
            Some(json) => Ok(Some(decode_secret(&json)?)),
            None => Ok(None),
        },
    }
}

/// Writes `secret` to the next fresh slot and flips the pointer last.
/// Reads only the pointer (never the current secret slot) and, on any
/// failure before the flip, leaves the previously current credential in
/// effect. Returns the previous pointer version so callers can roll
/// back via `versioned_restore` if a later persist fails.
fn versioned_put<R: RawSlots>(
    raw: &R,
    account_id: &str,
    secret: &Secret,
) -> SecurityResult<PutReceipt> {
    require_account_id(account_id)?;
    // A reconnect carries a fresh user-provided credential, so an
    // unreadable/corrupt pointer must not brick the write path: treat
    // it as absent here (the allocation scan below still never reuses
    // an existing slot). Reads keep propagating the error.
    let previous = match read_pointer(raw, account_id) {
        Ok(Some(version)) => PreviousSecret::Version(version),
        Ok(None) => PreviousSecret::Absent,
        Err(err) => {
            tracing::warn!(error = %err, account_id, "versioned pointer unreadable on write; allocating a fresh slot");
            PreviousSecret::Unknown
        }
    };
    let json = encode_secret(secret)?;
    // Never reuse an existing slot version in place: a crash-orphaned
    // slot (or one whose best-effort cleanup failed) keeps its bytes.
    // With an unreadable pointer the true current version is unknown,
    // so the scan starts from v1 and skips every existing slot.
    let start = match previous {
        PreviousSecret::Version(version) => version,
        PreviousSecret::Absent | PreviousSecret::Unknown => 0,
    };
    let mut next = start.checked_add(1).ok_or(SecurityError::CorruptEntry)?;
    while raw.raw_get(&slot_key(account_id, next))?.is_some() {
        next = next.checked_add(1).ok_or(SecurityError::CorruptEntry)?;
    }
    let fresh_key = slot_key(account_id, next);
    raw.raw_put(&fresh_key, &json)?;
    if let Err(err) = raw.raw_put(&pointer_key(account_id), &next.to_string()) {
        // Flip failed: the fresh slot was never current; remove the
        // orphan best-effort and keep the old credential in effect.
        let _ = raw.raw_delete(&fresh_key);
        return Err(err);
    }
    Ok(PutReceipt {
        previous_version: previous,
        new_version: next,
    })
}

/// Rolls the pointer back to its pre-write state after a post-write
/// persist failure. Only flips to a slot that still exists; `Absent`
/// (or legacy version 0) drops the pointer, restoring legacy-slot
/// resolution. `Unknown` — the pre-write pointer was unreadable —
/// deliberately keeps the freshly written credential current: dropping
/// the pointer would resurrect the legacy slot, an ancient
/// pre-versioning password paired with current settings while the real
/// retired slot sits stranded.
fn versioned_restore<R: RawSlots>(
    raw: &R,
    account_id: &str,
    previous: PreviousSecret,
) -> SecurityResult<()> {
    require_account_id(account_id)?;
    match previous {
        PreviousSecret::Version(version) if version > 0 => {
            match raw.raw_get(&slot_key(account_id, version))? {
                Some(_) => {}
                None => return Err(SecurityError::CorruptEntry),
            }
            raw.raw_put(&pointer_key(account_id), &version.to_string())
        }
        PreviousSecret::Version(_) | PreviousSecret::Absent => {
            raw.raw_delete(&pointer_key(account_id))
        }
        PreviousSecret::Unknown => {
            tracing::warn!(account_id, "pointer rollback skipped: the pre-write pointer version is unknown; keeping the freshly written (validated) credential current instead of risking a legacy resurrection");
            Ok(())
        }
    }
}

/// Removes every slot version up to the current one and finally the
/// pointer — but only once the legacy slot (v0) is gone. Slots go first
/// and the pointer last, so at every crash point resolution yields the
/// old credential, a corrupt-pointer error, or nothing — never a
/// resurrected legacy credential, which deleting the pointer early
/// would expose. Individual slot failures are logged as orphans and do
/// not stop the sweep; the first failure is returned for the caller to
/// log while it drops the account rows (a stale slot must never block
/// account deletion, and once unreachable it can never be resolved).
fn versioned_delete<R: RawSlots>(raw: &R, account_id: &str) -> SecurityResult<()> {
    require_account_id(account_id)?;
    let mut first_err: Option<SecurityError> = None;
    let current = match read_pointer(raw, account_id) {
        Ok(version) => version,
        Err(err) => {
            // Unreadable pointer: do not leak every versioned slot. The
            // account is being deleted, so sweep slots upward to the
            // first gap (allocation is dense from v1), best-effort like
            // the fixed-range sweep below. The pointer itself is still
            // deleted LAST and only once the legacy slot is gone.
            tracing::warn!(error = %err, account_id, "versioned pointer unreadable on delete; sweeping slots upward to the first gap");
            let mut version = 1u64;
            while version <= 4096 {
                match raw.raw_get(&slot_key(account_id, version)) {
                    Ok(Some(_)) => {
                        if let Err(err) = raw.raw_delete(&slot_key(account_id, version)) {
                            tracing::warn!(error = %err, account_id, version, "secret slot delete failed; orphaning unreachable slot");
                            if first_err.is_none() {
                                first_err = Some(err);
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                        break;
                    }
                }
                version += 1;
            }
            None
        }
    };
    let upper = current.unwrap_or(0).min(4096);
    let mut legacy_deleted = false;
    for version in 0..=upper {
        match raw.raw_delete(&slot_key(account_id, version)) {
            Ok(()) => {
                if version == 0 {
                    legacy_deleted = true;
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, account_id, version, "secret slot delete failed; orphaning unreachable slot");
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    if let Some(current) = current.filter(|c| *c > upper) {
        if let Err(err) = raw.raw_delete(&slot_key(account_id, current)) {
            tracing::warn!(error = %err, account_id, version = current, "secret slot delete failed; orphaning unreachable slot");
            if first_err.is_none() {
                first_err = Some(err);
            }
        }
    }
    if legacy_deleted {
        if let Err(err) = raw.raw_delete(&pointer_key(account_id)) {
            if first_err.is_none() {
                first_err = Some(err);
            }
        }
    }
    // Otherwise the pointer is intentionally retained: deleting it
    // would make resolution fall back to the surviving legacy slot.
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// Maps a keyring error to a SecurityError. Messages are built from the
/// platform error text only; secret bytes are never included (in
/// particular the Ambiguous payload is never formatted).
fn map_keyring_error(err: keyring::Error) -> SecurityError {
    match err {
        keyring::Error::NoStorageAccess(inner) => SecurityError::KeychainUnavailable(format!(
            "platform secure storage could not be accessed: {inner}"
        )),
        keyring::Error::PlatformFailure(inner) => {
            SecurityError::Keychain(format!("platform secure storage failure: {inner}"))
        }
        keyring::Error::BadEncoding(_) => {
            SecurityError::Keychain("stored credential is not valid UTF-8 text".to_string())
        }
        keyring::Error::TooLong(name, limit) => SecurityError::Keychain(format!(
            "credential attribute {name:?} exceeds platform limit of {limit}"
        )),
        keyring::Error::Invalid(attr, reason) => SecurityError::Keychain(format!(
            "credential attribute {attr:?} is invalid: {reason}"
        )),
        keyring::Error::Ambiguous(_) => {
            SecurityError::Keychain("multiple credentials match this entry".to_string())
        }
        keyring::Error::NoEntry => {
            SecurityError::Keychain("no matching entry in secure storage".to_string())
        }
        other => SecurityError::Keychain(format!("secure storage error: {other}")),
    }
}

/// In-memory read cache for `KeychainStore`, guarded by a generation
/// counter so a slow `get` that resolved the pre-rotation credential
/// cannot resurrect it after a `put` or `invalidate`: the get captures
/// the generation before resolving and may only insert its result when
/// the generation is unchanged.
#[derive(Debug, Default)]
struct SecretCache {
    entries: HashMap<String, Secret>,
    generation: u64,
}

impl SecretCache {
    fn get(&self, key: &str) -> Option<Secret> {
        self.entries.get(key).cloned()
    }

    fn generation(&self) -> u64 {
        self.generation
    }

    /// Inserts after a successful write flip and bumps the generation,
    /// discarding any in-flight pre-flip reads.
    fn insert_current(&mut self, key: String, secret: Secret) {
        self.entries.insert(key, secret);
        self.generation = self.generation.wrapping_add(1);
    }

    /// Inserts a resolved read only if no write/invalidate landed since
    /// the read started. Returns whether the entry was inserted.
    fn insert_if_generation(&mut self, key: String, secret: Secret, generation: u64) -> bool {
        if self.generation != generation {
            return false;
        }
        self.entries.insert(key, secret);
        true
    }

    fn invalidate(&mut self, key: &str) {
        self.entries.remove(key);
        self.generation = self.generation.wrapping_add(1);
    }
}

/// Secret store backed by the OS keychain via the keyring crate.
#[derive(Debug)]
pub struct KeychainStore {
    service: String,
    /// In-memory read cache: watcher reconnects and outbox ticks would
    /// otherwise hit the OS keychain (and its ACL prompt on stale trust)
    /// constantly. Populated on successful get/put, evicted on delete.
    cache: Mutex<SecretCache>,
    /// Serializes version allocation + pointer flip across concurrent
    /// writers, so two puts can never allocate the same slot version.
    write_lock: Mutex<()>,
    /// macOS only: accounts whose legacy `-A` items were already deleted
    /// by this process, so each put does not respawn the security CLI.
    #[cfg(target_os = "macos")]
    legacy_swept: Mutex<std::collections::HashSet<String>>,
}

impl Default for KeychainStore {
    fn default() -> Self {
        KeychainStore::new()
    }
}

impl KeychainStore {
    /// Creates a store using the default OpenMayl service name.
    pub fn new() -> Self {
        KeychainStore {
            service: KEYCHAIN_SERVICE.to_string(),
            cache: Mutex::new(SecretCache::default()),
            write_lock: Mutex::new(()),
            #[cfg(target_os = "macos")]
            legacy_swept: Mutex::new(std::collections::HashSet::new()),
        }
    }

    /// Creates a store using a custom keychain service name (tests).
    pub fn with_service(service: impl Into<String>) -> Self {
        KeychainStore {
            service: service.into(),
            cache: Mutex::new(SecretCache::default()),
            write_lock: Mutex::new(()),
            #[cfg(target_os = "macos")]
            legacy_swept: Mutex::new(std::collections::HashSet::new()),
        }
    }

    fn entry_for_key(&self, key: &str) -> SecurityResult<keyring::Entry> {
        keyring::Entry::new(&self.native_service(), key).map_err(map_keyring_error)
    }

    /// Keychain service name for items this build writes.
    #[cfg(target_os = "macos")]
    fn native_service(&self) -> String {
        format!("{}{MACOS_NATIVE_SUFFIX}", self.service)
    }

    /// Keychain service name for items this build writes.
    #[cfg(not(target_os = "macos"))]
    fn native_service(&self) -> String {
        self.service.clone()
    }
}

// macOS: items are written through Security.framework (the keyring
// crate's apple-native backend), so the keychain ties each item to the
// app's code signature and other apps cannot read it without the user's
// approval. Builds signed with the same certificate (see
// scripts/macos-local-sign.sh) keep reading their items silently across
// updates; an unsigned or ad-hoc build asks once per rebuild.
//
// Builds before 0.1 stored items with `security add-generic-password -A`,
// which any process of the same user could read. Those live under the bare
// service name; native items live under `{service}.secrets`. On first use
// an account's legacy items are copied into native items and deleted (see
// `LegacyCliSlots` and `KeychainStore::migrate_legacy_locked`).

/// macOS only: suffix of the keychain service that holds native items.
#[cfg(target_os = "macos")]
const MACOS_NATIVE_SUFFIX: &str = ".secrets";

#[cfg(target_os = "macos")]
fn security_cli(args: &[&str]) -> SecurityResult<std::process::Output> {
    std::process::Command::new("/usr/bin/security")
        .args(args)
        .output()
        .map_err(|e| SecurityError::Keychain(format!("security CLI failed to start: {e}")))
}

/// macOS only: read-and-delete view of the items that builds before 0.1
/// wrote with `security add-generic-password -A`. Reading prints the
/// secret on the child's stdout (never in its arguments), and nothing is
/// ever written here again.
#[cfg(target_os = "macos")]
struct LegacyCliSlots<'a> {
    service: &'a str,
}

#[cfg(target_os = "macos")]
impl RawSlots for LegacyCliSlots<'_> {
    fn raw_put(&self, _key: &str, _payload: &str) -> SecurityResult<()> {
        Err(SecurityError::Keychain(
            "legacy keychain items are read-only".to_string(),
        ))
    }

    fn raw_get(&self, key: &str) -> SecurityResult<Option<String>> {
        let out = security_cli(&["find-generic-password", "-s", self.service, "-a", key, "-w"])?;
        match out.status.code() {
            Some(0) => {
                let mut text = String::from_utf8(out.stdout)
                    .map_err(|_| SecurityError::Keychain("keychain payload is not UTF-8".into()))?;
                if text.ends_with('\n') {
                    text.pop();
                }
                Ok(Some(text))
            }
            Some(44) => Ok(None), // errSecItemNotFound
            _ => Err(SecurityError::Keychain(format!(
                "security find-generic-password exited with {}",
                out.status
            ))),
        }
    }

    fn raw_delete(&self, key: &str) -> SecurityResult<()> {
        let out = security_cli(&["delete-generic-password", "-s", self.service, "-a", key])?;
        match out.status.code() {
            Some(0) | Some(44) => Ok(()),
            _ => Err(SecurityError::Keychain(format!(
                "security delete-generic-password exited with {}",
                out.status
            ))),
        }
    }
}

/// Copies an account's current secret from one slot store into a fresh
/// versioned slot of another. Used by the macOS legacy migration; the
/// source is left untouched so the caller deletes it only on success.
#[cfg(any(target_os = "macos", test))]
fn copy_current_slot<S: RawSlots, D: RawSlots>(
    source: &S,
    dest: &D,
    account_id: &str,
) -> SecurityResult<Option<Secret>> {
    // A previous process may have finished copying but crashed before
    // cleanup. Never overwrite a newer native credential on retry.
    if let Some(current) = resolve_current(dest, account_id)? {
        return Ok(Some(current));
    }
    let secret = resolve_current(source, account_id)?;
    if let Some(secret) = &secret {
        versioned_put(dest, account_id, secret)?;
    }
    Ok(secret)
}

#[cfg(target_os = "macos")]
impl KeychainStore {
    /// Moves an account's legacy `-A` items into native items, then
    /// deletes the legacy items. Returns the migrated secret, if any.
    /// Callers hold `write_lock`. The legacy items are deleted only after
    /// the native write succeeded, so a failure never loses the credential.
    fn migrate_legacy_locked(&self, account_id: &str) -> SecurityResult<Option<Secret>> {
        let legacy = LegacyCliSlots {
            service: &self.service,
        };
        let secret = copy_current_slot(&legacy, self, account_id)?;
        self.sweep_legacy_locked(account_id);
        Ok(secret)
    }

    /// Best-effort delete of an account's legacy `-A` items, once per
    /// account per process. Callers hold `write_lock`.
    fn sweep_legacy_locked(&self, account_id: &str) {
        if let Ok(swept) = self.legacy_swept.lock() {
            if swept.contains(account_id) {
                return;
            }
        }
        let legacy = LegacyCliSlots {
            service: &self.service,
        };
        match versioned_delete(&legacy, account_id) {
            Ok(()) => {
                if let Ok(mut swept) = self.legacy_swept.lock() {
                    swept.insert(account_id.to_string());
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, account_id, "legacy keychain item cleanup failed; will retry");
            }
        }
    }
}

impl RawSlots for KeychainStore {
    fn raw_put(&self, key: &str, payload: &str) -> SecurityResult<()> {
        self.entry_for_key(key)?
            .set_password(payload)
            .map_err(map_keyring_error)
    }

    fn raw_get(&self, key: &str) -> SecurityResult<Option<String>> {
        match self.entry_for_key(key)?.get_password() {
            Ok(payload) => Ok(Some(payload)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(map_keyring_error(err)),
        }
    }

    fn raw_delete(&self, key: &str) -> SecurityResult<()> {
        match self.entry_for_key(key)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(map_keyring_error(err)),
        }
    }
}

impl SecretStore for KeychainStore {
    fn put(&self, account_id: &str, secret: &Secret) -> SecurityResult<PutReceipt> {
        // Fresh slot + pointer flip (see versioned_put) under the write
        // lock so concurrent writers cannot allocate the same version;
        // the cache is updated only after the flip succeeds, so a failed
        // write keeps serving the still-current old credential.
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| SecurityError::LockPoisoned)?;
        // A reconnect may be the first access after upgrade. Preserve
        // the previous credential for rollback if saving settings fails.
        #[cfg(target_os = "macos")]
        if matches!(read_pointer(self, account_id), Ok(None)) {
            self.migrate_legacy_locked(account_id)?;
        }
        let receipt = versioned_put(self, account_id, secret)?;
        if let Ok(mut guard) = self.cache.lock() {
            guard.insert_current(account_key(account_id), secret.clone());
        }
        // A reconnect replaces any credential an older build left readable
        // by other apps; remove it now that the new one is stored.
        #[cfg(target_os = "macos")]
        self.sweep_legacy_locked(account_id);
        Ok(receipt)
    }

    fn restore_version(&self, account_id: &str, previous: PreviousSecret) -> SecurityResult<()> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| SecurityError::LockPoisoned)?;
        versioned_restore(self, account_id, previous)?;
        if let Ok(mut guard) = self.cache.lock() {
            guard.invalidate(&account_key(account_id));
        }
        Ok(())
    }

    fn get(&self, account_id: &str) -> SecurityResult<Option<Secret>> {
        require_account_id(account_id)?;
        let generation = match self.cache.lock() {
            Ok(guard) => {
                if let Some(secret) = guard.get(&account_key(account_id)) {
                    return Ok(Some(secret));
                }
                guard.generation()
            }
            Err(_) => 0,
        };
        #[cfg(not(target_os = "macos"))]
        let secret = resolve_current(self, account_id)?;
        #[cfg(target_os = "macos")]
        let secret = {
            let _guard = self
                .write_lock
                .lock()
                .map_err(|_| SecurityError::LockPoisoned)?;
            self.migrate_legacy_locked(account_id)?
        };
        if let Some(secret) = &secret {
            if let Ok(mut guard) = self.cache.lock() {
                // Discarded when a put/invalidate landed while this read
                // was resolving, so a stale read cannot poison the cache.
                let _ =
                    guard.insert_if_generation(account_key(account_id), secret.clone(), generation);
            }
        }
        Ok(secret)
    }

    fn delete(&self, account_id: &str) -> SecurityResult<()> {
        require_account_id(account_id)?;
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| SecurityError::LockPoisoned)?;
        if let Ok(mut guard) = self.cache.lock() {
            guard.invalidate(&account_key(account_id));
        }
        let result = versioned_delete(self, account_id);
        #[cfg(target_os = "macos")]
        self.sweep_legacy_locked(account_id);
        // Invalidate again once the sweep completes: a get that captured
        // the generation before the sweep must not re-insert the
        // just-deleted secret afterwards. `invalidate` both bumps the
        // generation and removes the entry, so the cache is clean no
        // matter how the interleaving lands.
        if let Ok(mut guard) = self.cache.lock() {
            guard.invalidate(&account_key(account_id));
        }
        result
    }

    fn invalidate_cache(&self, account_id: &str) {
        if let Ok(mut guard) = self.cache.lock() {
            guard.invalidate(&account_key(account_id));
        }
    }
}

/// In-memory secret store for tests and ephemeral tooling. Secrets vanish
/// when the store is dropped; never use it for real credentials.
#[derive(Debug, Default)]
pub struct MemoryStore {
    pub(crate) slots: Mutex<HashMap<String, String>>,
    /// Serializes version allocation + pointer flip across concurrent
    /// writers, so two puts can never allocate the same slot version.
    write_lock: Mutex<()>,
}

impl MemoryStore {
    /// Creates an empty in-memory store.
    pub fn new() -> Self {
        MemoryStore {
            slots: Mutex::new(HashMap::new()),
            write_lock: Mutex::new(()),
        }
    }
}

impl RawSlots for MemoryStore {
    fn raw_put(&self, key: &str, payload: &str) -> SecurityResult<()> {
        let mut guard = self.slots.lock().map_err(|_| SecurityError::LockPoisoned)?;
        guard.insert(key.to_string(), payload.to_string());
        Ok(())
    }

    fn raw_get(&self, key: &str) -> SecurityResult<Option<String>> {
        let guard = self.slots.lock().map_err(|_| SecurityError::LockPoisoned)?;
        Ok(guard.get(key).cloned())
    }

    fn raw_delete(&self, key: &str) -> SecurityResult<()> {
        let mut guard = self.slots.lock().map_err(|_| SecurityError::LockPoisoned)?;
        guard.remove(key);
        Ok(())
    }
}

impl SecretStore for MemoryStore {
    fn put(&self, account_id: &str, secret: &Secret) -> SecurityResult<PutReceipt> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| SecurityError::LockPoisoned)?;
        versioned_put(self, account_id, secret)
    }

    fn restore_version(&self, account_id: &str, previous: PreviousSecret) -> SecurityResult<()> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| SecurityError::LockPoisoned)?;
        versioned_restore(self, account_id, previous)
    }

    fn get(&self, account_id: &str) -> SecurityResult<Option<Secret>> {
        resolve_current(self, account_id)
    }

    fn delete(&self, account_id: &str) -> SecurityResult<()> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| SecurityError::LockPoisoned)?;
        versioned_delete(self, account_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trips_password_and_oauth() {
        let store = MemoryStore::new();
        assert_eq!(store.get("acc-1").expect("get missing"), None);
        store
            .put("acc-1", &Secret::Password("hunter2".to_string()))
            .expect("put password");
        assert_eq!(
            store.get("acc-1").expect("get password"),
            Some(Secret::Password("hunter2".to_string()))
        );
        store
            .put(
                "acc-1",
                &Secret::OAuthRefresh {
                    provider: "google".to_string(),
                    token: "refresh-token-value".to_string(),
                },
            )
            .expect("put oauth overwrites");
        assert_eq!(
            store.get("acc-1").expect("get oauth"),
            Some(Secret::OAuthRefresh {
                provider: "google".to_string(),
                token: "refresh-token-value".to_string(),
            })
        );
        store.delete("acc-1").expect("delete");
        assert_eq!(store.get("acc-1").expect("get after delete"), None);
        // Idempotent delete of a missing entry.
        store.delete("acc-1").expect("delete missing");
    }

    #[test]
    fn secret_debug_and_display_are_redacted() {
        let password = Secret::Password("super-secret-value".to_string());
        assert!(!format!("{password:?}").contains("super-secret-value"));
        assert!(!format!("{password}").contains("super-secret-value"));
        let oauth = Secret::OAuthRefresh {
            provider: "google".to_string(),
            token: "tok-12345".to_string(),
        };
        assert!(!format!("{oauth:?}").contains("tok-12345"));
        assert!(!format!("{oauth}").contains("tok-12345"));
        assert!(format!("{oauth:?}").contains("[redacted]"));
    }

    #[test]
    fn empty_account_id_rejected() {
        let store = MemoryStore::new();
        assert!(store.put("", &Secret::Password("x".to_string())).is_err());
        assert!(store.get("   ").is_err());
        assert!(store.delete("").is_err());
    }

    #[test]
    fn non_ascii_secret_payload_is_ascii_and_round_trips() {
        let secret = Secret::Password("pässwörd \u{1F512} 密码".to_string());
        let encoded = encode_secret(&secret).expect("encode");
        assert!(encoded.is_ascii(), "{encoded}");
        assert_eq!(decode_secret(&encoded).expect("decode"), secret);
        let store = MemoryStore::new();
        store.put("acc-u", &secret).expect("put");
        assert_eq!(store.get("acc-u").expect("get"), Some(secret));
    }

    #[test]
    fn secret_json_round_trip() {
        let secret = Secret::OAuthRefresh {
            provider: "microsoft".to_string(),
            token: "t0k3n".to_string(),
        };
        let json = serde_json::to_string(&secret).expect("encode");
        let back: Secret = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, secret);
    }

    /// Synthetic slot backend: counts reads per raw key and can inject a
    /// failure for keys containing a chosen substring. Never touches a
    /// real keychain.
    struct FakeSlots {
        map: Mutex<HashMap<String, String>>,
        get_counts: Mutex<HashMap<String, usize>>,
        fail_put_matching: Mutex<Option<String>>,
        fail_get_matching: Mutex<Option<String>>,
        fail_delete_exact: Mutex<Option<String>>,
    }

    impl FakeSlots {
        fn new() -> Self {
            FakeSlots {
                map: Mutex::new(HashMap::new()),
                get_counts: Mutex::new(HashMap::new()),
                fail_put_matching: Mutex::new(None),
                fail_get_matching: Mutex::new(None),
                fail_delete_exact: Mutex::new(None),
            }
        }
        fn get_count(&self, key: &str) -> usize {
            *self.get_counts.lock().unwrap().get(key).unwrap_or(&0)
        }
        fn fail_put_matching(&self, needle: Option<&str>) {
            *self.fail_put_matching.lock().unwrap() = needle.map(|s| s.to_string());
        }
        fn fail_get_matching(&self, needle: Option<&str>) {
            *self.fail_get_matching.lock().unwrap() = needle.map(|s| s.to_string());
        }
        fn fail_delete_exact(&self, key: Option<&str>) {
            *self.fail_delete_exact.lock().unwrap() = key.map(|s| s.to_string());
        }
        fn has_key(&self, key: &str) -> bool {
            self.map.lock().unwrap().contains_key(key)
        }
        fn is_empty(&self) -> bool {
            self.map.lock().unwrap().is_empty()
        }
    }

    impl RawSlots for FakeSlots {
        fn raw_put(&self, key: &str, payload: &str) -> SecurityResult<()> {
            let fail = self
                .fail_put_matching
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(|needle| key.contains(needle));
            if fail {
                return Err(SecurityError::Keychain("synthetic put failure".to_string()));
            }
            self.map
                .lock()
                .unwrap()
                .insert(key.to_string(), payload.to_string());
            Ok(())
        }

        fn raw_get(&self, key: &str) -> SecurityResult<Option<String>> {
            *self
                .get_counts
                .lock()
                .unwrap()
                .entry(key.to_string())
                .or_insert(0) += 1;
            let fail = self
                .fail_get_matching
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(|needle| key.contains(needle));
            if fail {
                return Err(SecurityError::KeychainUnavailable(
                    "synthetic access failure".to_string(),
                ));
            }
            Ok(self.map.lock().unwrap().get(key).cloned())
        }

        fn raw_delete(&self, key: &str) -> SecurityResult<()> {
            let fail = self.fail_delete_exact.lock().unwrap().as_deref() == Some(key);
            if fail {
                return Err(SecurityError::Keychain(
                    "synthetic delete failure".to_string(),
                ));
            }
            self.map.lock().unwrap().remove(key);
            Ok(())
        }
    }

    fn password_json(value: &str) -> String {
        serde_json::to_string(&Secret::Password(value.to_string()))
            .expect("encode synthetic secret")
    }

    #[test]
    fn legacy_slot_read_until_reconnect_then_never_read_again() {
        let backend = FakeSlots::new();
        // Simulate a pre-versioning install: only the legacy slot exists.
        backend
            .raw_put(&account_key("acc"), &password_json("old-pw"))
            .expect("seed legacy");
        assert_eq!(
            resolve_current(&backend, "acc").expect("legacy resolve"),
            Some(Secret::Password("old-pw".to_string()))
        );
        let legacy_reads_before = backend.get_count(&account_key("acc"));
        assert_eq!(legacy_reads_before, 1);

        // Reconnect: fresh slot + pointer flip, without reading legacy.
        versioned_put(&backend, "acc", &Secret::Password("new-pw".to_string()))
            .expect("reconnect put");
        assert_eq!(
            backend.get_count(&account_key("acc")),
            legacy_reads_before,
            "reconnect must not read the old slot"
        );

        assert_eq!(
            resolve_current(&backend, "acc").expect("post-reconnect get"),
            Some(Secret::Password("new-pw".to_string()))
        );
        assert_eq!(
            backend.get_count(&account_key("acc")),
            legacy_reads_before,
            "post-reconnect get must not read the old slot again"
        );
        assert!(backend.has_key(&slot_key("acc", 1)), "fresh v1 slot");
        assert!(
            backend.has_key(&account_key("acc")),
            "legacy retired in place"
        );
    }

    #[test]
    fn failed_fresh_slot_write_keeps_old_credential() {
        let backend = FakeSlots::new();
        backend
            .raw_put(&account_key("acc"), &password_json("old-pw"))
            .expect("seed legacy");
        backend.fail_put_matching(Some(":v1"));
        assert!(
            versioned_put(&backend, "acc", &Secret::Password("new-pw".to_string())).is_err(),
            "synthetic fresh-slot failure"
        );
        backend.fail_put_matching(None);
        assert_eq!(
            resolve_current(&backend, "acc").expect("get after failure"),
            Some(Secret::Password("old-pw".to_string())),
            "old credential stays current"
        );
        assert!(!backend.has_key(&pointer_key("acc")), "pointer untouched");
    }

    #[test]
    fn failed_pointer_flip_keeps_old_and_removes_orphan() {
        let backend = FakeSlots::new();
        versioned_put(&backend, "acc", &Secret::Password("old-pw".to_string()))
            .expect("initial put");
        backend.fail_put_matching(Some(":current"));
        assert!(
            versioned_put(&backend, "acc", &Secret::Password("new-pw".to_string())).is_err(),
            "synthetic pointer failure"
        );
        backend.fail_put_matching(None);
        assert_eq!(
            resolve_current(&backend, "acc").expect("get after failure"),
            Some(Secret::Password("old-pw".to_string()))
        );
        assert!(
            !backend.has_key(&slot_key("acc", 2)),
            "never-current orphan slot cleaned up"
        );
    }

    #[test]
    fn pointer_access_error_blocks_get_but_put_recovers() {
        let backend = FakeSlots::new();
        backend
            .raw_put(&account_key("acc"), &password_json("old-pw"))
            .expect("seed legacy");
        versioned_put(&backend, "acc", &Secret::Password("new-pw".to_string()))
            .expect("reconnect put");
        backend.fail_get_matching(Some(":current"));
        assert!(
            resolve_current(&backend, "acc").is_err(),
            "pointer access error must surface, not fall back to legacy"
        );
        // F6: the put path carries a fresh user-provided credential, so
        // it recovers without reading the pointer — allocating the next
        // unused slot and rewriting the pointer.
        let receipt = versioned_put(&backend, "acc", &Secret::Password("third-pw".to_string()))
            .expect("put recovers when the pointer is unreadable");
        assert_eq!(
            receipt.new_version, 2,
            "existing v1 scan-skipped, never reused"
        );
        assert!(
            resolve_current(&backend, "acc").is_err(),
            "reads still surface the pointer access error"
        );
        backend.fail_get_matching(None);
        assert_eq!(
            resolve_current(&backend, "acc").expect("get after recovery"),
            Some(Secret::Password("third-pw".to_string()))
        );
    }

    #[test]
    fn delete_removes_pointer_and_every_version() {
        let backend = FakeSlots::new();
        backend
            .raw_put(&account_key("acc"), &password_json("legacy-pw"))
            .expect("seed legacy");
        for value in ["pw-1", "pw-2", "pw-3"] {
            versioned_put(&backend, "acc", &Secret::Password(value.to_string()))
                .expect("versioned put");
        }
        assert_eq!(
            resolve_current(&backend, "acc").expect("get latest"),
            Some(Secret::Password("pw-3".to_string()))
        );
        versioned_delete(&backend, "acc").expect("delete all versions");
        assert!(backend.is_empty(), "no slot or pointer survives delete");
        assert_eq!(
            resolve_current(&backend, "acc").expect("get after delete"),
            None
        );
    }

    /// Legacy slot plus v1/pw-1 and v2/pw-2, pointer at v2.
    fn seeded_backend() -> FakeSlots {
        let backend = FakeSlots::new();
        backend
            .raw_put(&account_key("acc"), &password_json("legacy-pw"))
            .expect("seed legacy");
        for value in ["pw-1", "pw-2"] {
            versioned_put(&backend, "acc", &Secret::Password(value.to_string()))
                .expect("seed version");
        }
        backend
    }

    #[test]
    fn concurrent_memory_puts_never_share_a_slot_version() {
        let store = std::sync::Arc::new(MemoryStore::new());
        let mut handles = Vec::new();
        for i in 0..8 {
            let store = store.clone();
            handles.push(std::thread::spawn(move || {
                store
                    .put("acc", &Secret::Password(format!("pw-{i}")))
                    .expect("concurrent put")
                    .new_version
            }));
        }
        let mut versions: Vec<u64> = handles
            .into_iter()
            .map(|h| h.join().expect("writer thread"))
            .collect();
        versions.sort_unstable();
        assert_eq!(
            versions,
            vec![1, 2, 3, 4, 5, 6, 7, 8],
            "each writer allocated a distinct fresh slot"
        );
        let slots = store.slots.lock().unwrap();
        for version in 1..=8 {
            assert!(
                slots.contains_key(&slot_key("acc", version)),
                "slot v{version} present"
            );
        }
        let current = slots
            .get(&pointer_key("acc"))
            .expect("pointer")
            .parse::<u64>()
            .expect("pointer version");
        let current_secret =
            decode_secret(slots.get(&slot_key("acc", current)).expect("current slot"))
                .expect("decode current slot");
        drop(slots);
        assert_eq!(
            store.get("acc").expect("get after concurrent puts"),
            Some(current_secret),
            "pointer and slot payload agree"
        );
    }

    #[test]
    fn orphan_slot_version_is_never_reused() {
        let backend = FakeSlots::new();
        backend
            .raw_put(&slot_key("acc", 1), &password_json("pw-1"))
            .expect("seed v1");
        backend
            .raw_put(&pointer_key("acc"), "1")
            .expect("seed pointer");
        // A crash orphaned v2 (written, flip never landed).
        backend
            .raw_put(&slot_key("acc", 2), &password_json("orphan-pw"))
            .expect("seed orphan v2");
        let receipt = versioned_put(&backend, "acc", &Secret::Password("pw-3".to_string()))
            .expect("put skips the orphan version");
        assert_eq!(receipt.previous_version, PreviousSecret::Version(1));
        assert_eq!(receipt.new_version, 3);
        assert_eq!(
            backend.raw_get(&slot_key("acc", 2)).expect("orphan read"),
            Some(password_json("orphan-pw")),
            "orphan slot bytes untouched (no in-place overwrite)"
        );
        assert_eq!(
            resolve_current(&backend, "acc").expect("resolve"),
            Some(Secret::Password("pw-3".to_string()))
        );
    }

    #[test]
    fn restore_version_rolls_pointer_back_and_rejects_missing_slot() {
        let backend = FakeSlots::new();
        let first = versioned_put(&backend, "acc", &Secret::Password("pw-1".to_string()))
            .expect("put pw-1");
        assert_eq!(first.previous_version, PreviousSecret::Absent);
        let second = versioned_put(&backend, "acc", &Secret::Password("pw-2".to_string()))
            .expect("put pw-2");
        assert_eq!(
            second.previous_version,
            PreviousSecret::Version(first.new_version)
        );

        assert!(
            versioned_restore(&backend, "acc", PreviousSecret::Version(99)).is_err(),
            "a missing slot must never become current"
        );
        assert_eq!(
            resolve_current(&backend, "acc").expect("resolve after failed restore"),
            Some(Secret::Password("pw-2".to_string())),
            "failed restore leaves the pointer unchanged"
        );

        versioned_restore(&backend, "acc", second.previous_version).expect("rollback");
        assert_eq!(
            resolve_current(&backend, "acc").expect("resolve after rollback"),
            Some(Secret::Password("pw-1".to_string()))
        );

        versioned_restore(&backend, "acc", PreviousSecret::Absent).expect("restore to no pointer");
        assert_eq!(
            resolve_current(&backend, "acc").expect("resolve with no pointer, no legacy"),
            None
        );
    }

    #[test]
    fn corrupt_pointer_blocks_reads_but_write_recovers() {
        let backend = FakeSlots::new();
        backend
            .raw_put(&account_key("acc"), &password_json("legacy-pw"))
            .expect("seed legacy");
        backend
            .raw_put(&pointer_key("acc"), "not-a-version")
            .expect("seed corrupt pointer");
        assert!(
            resolve_current(&backend, "acc").is_err(),
            "reads never fall back on a corrupt pointer"
        );
        let receipt = versioned_put(&backend, "acc", &Secret::Password("new-pw".to_string()))
            .expect("write recovers with a fresh pointer");
        assert_eq!(receipt.previous_version, PreviousSecret::Unknown);
        assert_eq!(receipt.new_version, 1);
        assert_eq!(
            resolve_current(&backend, "acc").expect("resolve after recovery"),
            Some(Secret::Password("new-pw".to_string()))
        );
    }

    #[test]
    fn cache_rejects_stale_insert_after_invalidation() {
        let mut cache = SecretCache::default();
        cache.insert_current(account_key("acc"), Secret::Password("old-pw".to_string()));
        // A get captures the generation, then resolves slowly...
        let in_flight_generation = cache.generation();
        // ...while reconnect invalidates the cache.
        cache.invalidate(&account_key("acc"));
        assert!(
            !cache.insert_if_generation(
                account_key("acc"),
                Secret::Password("old-pw".to_string()),
                in_flight_generation,
            ),
            "a pre-invalidation read must not resurrect the old secret"
        );
        assert_eq!(cache.get(&account_key("acc")), None);

        // A read that started after invalidation inserts normally.
        let fresh_generation = cache.generation();
        assert!(cache.insert_if_generation(
            account_key("acc"),
            Secret::Password("new-pw".to_string()),
            fresh_generation,
        ));
        assert_eq!(
            cache.get(&account_key("acc")),
            Some(Secret::Password("new-pw".to_string()))
        );

        // A put landing during a read wins over the read's insert.
        let racing_generation = cache.generation();
        cache.insert_current(
            account_key("acc"),
            Secret::Password("rotated-pw".to_string()),
        );
        assert!(!cache.insert_if_generation(
            account_key("acc"),
            Secret::Password("new-pw".to_string()),
            racing_generation,
        ));
        assert_eq!(
            cache.get(&account_key("acc")),
            Some(Secret::Password("rotated-pw".to_string()))
        );
    }

    #[test]
    fn corrupt_pointer_rollback_keeps_new_credential_current() {
        // F6 regression: with an unreadable pre-write pointer, a persist
        // failure must NOT roll back to legacy resolution (dropping the
        // pointer would resurrect an ancient pre-versioning password);
        // the freshly written credential stays current.
        let backend = FakeSlots::new();
        backend
            .raw_put(&account_key("acc"), &password_json("legacy-pw"))
            .expect("seed legacy");
        backend
            .raw_put(&slot_key("acc", 1), &password_json("retired-pw"))
            .expect("seed stranded slot");
        backend
            .raw_put(&pointer_key("acc"), "not-a-version")
            .expect("seed corrupt pointer");
        let receipt = versioned_put(&backend, "acc", &Secret::Password("new-pw".to_string()))
            .expect("write recovers with a fresh pointer");
        assert_eq!(receipt.previous_version, PreviousSecret::Unknown);

        versioned_restore(&backend, "acc", receipt.previous_version).expect("rollback");

        assert_eq!(
            resolve_current(&backend, "acc").expect("resolve after rollback"),
            Some(Secret::Password("new-pw".to_string())),
            "the new validated credential stays current"
        );
        assert!(
            backend.has_key(&pointer_key("acc")),
            "pointer retained: legacy must not become reachable"
        );
    }

    #[test]
    fn corrupt_pointer_delete_still_sweeps_versioned_slots() {
        // Unreadable pointer at delete time must not leak the versioned
        // slots: the sweep walks upward to the first gap.
        let backend = FakeSlots::new();
        backend
            .raw_put(&account_key("acc"), &password_json("legacy-pw"))
            .expect("seed legacy");
        backend
            .raw_put(&slot_key("acc", 1), &password_json("pw-1"))
            .expect("seed v1");
        backend
            .raw_put(&slot_key("acc", 2), &password_json("pw-2"))
            .expect("seed v2");
        backend
            .raw_put(&pointer_key("acc"), "not-a-version")
            .expect("seed corrupt pointer");

        versioned_delete(&backend, "acc").expect("delete");

        assert!(!backend.has_key(&account_key("acc")), "legacy removed");
        assert!(!backend.has_key(&slot_key("acc", 1)), "v1 removed");
        assert!(!backend.has_key(&slot_key("acc", 2)), "v2 removed");
        assert!(!backend.has_key(&pointer_key("acc")), "pointer removed");
        assert_eq!(
            resolve_current(&backend, "acc").expect("resolve after delete"),
            None
        );
    }

    #[test]
    fn delete_reinsertion_window_is_closed_by_second_invalidate() {
        // KeychainStore::delete invalidates once before the sweep and
        // once after it; a get that captured the generation in between
        // must not re-insert the just-deleted secret.
        let mut cache = SecretCache::default();
        cache.insert_current(account_key("acc"), Secret::Password("old-pw".to_string()));
        // delete()'s first invalidate (before the sweep).
        cache.invalidate(&account_key("acc"));
        // A get resolving during the sweep captures this generation.
        let in_flight_generation = cache.generation();
        // delete()'s post-sweep invalidate (the fix).
        cache.invalidate(&account_key("acc"));
        assert!(
            !cache.insert_if_generation(
                account_key("acc"),
                Secret::Password("old-pw".to_string()),
                in_flight_generation,
            ),
            "a read racing the delete sweep must not resurrect the secret"
        );
        assert_eq!(cache.get(&account_key("acc")), None);
    }
    #[test]
    fn delete_legacy_failure_keeps_pointer_and_never_resurrects() {
        let backend = seeded_backend();
        backend.fail_delete_exact(Some(&slot_key("acc", 0)));
        assert!(
            versioned_delete(&backend, "acc").is_err(),
            "legacy delete failure is reported"
        );
        assert!(
            backend.has_key(&pointer_key("acc")),
            "pointer retained so resolution cannot fall back to legacy"
        );
        assert!(
            backend.has_key(&account_key("acc")),
            "legacy slot survived its synthetic failure"
        );
        assert!(
            resolve_current(&backend, "acc").is_err(),
            "current slot is gone: corrupt pointer, never the legacy secret"
        );
    }

    #[test]
    fn delete_current_slot_failure_still_removes_pointer_and_legacy() {
        let backend = seeded_backend();
        backend.fail_delete_exact(Some(&slot_key("acc", 2)));
        assert!(
            versioned_delete(&backend, "acc").is_err(),
            "orphaned current slot is reported (callers log and proceed)"
        );
        assert!(!backend.has_key(&pointer_key("acc")), "pointer removed");
        assert!(!backend.has_key(&account_key("acc")), "legacy removed");
        assert_eq!(
            resolve_current(&backend, "acc").expect("resolve after delete"),
            None,
            "orphaned current slot is unreachable, no resurrection"
        );
    }

    #[test]
    fn delete_middle_slot_failure_orphans_unreachable_slot() {
        let backend = seeded_backend();
        backend.fail_delete_exact(Some(&slot_key("acc", 1)));
        assert!(versioned_delete(&backend, "acc").is_err());
        assert!(!backend.has_key(&pointer_key("acc")));
        assert!(!backend.has_key(&account_key("acc")));
        assert_eq!(
            resolve_current(&backend, "acc").expect("resolve after delete"),
            None
        );
    }

    #[test]
    fn memory_store_replace_uses_fresh_slots() {
        let store = MemoryStore::new();
        store
            .put("acc-1", &Secret::Password("first".to_string()))
            .expect("put first");
        store
            .replace("acc-1", &Secret::Password("second".to_string()))
            .expect("replace");
        assert_eq!(
            store.get("acc-1").expect("get replaced"),
            Some(Secret::Password("second".to_string()))
        );
        let slots = store.slots.lock().unwrap();
        assert!(
            slots.contains_key("account:acc-1:v1"),
            "first write in a fresh slot: {slots:?}",
        );
        assert!(
            slots.contains_key("account:acc-1:v2"),
            "replace in another fresh slot, not in place: {slots:?}",
        );
        assert!(
            !slots.contains_key("account:acc-1"),
            "legacy slot never created by versioned writes: {slots:?}",
        );
        drop(slots);
        store.delete("acc-1").expect("delete");
        assert_eq!(store.get("acc-1").expect("get after delete"), None);
        assert!(store.slots.lock().unwrap().is_empty());
    }

    #[test]
    fn legacy_copy_moves_current_secret_then_source_sweeps_clean() {
        let legacy = seeded_backend();
        let native = MemoryStore::new();
        let copied = copy_current_slot(&legacy, &native, "acc").expect("copy");
        assert_eq!(copied, Some(Secret::Password("pw-2".to_string())));
        assert_eq!(
            native.get("acc").expect("native get"),
            Some(Secret::Password("pw-2".to_string()))
        );
        versioned_delete(&legacy, "acc").expect("sweep legacy");
        assert!(legacy.map.lock().unwrap().is_empty());
        assert_eq!(
            native.get("acc").expect("native get after sweep"),
            Some(Secret::Password("pw-2".to_string()))
        );
    }

    #[test]
    fn reconnect_before_first_read_can_roll_back_after_legacy_cleanup() {
        let legacy = seeded_backend();
        let native = MemoryStore::new();
        let old = copy_current_slot(&legacy, &native, "acc").unwrap();
        let new = Secret::Password("replacement".into());
        let receipt = native.put("acc", &new).unwrap();
        assert_eq!(
            copy_current_slot(&legacy, &native, "acc").unwrap(),
            Some(new)
        );
        versioned_delete(&legacy, "acc").unwrap();
        native
            .restore_version("acc", receipt.previous_version)
            .unwrap();
        assert_eq!(native.get("acc").unwrap(), old);
    }

    #[test]
    fn legacy_copy_failure_leaves_source_untouched() {
        let legacy = seeded_backend();
        let before = legacy.map.lock().unwrap().clone();
        let native = FakeSlots::new();
        native.fail_put_matching(Some(":v"));
        assert!(copy_current_slot(&legacy, &native, "acc").is_err());
        assert_eq!(*legacy.map.lock().unwrap(), before);
    }

    #[test]
    fn legacy_copy_with_nothing_stored_writes_nothing() {
        let legacy = FakeSlots::new();
        let native = MemoryStore::new();
        assert_eq!(
            copy_current_slot(&legacy, &native, "acc").expect("copy"),
            None
        );
        assert!(native.slots.lock().unwrap().is_empty());
    }
}
