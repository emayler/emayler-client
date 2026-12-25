# Changelog

## 0.1.3 (December 2026)

### Files
- Keep your files next to your mail. Emayler accounts open Dryve; any account can connect a WebDAV server such as Nextcloud, ownCloud or one at home.
- Attach from Files while writing, save attachments to Files, and send a Dryve file as a link. A file that is too large to attach offers the link by itself.
- Dryve needs one approval in the browser for an account that is already signed in.

### AI
- Summaries, subject lines and shortened drafts return just that. With Apple Intelligence they could come back as a whole letter.
- The AI settings match the rest of the app.

### Mail and contacts
- Contacts sit in the mail sidebar, below Trash, and the switcher now matches the Emayler web app.
- Import contacts from vCard and CSV files, and export them.
- Empty the Trash folder in one go.
- Save a message as a file, and see the original email.

## 0.1.2 (December 2026)

- The update notice now points to the right place: Settings, About, Updates. Corrected in all 21 languages.

## 0.1.1 (December 2026)

- The app is now called OpenMayl, so it isn't confused with the Emayler email service. Your accounts, mail and settings stay as they are.
- Remove the unused AI SDK dependency.

## 0.1.0 (December 2026)

First public version, released as Emayler. It is forked from [Zero by Mail0](https://github.com/Mail-0/Zero) at commit `4b642dfd9890a1fdcb1b98a177fe74ca3142c445` (MIT; the original copyright notice is kept in LICENSE).

### Look
- Match the new Emayler web app: colours, type, scenery, sidebar, message list, reader, writing window, settings, dialogs, first run and icon.
- Write in the reading pane, pop the draft out into a small window, and see recipients as chips.
- Translate every remaining English string in all 21 languages.

### Fixes
- Say plainly that Outlook.com and Microsoft 365 accounts can't be added yet, instead of offering them.
- Pictures attached to a message open in the app; other files are saved. Clicking an attachment used to do nothing in the Mac app.
- One-click unsubscribe works, and lists that need their website say so instead of claiming success.
- Snooze and send-later dialogs have a background again.

### Composer and inbox
- Open Starred and Scheduled from the sidebar.
- Answer calendar invitations in the message or the calendar. Guests you add to an event get an invitation, and a note when it changes or is cancelled.
- Block a sender, make filters and set a vacation reply for Emayler accounts. They run on the server, so they work while the Mac is off.
- Create a temporary Emayler sender directly in From. Drafts and outbox retries retain the selected address.
- Block sending when the selected sender is missing or expired, with a retry option if addresses fail to load.
- Keep generated subjects out of the message body and preserve an existing subject when polishing.
- Compact the compose toolbar and remove the separate Smart Search panel.

### Packaging
- Check for signed Apple Silicon updates through GitHub Releases. Review and install updates in Settings → General.
- Check version consistency, run client tests and verify the installed contents of the Apple Silicon disk image.
- Include the licence texts of every library, and remove unused code, images and libraries.

### Added
- Local Rust mail engine in `crates/`: domain types (mail-core), IMAP/SMTP/MIME with provider auto-discovery (mail-protocol), background sync, IDLE and a durable outbox (mail-sync), SQLite WAL storage with FTS5 search (mail-storage), a structured search grammar (mail-search), and HTML sanitizing plus OS keychain credentials (mail-security).
- Tauri 2 desktop shell with a strict CSP and least-privilege capabilities.
- A React interface that started as Zero's, rewired to the local engine through a typed IPC contract (`packages/contract`), with a mock transport for browser-only UI work.
- Multi-account support, unified inbox, labels, snooze, drafts, notes, templates, offline send queue, keyboard shortcuts and a command palette.
- Remote images blocked by default, with per-message and per-sender opt-in.
- Local test mail server tooling (GreenMail launcher and seed fixtures).

### Security
- macOS credentials now use the native keychain (Security.framework) instead of `security add-generic-password -A`, so other apps can no longer read them without your approval and the secret never appears in a process's arguments. Items from earlier builds are moved over and deleted on first use.

### Removed (compared with upstream)
- Cloudflare Workers backend, hosted accounts, billing and all telemetry/analytics integrations.
