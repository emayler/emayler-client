use rusqlite::{params, Row};

use crate::error::{StorageError, StorageResult};
use crate::records::TemplateRecord;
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

const TEMPLATE_COLUMNS: &str =
    "id, account_id, name, subject, body, to_json, cc_json, bcc_json, created_at, updated_at";

fn recipients_from_row(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<Vec<String>>> {
    let json: Option<String> = row.get(column)?;
    // A corrupt recipients payload degrades to "unset" rather than
    // failing the whole listing; the column is only ever written by
    // upsert_template from a typed Vec<String>.
    Ok(match &json {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(text).ok(),
        _ => None,
    })
}

fn template_from_row(row: &Row<'_>) -> rusqlite::Result<TemplateRecord> {
    Ok(TemplateRecord {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        name: row.get("name")?,
        subject: row.get("subject")?,
        body: row.get("body")?,
        to: recipients_from_row(row, "to_json")?,
        cc: recipients_from_row(row, "cc_json")?,
        bcc: recipients_from_row(row, "bcc_json")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn get_template_conn(
    conn: &rusqlite::Connection,
    template_id: &str,
) -> StorageResult<Option<TemplateRecord>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {TEMPLATE_COLUMNS} FROM email_templates WHERE id = ?1"
    ))?;
    let mut rows = stmt.query(params![template_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(template_from_row(row)?)),
        None => Ok(None),
    }
}

fn get_template_by_name_conn(
    conn: &rusqlite::Connection,
    account_id: &str,
    name: &str,
) -> StorageResult<Option<TemplateRecord>> {
    // COLLATE NOCASE makes the conflict lookup match the upstream
    // case-insensitive name check; the UNIQUE(account_id, name) index
    // underneath stays exact-case.
    let mut stmt = conn.prepare(&format!(
        "SELECT {TEMPLATE_COLUMNS} FROM email_templates WHERE account_id = ?1 AND name COLLATE NOCASE = ?2"
    ))?;
    let mut rows = stmt.query(params![account_id, name])?;
    match rows.next()? {
        Some(row) => Ok(Some(template_from_row(row)?)),
        None => Ok(None),
    }
}

fn recipients_to_json(recipients: &Option<Vec<String>>) -> StorageResult<Option<String>> {
    match recipients {
        Some(list) => Ok(Some(serde_json::to_string(list)?)),
        None => Ok(None),
    }
}

impl Storage {
    /// Inserts or updates a template. The identity of a template is its
    /// (account, name) pair, matched case-insensitively like upstream:
    /// upserting a name that already exists for the account updates
    /// that row in place (keeping its id and created_at) instead of
    /// creating a second template. Upserting an existing id under a new
    /// name renames it. Returns the stored record.
    pub fn upsert_template(&self, template: &TemplateRecord) -> StorageResult<TemplateRecord> {
        require_nonempty("template.id", &template.id)?;
        require_nonempty("template.account_id", &template.account_id)?;
        require_nonempty("template.name", &template.name)?;
        let now = now_iso8601();
        let created_at = if template.created_at.is_empty() {
            now.clone()
        } else {
            template.created_at.clone()
        };
        let updated_at = if template.updated_at.is_empty() {
            now
        } else {
            template.updated_at.clone()
        };
        let to_json = recipients_to_json(&template.to)?;
        let cc_json = recipients_to_json(&template.cc)?;
        let bcc_json = recipients_to_json(&template.bcc)?;
        let stored_id = {
            let mut conn = self.lock()?;
            let tx = conn.transaction()?;
            let by_name = get_template_by_name_conn(&tx, &template.account_id, &template.name)?;
            let by_id = get_template_conn(&tx, &template.id)?;
            if let Some(existing) = &by_id {
                if existing.account_id != template.account_id {
                    return Err(invalid(format!(
                        "template {} belongs to another account",
                        template.id
                    )));
                }
            }
            // The row to update (if any): the by-name row wins, so a
            // fresh id under an existing name updates that row; the
            // by-id row is next (rename). Two different rows matching
            // by name and by id is ambiguous and rejected.
            let target_id: Option<String> = match (&by_name, &by_id) {
                (Some(named), Some(existing)) if named.id != existing.id => {
                    return Err(invalid(format!(
                        "a template named {:?} already exists for this account",
                        template.name
                    )));
                }
                (Some(named), _) => Some(named.id.clone()),
                (None, Some(existing)) => Some(existing.id.clone()),
                (None, None) => None,
            };
            let stored_id = match target_id {
                Some(id) => {
                    tx.execute(
                        "UPDATE email_templates SET name = ?1, subject = ?2, body = ?3, to_json = ?4, cc_json = ?5, bcc_json = ?6, updated_at = ?7 WHERE id = ?8",
                        params![
                            template.name,
                            template.subject,
                            template.body,
                            to_json,
                            cc_json,
                            bcc_json,
                            updated_at,
                            id,
                        ],
                    )?;
                    id
                }
                None => {
                    tx.execute(
                        "INSERT INTO email_templates(id, account_id, name, subject, body, to_json, cc_json, bcc_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![
                            template.id,
                            template.account_id,
                            template.name,
                            template.subject,
                            template.body,
                            to_json,
                            cc_json,
                            bcc_json,
                            created_at,
                            updated_at,
                        ],
                    )?;
                    template.id.clone()
                }
            };
            tx.commit()?;
            stored_id
        };
        match self.get_template(&stored_id)? {
            Some(stored) => Ok(stored),
            None => Err(StorageError::NotFound(format!("template {stored_id}"))),
        }
    }

    /// Fetches one template by id, or None when it does not exist.
    pub fn get_template(&self, template_id: &str) -> StorageResult<Option<TemplateRecord>> {
        let conn = self.lock()?;
        get_template_conn(&conn, template_id)
    }

    /// Fetches one template by (account, name), case-insensitively, or
    /// None when the account has no template with that name.
    pub fn get_template_by_name(
        &self,
        account_id: &str,
        name: &str,
    ) -> StorageResult<Option<TemplateRecord>> {
        let conn = self.lock()?;
        get_template_by_name_conn(&conn, account_id, name)
    }

    /// Lists all templates of an account, most recently updated first
    /// (the upstream findManyEmailTemplates ordering). The rowid
    /// tie-break keeps same-second rows newest-first too.
    pub fn list_templates(&self, account_id: &str) -> StorageResult<Vec<TemplateRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {TEMPLATE_COLUMNS} FROM email_templates WHERE account_id = ?1 ORDER BY updated_at DESC, rowid DESC"
        ))?;
        let templates = stmt
            .query_map(params![account_id], template_from_row)?
            .collect::<Result<Vec<TemplateRecord>, rusqlite::Error>>()?;
        Ok(templates)
    }

    /// Deletes one template owned by the account. Returns whether a
    /// row was deleted (a template of another account is untouched).
    pub fn delete_template(&self, account_id: &str, template_id: &str) -> StorageResult<bool> {
        let conn = self.lock()?;
        let deleted = conn.execute(
            "DELETE FROM email_templates WHERE id = ?1 AND account_id = ?2",
            params![template_id, account_id],
        )?;
        Ok(deleted > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_crud_and_name_upsert() {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&crate::records::AccountRecord::new(
                "acc-1",
                "me@example.com",
                "imap",
            ))
            .expect("account");
        let created = storage
            .upsert_template(&TemplateRecord {
                subject: Some("Following up".to_string()),
                body: Some("<p>Hi</p>".to_string()),
                to: Some(vec!["a@example.com".to_string()]),
                ..TemplateRecord::new("tpl-1", "acc-1", "Follow-up")
            })
            .expect("create");
        assert_eq!(created.id, "tpl-1");
        assert_eq!(created.to, Some(vec!["a@example.com".to_string()]));
        assert!(created.cc.is_none() && created.bcc.is_none());
        assert!(!created.created_at.is_empty());

        // A fresh id under the same (account, name) updates the
        // existing row instead of inserting a second template.
        let updated = storage
            .upsert_template(&TemplateRecord {
                subject: Some("Ping".to_string()),
                body: Some("<p>Hello again</p>".to_string()),
                ..TemplateRecord::new("tpl-2", "acc-1", "Follow-up")
            })
            .expect("name-conflict upsert");
        assert_eq!(updated.id, "tpl-1", "existing row keeps its id");
        assert_eq!(updated.subject.as_deref(), Some("Ping"));
        assert_eq!(updated.created_at, created.created_at);
        assert!(updated.to.is_none(), "recipients replaced by the upsert");
        assert_eq!(storage.list_templates("acc-1").expect("list").len(), 1);
        assert!(storage.get_template("tpl-2").expect("get").is_none());

        // The name match is case-insensitive, like upstream.
        let recased = storage
            .upsert_template(&TemplateRecord {
                subject: Some("Ping 2".to_string()),
                ..TemplateRecord::new("tpl-3", "acc-1", "follow-up")
            })
            .expect("case-insensitive conflict");
        assert_eq!(recased.id, "tpl-1");
        assert_eq!(
            storage
                .get_template_by_name("acc-1", "FOLLOW-UP")
                .expect("by name")
                .expect("present")
                .subject
                .as_deref(),
            Some("Ping 2")
        );

        // Renaming by id works, and renaming onto a taken name fails.
        let renamed = storage
            .upsert_template(&TemplateRecord {
                name: "Re-engage".to_string(),
                ..recased.clone()
            })
            .expect("rename by id");
        assert_eq!(renamed.id, "tpl-1");
        assert_eq!(renamed.name, "Re-engage");
        storage
            .upsert_template(&TemplateRecord::new("tpl-9", "acc-1", "Second"))
            .expect("second template");
        let conflict = storage.upsert_template(&TemplateRecord {
            name: "Second".to_string(),
            ..renamed.clone()
        });
        assert!(
            matches!(conflict, Err(StorageError::InvalidInput(_))),
            "{conflict:?}"
        );
        assert_eq!(storage.list_templates("acc-1").expect("list").len(), 2);

        // Deletes are account-scoped.
        assert!(!storage
            .delete_template("acc-2", "tpl-1")
            .expect("foreign delete"));
        assert!(storage.delete_template("acc-1", "tpl-1").expect("delete"));
        assert!(storage.get_template("tpl-1").expect("get gone").is_none());
        assert!(!storage
            .delete_template("acc-1", "tpl-1")
            .expect("delete again"));
        assert_eq!(storage.list_templates("acc-1").expect("list").len(), 1);
    }

    #[test]
    fn template_list_orders_by_updated_at_desc() {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&crate::records::AccountRecord::new(
                "acc-1",
                "me@example.com",
                "imap",
            ))
            .expect("account");
        for (id, name, updated) in [
            ("tpl-a", "Alpha", "2026-01-01T09:00:00Z"),
            ("tpl-b", "Beta", "2026-01-03T09:00:00Z"),
            ("tpl-c", "Gamma", "2026-01-02T09:00:00Z"),
        ] {
            storage
                .upsert_template(&TemplateRecord {
                    updated_at: updated.to_string(),
                    created_at: updated.to_string(),
                    ..TemplateRecord::new(id, "acc-1", name)
                })
                .expect("create");
        }
        assert_eq!(
            storage
                .list_templates("acc-1")
                .expect("list")
                .iter()
                .map(|t| t.id.clone())
                .collect::<Vec<_>>(),
            vec![
                "tpl-b".to_string(),
                "tpl-c".to_string(),
                "tpl-a".to_string()
            ]
        );
    }
}
