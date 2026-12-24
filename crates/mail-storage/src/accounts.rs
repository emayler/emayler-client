use mail_core::{AccountSummary, Mailbox};
use rusqlite::{params, Row};

use crate::error::{StorageError, StorageResult};
use crate::records::{AccountRecord, ImapSettings};
use crate::{now_iso8601, Storage};

fn invalid(message: impl Into<String>) -> StorageError {
    StorageError::InvalidInput(message.into())
}

fn require_nonempty(field: &str, value: &str) -> StorageResult<()> {
    if value.trim().is_empty() {
        return Err(invalid(format!("{field} must not be empty")));
    }
    Ok(())
}

fn account_from_row(row: &Row<'_>) -> rusqlite::Result<AccountRecord> {
    Ok(AccountRecord {
        id: row.get("id")?,
        email: row.get("email")?,
        name: row.get("name")?,
        provider_id: row.get("provider_id")?,
        status: row.get("status")?,
        is_default: row.get::<_, i64>("is_default")? != 0,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

const ACCOUNT_COLUMNS: &str =
    "id, email, name, provider_id, status, is_default, created_at, updated_at";

impl Storage {
    /// Count local work without materializing message bodies or attachments.
    pub fn removal_summary(&self, account: Option<&str>) -> StorageResult<(i64, i64, i64)> {
        Ok(self.lock()?.query_row(
            "SELECT (SELECT count(*) FROM accounts WHERE ?1 IS NULL OR id=?1),
                    (SELECT count(*) FROM drafts WHERE ?1 IS NULL OR account_id=?1),
                    (SELECT count(*) FROM outbox WHERE (?1 IS NULL OR account_id=?1)
                     AND (kind IS NULL OR kind='send')
                     AND state IN ('held','queued','sending','failed','dead','uncertain'))",
            params![account],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?)
    }

    /// Inserts or updates an account by id. When is_default is true every
    /// other account loses the default flag in the same transaction. Empty
    /// timestamps are filled with the current time; an existing row keeps
    /// its original created_at. Provider id must be one of the schema CHECK
    /// values (imap, gmail, microsoft).
    pub fn upsert_account(&self, account: &AccountRecord) -> StorageResult<()> {
        require_nonempty("account.id", &account.id)?;
        require_nonempty("account.email", &account.email)?;
        match account.provider_id.as_str() {
            "imap" | "gmail" | "microsoft" => {}
            other => {
                return Err(invalid(format!(
                    "unsupported provider_id {other:?} (expected imap, gmail, or microsoft)"
                )))
            }
        }
        let now = now_iso8601();
        let created_at = if account.created_at.is_empty() {
            now.clone()
        } else {
            account.created_at.clone()
        };
        let updated_at = if account.updated_at.is_empty() {
            now
        } else {
            account.updated_at.clone()
        };
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        if account.is_default {
            tx.execute(
                "UPDATE accounts SET is_default = 0 WHERE id != ?1",
                params![account.id],
            )?;
        }
        tx.execute(
            "INSERT INTO accounts(id, email, name, provider_id, status, is_default, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(id) DO UPDATE SET \
                 email = excluded.email, \
                 name = excluded.name, \
                 provider_id = excluded.provider_id, \
                 status = excluded.status, \
                 is_default = excluded.is_default, \
                 updated_at = excluded.updated_at",
            params![
                account.id,
                account.email,
                account.name,
                account.provider_id,
                account.status,
                i64::from(account.is_default),
                created_at,
                updated_at,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Convenience wrapper: upserts a wire AccountSummary, preserving
    /// existing timestamps when the account already exists.
    pub fn upsert_account_summary(&self, summary: &AccountSummary) -> StorageResult<()> {
        let existing = self.get_account(&summary.id)?;
        let (created_at, updated_at) = match &existing {
            Some(record) => (record.created_at.clone(), now_iso8601()),
            None => (now_iso8601(), now_iso8601()),
        };
        self.upsert_account(&AccountRecord::from_summary(
            summary, created_at, updated_at,
        ))
    }

    pub fn update_oauth_name(&self, id: &str, email: &str, name: &str) -> StorageResult<bool> {
        Ok(self.lock()?.execute(
            "UPDATE accounts SET name = ?3, updated_at = ?4
             WHERE id = ?1 AND email = ?2 AND name IS NOT ?3
             AND EXISTS (SELECT 1 FROM imap_settings WHERE account_id = ?1
                         AND auth_method = 'xoauth2' AND imap_host = 'imap.emayler.com')",
            params![id, email, name, now_iso8601()],
        )? > 0)
    }

    /// Fetches one account by id, or None when it does not exist.
    pub fn get_account(&self, account_id: &str) -> StorageResult<Option<AccountRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE id = ?1"
        ))?;
        let mut rows = stmt.query(params![account_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(account_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Lists all accounts, default account first, then oldest first.
    pub fn list_accounts(&self) -> StorageResult<Vec<AccountRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {ACCOUNT_COLUMNS} FROM accounts \
             ORDER BY is_default DESC, created_at ASC, email ASC"
        ))?;
        let records = stmt
            .query_map([], account_from_row)?
            .collect::<Result<Vec<AccountRecord>, rusqlite::Error>>()?;
        Ok(records)
    }

    /// Lists accounts in wire AccountSummary shape.
    pub fn list_account_summaries(&self) -> StorageResult<Vec<AccountSummary>> {
        Ok(self
            .list_accounts()?
            .iter()
            .map(AccountRecord::summary)
            .collect())
    }

    /// Deletes an account. Foreign keys cascade to its IMAP settings,
    /// mailboxes, messages, blobs, threads, and drafts. Returns whether a
    /// row was deleted.
    pub fn delete_account(&self, account_id: &str) -> StorageResult<bool> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        // Purge queued payloads attributable to this account: the outbox
        // table has no account FK, so without this a "wipe" left full
        // message bodies behind (audit R2 P1-10). Bare (unwrapped)
        // payloads carry no account marker and are not attributable.
        // Draft ops (`appendDraft`/`deleteDraft`) serialize `account_id`.
        tx.execute(
            "DELETE FROM outbox WHERE json_extract(payload_json, '$.accountId') = ?1 \
             OR json_extract(payload_json, '$.account_id') = ?1 OR account_id = ?1",
            params![account_id],
        )?;
        tx.execute(
            "DELETE FROM settings WHERE key LIKE ?1",
            params![format!("plainTextRepair%:{account_id}")],
        )?;
        tx.execute(
            "DELETE FROM settings WHERE instr(key, ?1) = 1",
            params![format!("senderAliases.v1:{account_id}:")],
        )?;
        tx.execute("DELETE FROM settings WHERE key = ?1", params![format!("mailPrefs:{account_id}")])?;
        tx.execute("DELETE FROM settings WHERE key = ?1", params![format!("lastSync:{account_id}")])?;
        let deleted = tx.execute("DELETE FROM accounts WHERE id = ?1", params![account_id])?;
        if deleted > 0 {
            let has_default: i64 = tx.query_row(
                "SELECT COUNT(*) FROM accounts WHERE is_default = 1",
                [],
                |row| row.get(0),
            )?;
            if has_default == 0 {
                tx.execute(
                    "UPDATE accounts SET is_default = 1 WHERE id = (SELECT id FROM accounts ORDER BY created_at ASC LIMIT 1)",
                    [],
                )?;
            }
        }
        tx.commit()?;
        Ok(deleted > 0)
    }

    /// Marks an account as the default account (clearing the flag on all
    /// others). NotFound when the account does not exist.
    pub fn set_default_account(&self, account_id: &str) -> StorageResult<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE accounts SET is_default = 0 WHERE is_default != 0",
            [],
        )?;
        let updated = tx.execute(
            "UPDATE accounts SET is_default = 1, updated_at = ?2 WHERE id = ?1",
            params![account_id, now_iso8601()],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("account {account_id}")));
        }
        tx.commit()?;
        Ok(())
    }

    /// Inserts or updates the IMAP/SMTP settings for an account. Security
    /// values must be "tls" or "starttls" (case-insensitive input is stored
    /// lowercased); auth_method must be "password" or "xoauth2".
    pub fn upsert_imap_settings(&self, settings: &ImapSettings) -> StorageResult<()> {
        require_nonempty("imap_settings.account_id", &settings.account_id)?;
        require_nonempty("imap_settings.imap_host", &settings.imap_host)?;
        require_nonempty("imap_settings.imap_username", &settings.imap_username)?;
        require_nonempty("imap_settings.smtp_host", &settings.smtp_host)?;
        require_nonempty("imap_settings.smtp_username", &settings.smtp_username)?;
        if settings.imap_port == 0 || settings.smtp_port == 0 {
            return Err(invalid("imap/smtp ports must not be 0"));
        }
        let normalize = |field: &str, value: &str, allowed: &[&str]| -> StorageResult<String> {
            let lowered = value.trim().to_ascii_lowercase();
            if allowed.contains(&lowered.as_str()) {
                Ok(lowered)
            } else {
                Err(invalid(format!(
                    "{field} {value:?} is not one of {allowed:?}"
                )))
            }
        };
        // 'plain' is accepted for dev/test builds (client feature dev-greenmail;
        // schema migration 0003). Release transports refuse plaintext sockets.
        let imap_security = normalize(
            "imap_security",
            &settings.imap_security,
            &["tls", "starttls", "plain"],
        )?;
        let smtp_security = normalize(
            "smtp_security",
            &settings.smtp_security,
            &["tls", "starttls", "plain"],
        )?;
        let auth_method = normalize(
            "auth_method",
            &settings.auth_method,
            &["password", "xoauth2"],
        )?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO imap_settings(account_id, imap_host, imap_port, imap_security, \
                 imap_username, smtp_host, smtp_port, smtp_security, smtp_username, \
                 auth_method, server_saves_sent) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
             ON CONFLICT(account_id) DO UPDATE SET \
                 imap_host = excluded.imap_host, \
                 imap_port = excluded.imap_port, \
                 imap_security = excluded.imap_security, \
                 imap_username = excluded.imap_username, \
                 smtp_host = excluded.smtp_host, \
                 smtp_port = excluded.smtp_port, \
                 smtp_security = excluded.smtp_security, \
                 smtp_username = excluded.smtp_username, \
                 auth_method = excluded.auth_method, \
                 server_saves_sent = excluded.server_saves_sent",
            params![
                settings.account_id,
                settings.imap_host,
                i64::from(settings.imap_port),
                imap_security,
                settings.imap_username,
                settings.smtp_host,
                i64::from(settings.smtp_port),
                smtp_security,
                settings.smtp_username,
                auth_method,
                i64::from(settings.server_saves_sent),
            ],
        )?;
        Ok(())
    }

    /// Fetches IMAP settings for an account, or None when unset.
    pub fn get_imap_settings(&self, account_id: &str) -> StorageResult<Option<ImapSettings>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT account_id, imap_host, imap_port, imap_security, imap_username, \
                    smtp_host, smtp_port, smtp_security, smtp_username, auth_method, \
                    server_saves_sent \
             FROM imap_settings WHERE account_id = ?1",
        )?;
        let mut rows = stmt.query(params![account_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(ImapSettings {
                account_id: row.get("account_id")?,
                imap_host: row.get("imap_host")?,
                imap_port: u16::try_from(row.get::<_, i64>("imap_port")?).unwrap_or(0),
                imap_security: row.get("imap_security")?,
                imap_username: row.get("imap_username")?,
                smtp_host: row.get("smtp_host")?,
                smtp_port: u16::try_from(row.get::<_, i64>("smtp_port")?).unwrap_or(0),
                smtp_security: row.get("smtp_security")?,
                smtp_username: row.get("smtp_username")?,
                auth_method: row.get("auth_method")?,
                server_saves_sent: row.get::<_, i64>("server_saves_sent")? != 0,
            })),
            None => Ok(None),
        }
    }

    /// Deletes IMAP settings for an account. Usually unnecessary because
    /// deleting the account cascades. Returns whether a row was deleted.
    pub fn delete_imap_settings(&self, account_id: &str) -> StorageResult<bool> {
        let conn = self.lock()?;
        let deleted = conn.execute(
            "DELETE FROM imap_settings WHERE account_id = ?1",
            params![account_id],
        )?;
        Ok(deleted > 0)
    }
}

fn mailbox_from_row(row: &Row<'_>) -> rusqlite::Result<Mailbox> {
    Ok(Mailbox {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        name: row.get("name")?,
        delimiter: row.get("delimiter")?,
        special_use: row.get("special_use")?,
        uidvalidity: u64::try_from(row.get::<_, i64>("uidvalidity")?).unwrap_or(0),
        last_uid: u64::try_from(row.get::<_, i64>("last_uid")?).unwrap_or(0),
        last_sync_at: row.get("last_sync_at")?,
    })
}

const MAILBOX_COLUMNS: &str =
    "id, account_id, name, delimiter, special_use, uidvalidity, last_uid, last_sync_at";

impl Storage {
    /// Inserts or updates a mailbox, keyed by (account_id, name). When a
    /// mailbox with the same name already exists under a different id, the
    /// existing id is kept and returned, so message rows never orphan.
    /// Returns the stored mailbox id.
    pub fn upsert_mailbox(&self, mailbox: &Mailbox) -> StorageResult<String> {
        require_nonempty("mailbox.id", &mailbox.id)?;
        require_nonempty("mailbox.account_id", &mailbox.account_id)?;
        require_nonempty("mailbox.name", &mailbox.name)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO mailboxes(id, account_id, name, delimiter, special_use, \
                 uidvalidity, last_uid, last_sync_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(account_id, name) DO UPDATE SET \
                 delimiter = excluded.delimiter, \
                 special_use = excluded.special_use, \
                 uidvalidity = excluded.uidvalidity, \
                 last_uid = excluded.last_uid, \
                 last_sync_at = excluded.last_sync_at",
            params![
                mailbox.id,
                mailbox.account_id,
                mailbox.name,
                mailbox.delimiter,
                mailbox.special_use,
                i64::try_from(mailbox.uidvalidity)
                    .map_err(|_| invalid("mailbox.uidvalidity exceeds i64 range"))?,
                i64::try_from(mailbox.last_uid)
                    .map_err(|_| invalid("mailbox.last_uid exceeds i64 range"))?,
                mailbox.last_sync_at,
            ],
        )?;
        let stored_id: String = conn.query_row(
            "SELECT id FROM mailboxes WHERE account_id = ?1 AND name = ?2",
            params![mailbox.account_id, mailbox.name],
            |row| row.get(0),
        )?;
        Ok(stored_id)
    }

    /// Fetches one mailbox by id, or None when it does not exist.
    pub fn get_mailbox(&self, mailbox_id: &str) -> StorageResult<Option<Mailbox>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {MAILBOX_COLUMNS} FROM mailboxes WHERE id = ?1"
        ))?;
        let mut rows = stmt.query(params![mailbox_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(mailbox_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Lists all mailboxes of an account, ordered by name.
    pub fn list_mailboxes(&self, account_id: &str) -> StorageResult<Vec<Mailbox>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {MAILBOX_COLUMNS} FROM mailboxes WHERE account_id = ?1 ORDER BY name ASC"
        ))?;
        let mailboxes = stmt
            .query_map(params![account_id], mailbox_from_row)?
            .collect::<Result<Vec<Mailbox>, rusqlite::Error>>()?;
        Ok(mailboxes)
    }

    /// Updates sync state (UIDVALIDITY, last UID, last sync time) after a
    /// completed sync pass. A None last_sync_at keeps the stored value.
    /// NotFound when the mailbox does not exist.
    pub fn update_sync_state(
        &self,
        mailbox_id: &str,
        uidvalidity: u64,
        last_uid: u64,
        last_sync_at: Option<&str>,
    ) -> StorageResult<()> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE mailboxes SET uidvalidity = ?2, last_uid = ?3, \
                    last_sync_at = COALESCE(?4, last_sync_at) \
             WHERE id = ?1",
            params![
                mailbox_id,
                i64::try_from(uidvalidity).map_err(|_| invalid("uidvalidity exceeds i64 range"))?,
                i64::try_from(last_uid).map_err(|_| invalid("last_uid exceeds i64 range"))?,
                last_sync_at,
            ],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("mailbox {mailbox_id}")));
        }
        Ok(())
    }

    /// Deletes a mailbox. Its messages cascade. Returns whether a row was
    /// deleted.
    pub fn delete_mailbox(&self, mailbox_id: &str) -> StorageResult<bool> {
        let conn = self.lock()?;
        let deleted = conn.execute("DELETE FROM mailboxes WHERE id = ?1", params![mailbox_id])?;
        Ok(deleted > 0)
    }

    /// Evaluate the entire arrival batch in the originating mailbox, without loading bodies.
    pub fn batch_has_important(&self, account: &str, ids: &[String]) -> StorageResult<bool> {
        let conn = self.lock()?;
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages m WHERE m.account_id=?1
             AND m.thread_id IN (SELECT value FROM json_each(?2))
             AND (m.important=1 OR m.flagged=1 OR lower(m.category)='important'
             OR EXISTS(SELECT 1 FROM thread_labels t WHERE t.account_id=m.account_id
             AND t.thread_id=m.thread_id AND t.label_id='IMPORTANT')))",
            params![account, serde_json::to_string(ids)?], |row| row.get(0),
        )?)
    }

    /// Reads a settings value as JSON, or None when the key is unset.
    pub fn get_setting(&self, key: &str) -> StorageResult<Option<serde_json::Value>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT value_json FROM settings WHERE key = ?1")?;
        let mut rows = stmt.query(params![key])?;
        match rows.next()? {
            Some(row) => {
                let text: String = row.get(0)?;
                Ok(Some(serde_json::from_str(&text)?))
            }
            None => Ok(None),
        }
    }

    /// Writes a settings value as JSON, replacing any previous value.
    pub fn set_setting(&self, key: &str, value: &serde_json::Value) -> StorageResult<()> {
        require_nonempty("settings.key", key)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO settings(key, value_json) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    /// Deletes a settings key. Returns whether a row was deleted.
    pub fn delete_setting(&self, key: &str) -> StorageResult<bool> {
        let conn = self.lock()?;
        let deleted = conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(deleted > 0)
    }
}
