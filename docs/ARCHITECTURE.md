# ARCHITECTURE - OpenMayl

```
┌───────────────────────────────────────────────────────────┐
│  Tauri 2 shell (apps/client/src-tauri)                    │
│  system WebView • CSP • least-privilege capabilities      │
├────────────────────────────┬──────────────────────────────┤
│  React UI (apps/client)    │  Rust host commands/events   │
│  Upstream components, as-is│  typed, validated, narrow    │
│  tRPC -> commands adapter  │  mail.* drafts.* conn.* …    │
├────────────────────────────┴──────────────────────────────┤
│  mail-sync   scheduler • incremental sync • IDLE • outbox │
│  mail-protocol IMAP/SMTP adapters • provider trait        │
│  mail-storage SQLite (mail store + settings + drafts)     │
│  mail-search  FTS5 query layer                             │
│  mail-security keychain • sanitize • TLS policy            │
│  mail-core    domain types shared by all of the above     │
└───────────────────────────────────────────────────────────┘
        engine usable headless (CLI/tests) - no Tauri dep
```

## Principles

1. **The engine is Tauri-free.** crates/* compile and test standalone. Tauri commands are thin typed wrappers that move JSON across IPC and never contain business logic. (Enables CLI + future MCP server + alternative frontends.)
2. **The UI started as Zero's.** `apps/client` started as a copy of Zero's `apps/mail` frontend (by Mail0, see [UPSTREAM_ATTRIBUTION.md](UPSTREAM_ATTRIBUTION.md)), minus the server-coupled auth and hosting, and was then restyled to match OpenMayl on the web.
3. **Data flows one way.** React never talks to IMAP/SQLite; it calls commands and receives events (`sync:progress`, `mail:changed`, …).
4. **Network boundaries.** Mail goes directly to the configured servers. Account discovery, approved remote images, optional cloud AI and [temporary alias creation](TEMPORARY_ALIASES.md) can also make network requests. OpenMayl collects no telemetry.

## Frontend adapter strategy (critical)

Zero's frontend calls a tRPC client typed against Zero's server router. Instead of rewriting hundreds of call sites, we ship a **tRPC-shaped local client**: a thin module that exposes the same procedure call surface (`trpc.mail.list.query(...)`) but routes each call to `invoke()` (Tauri) / a mock in dev. The change is then: swap the tRPC provider setup, keep components untouched.

- Mapping from upstream tRPC procedures to OpenMayl commands: [DATA_CONTRACTS.md](DATA_CONTRACTS.md).
- Upstream auth gating (better-auth) → replaced by a local "profile" that auto-exists; onboarding = account setup (IMAP/OpenMayl), preserving the upstream onboarding UI flow.
- Upstream websockets/push → replaced by Tauri events emitted from mail-sync.

## Storage layout

```
<app-data>/emayl/
  emayl.db          - SQLite (WAL): accounts, mailboxes, messages+fts, threads, drafts, outbox, settings
  blobs/            - raw MIME cache (bounded, 25MB/message cap)
  cache/            - processed html / attachment scratch
```
Secrets: OS keychain (service com.emayler.emayl; com.emayler.emayl.secrets on macOS). Never in SQLite, never in blobs.

## Sync model (per account)

- One tokio task: scheduler loop runs sync passes (bounded budget 400/run, backoff on errors), plus an IDLE watcher (20s cycles) where supported.
- Events -> UI: progress, new-mail (for notifications), account status changes.
- Offline: outbox table queues sends/mutations with retry + exponential backoff; drafts autosave locally; conflict rule = server wins for flags (resync), local draft wins (never dropped).

## Provider abstraction

`mail-protocol::MailProvider` trait (mirrors upstream MailManager): implementations: generic IMAP, Gmail and Microsoft (XOAUTH2 over IMAP/SMTP, not enabled until OAuth client registration exists), and OpenMayl (standard IMAP/SMTP presets). Provider registry maps provider_id -> capabilities (labels vs folders, categories, push).

## Mobile (iOS/Android)

Tauri 2 mobile uses the same crates as staticlib/cdylib. Background sync: OS-scheduler windows (iOS BGTaskScheduler / Android WorkManager via plugin) - there is no continuous IMAP connection on mobile (see [PLATFORM_STATUS.md](PLATFORM_STATUS.md)).
