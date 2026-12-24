use mail_core::LabelColor;
use rusqlite::{params, Row};

use crate::error::{StorageError, StorageResult};
use crate::records::LabelRecord;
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

const LABEL_COLUMNS: &str = "id, account_id, name, color, type, created_at, updated_at";

fn label_from_row(row: &Row<'_>) -> rusqlite::Result<LabelRecord> {
    let color_json: Option<String> = row.get("color")?;
    let color: Option<LabelColor> = match &color_json {
        // A corrupt color payload degrades to "no color" rather than
        // failing the whole label listing; labels.color is only ever
        // written by upsert_label from a typed LabelColor.
        Some(text) if !text.trim().is_empty() => serde_json::from_str(text).ok(),
        _ => None,
    };
    Ok(LabelRecord {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        name: row.get("name")?,
        color,
        r#type: row.get("type")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn get_label_conn(
    conn: &rusqlite::Connection,
    label_id: &str,
) -> StorageResult<Option<LabelRecord>> {
    let mut stmt = conn.prepare(&format!("SELECT {LABEL_COLUMNS} FROM labels WHERE id = ?1"))?;
    let mut rows = stmt.query(params![label_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(label_from_row(row)?)),
        None => Ok(None),
    }
}

impl Storage {
    /// Inserts or updates a label by id (rename/recolor goes through the
    /// same upsert). Empty timestamps are filled with the current time;
    /// an existing row keeps its original created_at. Returns the stored
    /// record. A name collision with a different label of the same
    /// account surfaces as a SQLite error from the UNIQUE constraint.
    pub fn upsert_label(&self, label: &LabelRecord) -> StorageResult<LabelRecord> {
        require_nonempty("label.id", &label.id)?;
        require_nonempty("label.account_id", &label.account_id)?;
        require_nonempty("label.name", &label.name)?;
        let label_type = if label.r#type.trim().is_empty() {
            "user".to_string()
        } else {
            label.r#type.trim().to_ascii_lowercase()
        };
        if label_type != "user" && label_type != "system" {
            return Err(invalid(format!(
                "unsupported label type {:?} (expected user or system)",
                label.r#type
            )));
        }
        let now = now_iso8601();
        let created_at = if label.created_at.is_empty() {
            now.clone()
        } else {
            label.created_at.clone()
        };
        let updated_at = if label.updated_at.is_empty() {
            now
        } else {
            label.updated_at.clone()
        };
        let color_json: Option<String> = match &label.color {
            Some(color) => Some(serde_json::to_string(color)?),
            None => None,
        };
        {
            let mut conn = self.lock()?;
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO labels(id, account_id, name, color, type, created_at, updated_at)                  VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)                  ON CONFLICT(id) DO UPDATE SET                      account_id = excluded.account_id,                      name = excluded.name,                      color = excluded.color,                      type = excluded.type,                      updated_at = excluded.updated_at",
                params![
                    label.id,
                    label.account_id,
                    label.name,
                    color_json,
                    label_type,
                    created_at,
                    updated_at,
                ],
            )?;
            tx.commit()?;
        }
        match self.get_label(&label.id)? {
            Some(stored) => Ok(stored),
            None => Err(StorageError::NotFound(format!("label {}", label.id))),
        }
    }

    /// Fetches one label by id, or None when it does not exist.
    pub fn get_label(&self, label_id: &str) -> StorageResult<Option<LabelRecord>> {
        let conn = self.lock()?;
        get_label_conn(&conn, label_id)
    }

    /// Lists all labels of an account, ordered by name then id.
    pub fn list_labels(&self, account_id: &str) -> StorageResult<Vec<LabelRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {LABEL_COLUMNS} FROM labels WHERE account_id = ?1              ORDER BY name ASC, id ASC"
        ))?;
        let labels = stmt
            .query_map(params![account_id], label_from_row)?
            .collect::<Result<Vec<LabelRecord>, rusqlite::Error>>()?;
        Ok(labels)
    }

    /// Deletes a label and every thread membership carrying it. Returns
    /// whether a label row was deleted.
    pub fn delete_label(&self, account_id: &str, label_id: &str) -> StorageResult<bool> {
        require_nonempty("account_id", account_id)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM thread_labels WHERE account_id = ?1 AND label_id = ?2",
            params![account_id, label_id],
        )?;
        let deleted = tx.execute(
            "DELETE FROM labels WHERE id = ?1 AND account_id = ?2",
            params![label_id, account_id],
        )?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    /// Adds or removes one thread_label membership. Thread ids are not
    /// foreign keys: threads exist implicitly through their messages,
    /// and the threads summary table is optional.
    pub fn set_thread_label(
        &self,
        account_id: &str,
        thread_id: &str,
        label_id: &str,
        present: bool,
    ) -> StorageResult<()> {
        require_nonempty("account_id", account_id)?;
        require_nonempty("thread_id", thread_id)?;
        require_nonempty("label_id", label_id)?;
        let conn = self.lock()?;
        if present {
            conn.execute(
                "INSERT OR IGNORE INTO thread_labels(account_id, thread_id, label_id) VALUES (?1, ?2, ?3)",
                params![account_id, thread_id, label_id],
            )?;
        } else {
            conn.execute(
                "DELETE FROM thread_labels WHERE account_id = ?1 AND thread_id = ?2 AND label_id = ?3",
                params![account_id, thread_id, label_id],
            )?;
        }
        Ok(())
    }

    /// Lists the label ids attached to a thread, ordered by label id.
    pub fn list_thread_labels(
        &self,
        account_id: &str,
        thread_id: &str,
    ) -> StorageResult<Vec<String>> {
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT label_id FROM thread_labels WHERE account_id = ?1 AND thread_id = ?2 ORDER BY label_id ASC",
        )?;
        let ids = stmt
            .query_map(params![account_id, thread_id], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<String>, rusqlite::Error>>()?;
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::LabelColor;

    #[test]
    fn label_crud_and_thread_membership() {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&crate::records::AccountRecord::new(
                "acc-1",
                "me@example.com",
                "imap",
            ))
            .expect("account");
        let created = storage
            .upsert_label(&LabelRecord {
                color: Some(LabelColor {
                    background_color: "#111".to_string(),
                    text_color: "#eee".to_string(),
                }),
                ..LabelRecord::new("label-1", "acc-1", "Design")
            })
            .expect("create");
        assert_eq!(created.name, "Design");
        assert_eq!(created.r#type, "user");
        assert!(!created.created_at.is_empty());

        let renamed = storage
            .upsert_label(&LabelRecord {
                name: "Design Work".to_string(),
                color: None,
                ..created.clone()
            })
            .expect("rename via upsert");
        assert_eq!(renamed.name, "Design Work");
        assert_eq!(renamed.created_at, created.created_at);
        assert!(renamed.color.is_none());
        assert_eq!(storage.list_labels("acc-1").expect("list").len(), 1);

        storage
            .set_thread_label("acc-1", "t-1", "label-1", true)
            .expect("attach");
        storage
            .set_thread_label("acc-1", "t-1", "label-1", true)
            .expect("attach again");
        assert_eq!(
            storage
                .list_thread_labels("acc-1", "t-1")
                .expect("memberships"),
            vec!["label-1".to_string()]
        );
        assert!(storage.delete_label("acc-1", "label-1").expect("delete"));
        assert!(storage.get_label("label-1").expect("get gone").is_none());
        assert!(storage
            .list_thread_labels("acc-1", "t-1")
            .expect("memberships after delete")
            .is_empty());
        assert!(!storage
            .delete_label("acc-1", "label-1")
            .expect("delete again"));
    }
}
