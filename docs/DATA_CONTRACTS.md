# DATA CONTRACTS - OpenMayl v1

The binding interface between the React frontend (Workstream A) and the Rust engine (Workstream B).
Upstream source of truth: apps/server/src/types.ts (ParsedMessageSchema), apps/server/src/lib/thread-list-summary.ts, apps/server/src/lib/driver/types.ts (MailManager + IGetThreadResponse), apps/server/src/lib/schemas.ts (CreateDraftData).

**Rule: the Rust engine must return JSON shaped exactly like upstream's tRPC responses**, so the upstream React components render unchanged. Rust types below use serde field names in camelCase to match.

## Core types

### ParsedMessage (per message in a thread)
```
id: string                  // IMAP: "<folderUIDVALIDITY>-<UID>" or hash; stable per message
connectionId?: string
title: string               // sender name or email (list display)
subject: string
tags: { id, name, type }[]  // label/folder markers, type: "label"|"system"|"category"
sender: { name?: string, email: string }
to:   { name?: string, email: string }[]
cc/bcc: same[] | null
tls: boolean
listUnsubscribe?: string, listUnsubscribePost?: string
receivedOn: string          // ISO 8601
unread: boolean
body: string                // raw body (text or sanitized html)
processedHtml: string       // sanitized, inlined-image html ready for render
blobUrl: string             // upstream field; OpenMayl: custom scheme URL for message body or ""
decodedBody?: string        // plain-text fallback
references?: string, inReplyTo?: string, replyTo?: string, messageId?: string, threadId?: string
attachments?: { attachmentId, filename, mimeType, size: number, body: string(base64), headers: {name,value}[] }[]
isDraft?: boolean, isEmaylSuggestion?: boolean
```

### Thread (mail.get response - IGetThreadResponse)
```
messages: ParsedMessage[]
latest?: ParsedMessage
hasUnread: boolean
totalReplies: number
labels: { id: string, name: string }[]
isLatestDraft?: boolean
```

### ThreadListSummary (mail.list rows - body-free)
```
latest: ParsedMessage       // bodies stripped: body/processedHtml/blobUrl empty
labels: { id, name }[]
hasUnread: boolean
totalReplies: number
hasDraft: boolean
isGroupThread: boolean      // latest message has >1 recipient
```

### mail.list params / response
```
in:  { folder: string, query?: string, maxResults?: number, labelIds?: string[], pageToken?: string|number }
out: { threads: { id: string, historyId: string|null, summary?: ThreadListSummary|null }[], nextPageToken: string|null }
```

### Drafts (CreateDraftData)
```
to: string; cc?: string; bcc?: string; subject: string; message: string
attachments?: { name, type, size, lastModified, base64 }[]
id?: string|null; threadId?: string|null; fromEmail?: string|null
inReplyTo?: string; references?: string; replyToMessageId?: string; isForward?: boolean
```

### MailManager - provider trait (Rust `mail-protocol::MailProvider`)
Mirrors upstream's MailManager interface (apps/server/src/lib/driver/types.ts). Rust trait with async methods; per-provider impls:
- `get(thread_id) -> IGetThreadResponse`
- `list(folder, query, max, label_ids, page_token) -> IGetThreadsResponse`
- `count() -> { count, label, labelId }[]`
- `create/send_draft/create_draft/get_draft/delete_draft/list_drafts/list_thread_drafts`
- `delete(thread_ids)`, `mark_read/unread(thread_ids)`
- `modify_labels(ids, add, remove)`, `batch_modify_message_labels`
- `get_user_labels/create_label/update_label/delete_label/apply_tag_labels`
- `get_attachment(message_id, attachment_id)`, `get_message_attachments`
- IMAP-only: `sync_mailbox(refresh_folders) -> { complete, fetched }`, `wait_for_inbox_change(max_ms)` (IDLE), `set_thread_category`, `pending_thread_changes/ack`
- OAuth: `get_tokens/get_user_info/get_scope/revoke_token/get_email_aliases`
- `dispose()`

### Folders / labels / categories
- FOLDERS (upstream lib/utils): inbox, sent, draft, trash, archive, spam, starred.
- Categories: Important / All Mail / Personal / Promotions / Updates / Unread (searchValue strings preserved for UI compatibility; engine translates `is:xxx` filters to FTS5/SQL).
- IMAP mapping: folders -> IMAP mailboxes (special-use attrs); "labels" on IMAP = keywords (`\\Flagged`, custom $LabelX) + category metadata local to OpenMayl.

## IPC (Tauri commands) - v1 surface
Names mirror tRPC procedure paths so the frontend swap is mechanical:
```
mail.list, mail.get, mail.count, mail.delete, mail.mark_read, mail.mark_unread,
mail.modify_labels, mail.get_attachment, mail.sync_status
drafts.list, drafts.get, drafts.create, drafts.update, drafts.send, drafts.delete
connections.list, connections.create, connections.delete, connections.update, connections.test
labels.list/create/update/delete, categories.list, notes.*, settings.get/update, templates.*, shortcut.*
```
Events (Rust -> React): `sync:progress`, `sync:new-mail`, `account:status`, `mail:changed`.

## Persistence (mail-storage SQLite) - v1 schema sketch
- accounts (id, email, name, provider_id: imap|gmail|microsoft|emayler, status, default_flag)
- imap_settings (account_id FK, host/port/security x2, username x2, auth_method, server_saves_sent)
- secrets -> OS keychain (mail-security), never SQLite
- mailboxes (id, account_id, name, uidvalidity, last_uid, last_sync_at, special_use)
- messages (id, account_id, mailbox_id, uid, message_id, thread_id, subject, sender json, received_at, unread, flagged, size, category)
- message_blobs (message_id, raw_mime BLOB, processed_html, body_text)
- threads (id, account_id, summary json /* StoredThreadSummary v1 */)
- fts (FTS5 virtual table over subject/body/sender)
- drafts (id, thread_id, payload json, updated_at)
- outbox (id, payload, state, attempts, next_attempt_at)
- settings (key, value json)
```sql
-- FTS5
CREATE VIRTUAL TABLE message_fts USING fts5(subject, body_text, sender_email, content='messages', content_rowid='rowid');
```

## Naming/branding
- All user-facing upstream-brand strings -> "OpenMayl" via i18n + brand config file (packages/brand).
- Product links -> emayler.com. Legal/attribution retained in NOTICE.md.

## Composer sender contract

`mail.getEmailAliases` returns the active mailbox first with `primary: true`. Eligible mailboxes also carry `accountId` and `aliasProvider`. Other entries carry `email` and optional `expiresAt` in Unix milliseconds.

The Tauri command `create_alias({ account, requestId, recipientDomain })` returns an address after checking the active account and saving the new sender. Retry uses the same UUID. The renderer refreshes the choices and sets `fromEmail`. The outbox validates that sender at enqueue and delivery and uses it for both the message header and SMTP envelope.
