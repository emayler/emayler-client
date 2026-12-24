use rusqlite::{params, Row};

use crate::error::{StorageError, StorageResult};
use crate::records::{NoteRecord, NoteReorderUpdate};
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

const NOTE_COLUMNS: &str =
    "id, account_id, thread_id, content, color, is_pinned, sort_order, created_at, updated_at";

fn note_from_row(row: &Row<'_>) -> rusqlite::Result<NoteRecord> {
    Ok(NoteRecord {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        thread_id: row.get("thread_id")?,
        content: row.get("content")?,
        color: row.get("color")?,
        is_pinned: row.get::<_, i64>("is_pinned")? != 0,
        sort_order: row.get("sort_order")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn get_note_conn(conn: &rusqlite::Connection, note_id: &str) -> StorageResult<Option<NoteRecord>> {
    let mut stmt = conn.prepare(&format!("SELECT {NOTE_COLUMNS} FROM notes WHERE id = ?1"))?;
    let mut rows = stmt.query(params![note_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(note_from_row(row)?)),
        None => Ok(None),
    }
}

impl Storage {
    /// Inserts or updates a note by id. Empty timestamps are filled with
    /// the current time and an empty color becomes "default"; an
    /// existing row keeps its original created_at. Returns the stored
    /// record.
    pub fn upsert_note(&self, note: &NoteRecord) -> StorageResult<NoteRecord> {
        require_nonempty("note.id", &note.id)?;
        require_nonempty("note.account_id", &note.account_id)?;
        require_nonempty("note.thread_id", &note.thread_id)?;
        let color = if note.color.trim().is_empty() {
            "default".to_string()
        } else {
            note.color.clone()
        };
        let now = now_iso8601();
        let created_at = if note.created_at.is_empty() {
            now.clone()
        } else {
            note.created_at.clone()
        };
        let updated_at = if note.updated_at.is_empty() {
            now
        } else {
            note.updated_at.clone()
        };
        {
            let mut conn = self.lock()?;
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO notes(id, account_id, thread_id, content, color, is_pinned, sort_order, created_at, updated_at)                  VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)                  ON CONFLICT(id) DO UPDATE SET                      account_id = excluded.account_id,                      thread_id = excluded.thread_id,                      content = excluded.content,                      color = excluded.color,                      is_pinned = excluded.is_pinned,                      sort_order = excluded.sort_order,                      updated_at = excluded.updated_at",
                params![
                    note.id,
                    note.account_id,
                    note.thread_id,
                    note.content,
                    color,
                    i64::from(note.is_pinned),
                    note.sort_order,
                    created_at,
                    updated_at,
                ],
            )?;
            tx.commit()?;
        }
        match self.get_note(&note.id)? {
            Some(stored) => Ok(stored),
            None => Err(StorageError::NotFound(format!("note {}", note.id))),
        }
    }

    /// Fetches one note by id, or None when it does not exist. Callers
    /// that act on behalf of an account must check account_id
    /// themselves (the IPC layer does).
    pub fn get_note(&self, note_id: &str) -> StorageResult<Option<NoteRecord>> {
        let conn = self.lock()?;
        get_note_conn(&conn, note_id)
    }

    /// Lists the notes of one thread for one account, ordered pinned
    /// first, then by sort_order, then newest first — the upstream
    /// findManyNotesByThreadId ordering. The id tie-break only keeps
    /// same-second rows deterministic.
    pub fn list_notes(&self, account_id: &str, thread_id: &str) -> StorageResult<Vec<NoteRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {NOTE_COLUMNS} FROM notes WHERE account_id = ?1 AND thread_id = ?2              ORDER BY is_pinned DESC, sort_order ASC, created_at DESC, id ASC"
        ))?;
        let notes = stmt
            .query_map(params![account_id, thread_id], note_from_row)?
            .collect::<Result<Vec<NoteRecord>, rusqlite::Error>>()?;
        Ok(notes)
    }

    /// Deletes one note owned by the account. Returns whether a row was
    /// deleted (a note of another account is never touched).
    pub fn delete_note(&self, account_id: &str, note_id: &str) -> StorageResult<bool> {
        let conn = self.lock()?;
        let deleted = conn.execute(
            "DELETE FROM notes WHERE id = ?1 AND account_id = ?2",
            params![note_id, account_id],
        )?;
        Ok(deleted > 0)
    }

    /// The highest sort_order among the account's notes, or 0 when the
    /// account has none. Mirrors upstream findHighestNoteOrder, which
    /// scopes by user (not by thread) when assigning the next position
    /// on create.
    pub fn highest_note_order(&self, account_id: &str) -> StorageResult<i64> {
        let conn = self.lock()?;
        let highest: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort_order), 0) FROM notes WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        )?;
        Ok(highest)
    }

    /// Applies a reorder batch atomically: every entry sets the note's
    /// sort_order and, when present, its pinned flag. An empty
    /// thread_id scopes the batch to the whole account (the wire
    /// reorder payload carries no thread id); a non-empty thread_id
    /// additionally restricts matches to that thread. Like the
    /// upstream NotesManager.reorderNotes, an unknown or foreign note
    /// id fails the whole batch (NotFound) and nothing is written.
    pub fn reorder_notes(
        &self,
        account_id: &str,
        thread_id: &str,
        updates: &[NoteReorderUpdate],
    ) -> StorageResult<()> {
        require_nonempty("account_id", account_id)?;
        if updates.is_empty() {
            return Ok(());
        }
        let now = now_iso8601();
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        for update in updates {
            require_nonempty("update.id", &update.id)?;
            let is_pinned: Option<i64> = update.is_pinned.map(i64::from);
            let affected = if thread_id.trim().is_empty() {
                tx.execute(
                    "UPDATE notes SET sort_order = ?1,                      is_pinned = COALESCE(?2, is_pinned), updated_at = ?3                      WHERE id = ?4 AND account_id = ?5",
                    params![update.order, is_pinned, now, update.id, account_id],
                )?
            } else {
                tx.execute(
                    "UPDATE notes SET sort_order = ?1,                      is_pinned = COALESCE(?2, is_pinned), updated_at = ?3                      WHERE id = ?4 AND account_id = ?5 AND thread_id = ?6",
                    params![update.order, is_pinned, now, update.id, account_id, thread_id],
                )?
            };
            if affected == 0 {
                return Err(StorageError::NotFound(format!("note {}", update.id)));
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(storage: &Storage) {
        storage
            .upsert_account(&crate::records::AccountRecord::new(
                "acc-1",
                "me@example.com",
                "imap",
            ))
            .expect("account");
    }

    #[test]
    fn note_crud_ordering_and_reorder() {
        let storage = Storage::open_in_memory().expect("open");
        seed(&storage);
        // Two unpinned notes with the same sort position: the newer
        // created_at wins the tie-break (upstream ordering).
        let older = storage
            .upsert_note(&NoteRecord {
                created_at: "2026-01-01T09:00:00Z".to_string(),
                ..NoteRecord::new("n-1", "acc-1", "t-1", "first")
            })
            .expect("create older");
        let newer = storage
            .upsert_note(&NoteRecord {
                created_at: "2026-01-03T09:00:00Z".to_string(),
                sort_order: 0,
                ..NoteRecord::new("n-2", "acc-1", "t-1", "second")
            })
            .expect("create newer");
        assert_eq!(older.color, "default");
        assert!(!older.is_pinned);
        assert_eq!(
            storage
                .list_notes("acc-1", "t-1")
                .expect("list")
                .iter()
                .map(|n| n.id.clone())
                .collect::<Vec<_>>(),
            vec!["n-2".to_string(), "n-1".to_string()]
        );

        // Pinning the older note floats it above the newer one.
        let pinned = storage
            .upsert_note(&NoteRecord {
                is_pinned: true,
                ..older.clone()
            })
            .expect("pin via upsert");
        assert_eq!(pinned.created_at, older.created_at);
        assert_eq!(pinned.content, "first");
        assert_eq!(
            storage.list_notes("acc-1", "t-1").expect("list")[0].id,
            "n-1"
        );
        // Edits keep the thread listing a singleton per account scope.
        assert!(storage
            .list_notes("acc-1", "t-other")
            .expect("other")
            .is_empty());
        assert_eq!(storage.highest_note_order("acc-1").expect("highest"), 0);

        // Reorder stores the given positions verbatim and a present
        // isPinned flips the flag; an absent one is left alone.
        storage
            .reorder_notes(
                "acc-1",
                "t-1",
                &[
                    NoteReorderUpdate {
                        id: "n-2".to_string(),
                        order: 0,
                        is_pinned: Some(true),
                    },
                    NoteReorderUpdate {
                        id: "n-1".to_string(),
                        order: 5,
                        is_pinned: None,
                    },
                ],
            )
            .expect("reorder");
        let listed = storage.list_notes("acc-1", "t-1").expect("list");
        // Both pinned now: sort_order decides.
        assert_eq!(listed[0].id, "n-2");
        assert_eq!(listed[0].sort_order, 0);
        assert!(listed[1].is_pinned, "absent isPinned keeps stored flag");
        assert_eq!(listed[1].sort_order, 5);
        assert_eq!(storage.highest_note_order("acc-1").expect("highest"), 5);
        assert_eq!(newer.content, "second");

        // An unknown id fails the whole batch atomically, like the
        // upstream manager validation.
        let err = storage
            .reorder_notes(
                "acc-1",
                "t-1",
                &[
                    NoteReorderUpdate {
                        id: "n-1".to_string(),
                        order: 9,
                        is_pinned: None,
                    },
                    NoteReorderUpdate {
                        id: "n-ghost".to_string(),
                        order: 0,
                        is_pinned: None,
                    },
                ],
            )
            .expect_err("unknown note");
        assert!(matches!(err, StorageError::NotFound(_)), "{err:?}");
        assert_eq!(
            storage
                .get_note("n-1")
                .expect("get")
                .expect("present")
                .sort_order,
            5,
            "failed batch writes nothing"
        );
        // An empty batch is a no-op success (upstream behaviour).
        storage
            .reorder_notes("acc-1", "t-1", &[])
            .expect("empty reorder");

        // Deletes are account-scoped.
        assert!(!storage.delete_note("acc-2", "n-1").expect("foreign delete"));
        assert!(storage.get_note("n-1").expect("get").is_some());
        assert!(storage.delete_note("acc-1", "n-1").expect("delete"));
        assert!(storage.get_note("n-1").expect("get gone").is_none());
        assert!(!storage.delete_note("acc-1", "n-1").expect("delete again"));
    }
}
