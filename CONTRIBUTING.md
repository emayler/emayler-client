# Contributing to OpenMayl

Thanks for considering it.

## Ground rules

1. **Keep the interface consistent.** The app matches Emayler on the web. Visual changes are welcome when they fix something; please explain the reason in the pull request rather than restyling for taste.
2. **The engine stays Tauri-free.** Business logic lives in `crates/*`; `apps/client/src-tauri` is a thin typed wrapper. If your feature needs mail logic in the Tauri layer, put it in a crate instead.
3. **Security is not optional.** Read [docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md) before touching credentials, HTML sanitizing, attachments, networking or the IPC surface. Code that handles untrusted input needs tests.
4. **No telemetry.** No analytics, no crash reporters that phone home, nothing "anonymous" without an explicit, reviewed opt-in design.

## Workflow

- `cargo test --workspace` and `pnpm --filter @emayl/client build` must pass.
- Rust: `cargo fmt`, `cargo clippy`, no `unwrap` on untrusted input in library code, document public items.
- New Tauri IPC commands need typed input and output, validation, and a test.
- Commits: short, imperative, conventional-style ("fix(sync): handle UIDVALIDITY reset").

## Testing

- Engine features land with unit or integration tests (each crate's `tests/`).
- Sync behaviour (UIDVALIDITY, expunges, offline queue) can be tested against a local GreenMail server: start it with `tests/fixtures/launch_greenmail.sh` and seed it with `tests/fixtures/seed_greenmail.py`.

## Add a temporary alias provider

Mail providers can open a pull request or a GitHub issue to propose support in the composer’s From menu. Include public documentation for authorization, creation, expiration, reply routing and SMTP send-as enforcement. Use synthetic accounts in examples. Never attach credentials or customer mail.

- Start with provider detection in crates/mail-sync/src/aliases.rs. Match the authenticated server configuration so custom domains work and unrelated accounts keep their existing composer.
- Implement authorization in apps/client/src-tauri/src/aliases.rs. Use the provider’s mailbox-scoped creation API over HTTPS with redirects disabled. Keep credentials in native code. Verify the returned mailbox and sending permission before selecting the alias.
- Return sender choices through mail.getEmailAliases. Keep the first row primary. Scope other senders to the account and mailbox and preserve their expiry. Require server-side ownership and eligibility checks for each submission.
- Test restored drafts, replies, offline retries, disabled or expired aliases, a wrong mailbox, and an unsupported provider. Check both SMTP MAIL FROM and the visible From header. A failed alias send must never retry with the primary address.
