# Security model

Email is hostile input and credentials are the most sensitive data OpenMayl holds. Changes that touch these areas should follow this document.

## Threat model

| # | Threat | Vector | Mitigation |
|---|--------|--------|------------|
| T1 | Malicious email HTML executes script | message body render | Sanitize in Rust (ammonia) BEFORE storage; render sanitized HTML only, inside a scriptless sandboxed iframe whose own document CSP pins `script-src 'none'` (app CSP as backstop); freezePrototype |
| T2 | Email content reaches privileged IPC | iframe/postMessage from mail body | Email HTML rendered only in an opaque-origin sandboxed iframe (`sandbox="allow-popups allow-popups-to-escape-sandbox"`, srcdoc; NO `allow-scripts`/`allow-same-origin`/`allow-top-navigation`/`allow-forms`): scripts never run and the frame cannot read the parent, reach Tauri IPC, or navigate the app. Implementation: `apps/client/lib/sandboxed-email.ts` + `components/mail/mail-content.tsx` |
| T3 | Credential theft | plaintext secrets on disk | Encrypted local vault with optional primary password. NEVER localStorage/SQLite/logs/git |
| T4 | MITM on IMAP/SMTP | TLS downgrade | rustls + webpki-roots; STARTTLS required if advertised, refuse plaintext; cert validation never disabled |
| T5 | Path traversal via attachments | filename with ../ | Rust-side filename sanitization; attachments saved via dialog to user-chosen dir; size caps |
| T6 | Zip-bomb / huge attachments | decompression, huge MIME | 25MB per-message cache cap; streamed attachment save; bounded MIME parse limits |
| T7 | Malicious links | phishing | rel="noopener noreferrer" + target=_blank enforced at sanitize AND re-validated at sandbox-build time (inert DOMParser pass in `prepareEmailHtmlForSandbox`): href kept only for http/https/mailto/tel, all other schemes/relative/fragment hrefs stripped. A click is mediated: browser popup (`allow-popups-to-escape-sandbox`) in dev, or the validated native `on_new_window` → opener path (always denying the WebView window) in Tauri desktop builds; the framed mail cannot navigate the app window or inherit app privileges in the opened target |
| T8 | Tracking pixels | remote images | Remote images blocked by default (src stripped at sandbox-build + frame CSP `img-src data: blob:`); per-sender/temporary allow lifts the frame policy; cid:inline images (resolved to data: URIs) always allowed. Print never fetches remote images |
| T9 | IPC abuse from compromised renderer | broad Tauri permissions | Least-privilege capabilities; NO fs/http/shell plugins; all I/O through narrow typed commands with validation |
| T10 | SQL injection via search | FTS5 MATCH | Parameterized queries; FTS5 query syntax escaped/quoted tokens |
| T11 | Secrets in logs | verbose error logging | Redaction helper in mail-security; logs never contain passwords/tokens/message bodies |
| T12 | CSRF-style command invocation | deep links/events | All commands internal (no deep-link command surface in v1) |
| T13 | TLS-unsafe proxy autoconfig | MITM'd autoconfig XML | autoconfig results validated: require TLS for submitted host configs; never auto-accept plaintext ports |
| T14 | OAuth token leak via open-source client ids | embedded client secrets | NO embedded secrets; app-password IMAP is the default path; OAuth needs the user's own registered client credentials |

## Sanitization pipeline (mail-security, port of upstream email-processor.ts)

Stage 1 - Rust, at sync time (preprocess_email_html → stored processed_html):
1. ammonia allowlist: upstream's tag set (default + img, title, details, summary, style), attributes per upstream (class/style/align/valign/width/height/cellpadding/cellspacing/border/bgcolor/colspan/rowspan; a: href/name/target/rel; img: src/alt/width/height), scheme filter http/https/mailto/tel/cid + data: for img only. ammonia's defaults already strip script/iframe/form/object/embed; verify style attr content via CSS filter (allow only color/background-color/font-size/margin/padding/text-align/border/display; ban @import/@keyframes, url(), expression()).
2. Enforce a/target=_blank + rel="noopener noreferrer".
3. Collapse blockquote + .gmail_quote into <details class="quoted-toggle"><summary>Show quoted text</summary>…
4. Remove title, 1x1/0x0 tracking imgs, hidden preheaders (same style heuristics as upstream).
Stage 2 - React, at render (`prepareEmailHtmlForSandbox`, inert DOMParser document - no script execution, no subresource fetches): outbound-link re-validation (T7), remote-image stripping when the existing trust/temporary rules disallow images (data:/cid:-resolved inline images kept), and inline-style contrast repair for explicit text colors against inline backgrounds/theme default. Contrast repair covers inline styles only; an inert document has no computed-style cascade from email `<style>` elements.

Render: processed_html goes into the T2 opaque-origin sandboxed iframe via srcdoc. The frame document pins its own CSP (`default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src data: blob:` plus http/https only when images are allowed). Untrusted content can never call Tauri IPC, read the parent document, submit forms, or navigate the app (`referrerPolicy=no-referrer` on the frame).

Reader-frame limitations (deliberate tradeoffs of opacity, stated honestly):

- **Height/scrolling.** The displayed frame's content height is not readable from the parent (opaque origin), so the reader measures a hidden twin frame with the same srcdoc/CSP but `sandbox="allow-same-origin"` only (no scripts/popups/forms/navigation/modals/downloads; invisible, never displayed, parent reads only its scrollHeight and toggles its `<details>`) in the real WebView layout - parent-document estimates under-price WKWebView rendering and clipped body text. Only when that measurement is unavailable does `estimateMailFrameHeightsPx` (`apps/client/lib/sandboxed-email.ts`, inert DOMParser word-wrap simulation) size the frame, and then safety-inflated, never raw. The reader applies the bounded adaptive policy in `resolveMailFrameHeightPx` to the effective (measured-or-inflated) heights: an estimated height clamped to a minimum of 40px and capped at `min(640px, 75dvh)` collapsed or `min(1600px, 92dvh)` when the user expands the frame, with internal scrolling beyond the cap and the previous `min(640px, 75dvh)` height only as a no-estimate fallback. Late-loading images re-measure via the twin's ResizeObserver/image load events; internal scrolling and the Expand control remain the fallback beyond the caps.
- **Links.** The old shadow-DOM parent click handler cannot exist against an opaque frame (the parent cannot reach into it or hit-test links). The controlled mechanism is build-time scheme allowlisting (above) + user-click popup/navigation requests, mediated natively in Tauri: the main window's `on_new_window` handler (`apps/client/src-tauri/src/lib.rs`) re-validates the scheme (http/https with host, mailto, tel), opens allowlisted targets via the existing opener plugin (system browser/mail handler), and **always denies** the WebView-side window - Wry's default macOS delegate otherwise returns nil and `_blank` links would be dead clicks. In browser/dev builds the same user click opens a normal popup (`allow-popups-to-escape-sandbox`). The handler is desktop-only (Tauri does not support new-window interception on Android/iOS); there, links fail closed.
- **Selection/context menus** inside the body are the WebView's native ones (selection and copy work); app custom menus do not apply inside the frame.
- **CSP inheritance.** The app permits HTTPS images. The reader removes untrusted remote image references and applies its own frame policy. Print uses a separate policy.

Safe printing (`buildPrintDocument` + `printHtmlDocument`, used by both mail and thread print): all metadata (subject, tags, addresses, dates, attachment filenames) is escaped as text - never interpolated raw - and the body is inserted as sanitized HTML only (Rust stage-1 `processedHtml`, additionally DOMPurify-cleaned on the client paths). The print document runs in a disposable frame with `sandbox="allow-same-origin allow-modals"` and **no `allow-scripts`**, plus its own `script-src 'none'` CSP; same-origin is granted only so the parent can call `contentWindow.print()`, and `allow-modals` is the minimum extra token for that call to open a dialog at all (verified in Chrome: without it `print()` silently no-ops on sandboxed frames; frame content still cannot script or raise modals). Remote images are not fetched for print (`img-src data: blob:`); cid:-resolved inline images print.

## Credential storage

OpenMayl keeps account secrets, shared OAuth grants and AI credentials in an encrypted file inside the app-local emayl-vault directory. The Rust process exclusively locks the profile. Each update encrypts the complete snapshot with XChaCha20-Poly1305 and a fresh random nonce. An authenticated header carries the format, key mode and random salt. Writes use a synced temporary file and atomic replacement. Missing keys and invalid authentication tags stop the read.

Automatic unlock uses a random 256-bit device key. Windows protects it with current-user DPAPI. macOS and Linux store it separately in the owner-only profile directory. A process running as that user or someone who obtains both files on Unix could decrypt the vault. Keep the entire directory out of logs, exports and support bundles.

Settings → Privacy can enable a primary password. Argon2id derives the vault key with 64 MiB, three passes and one lane. Enabling it re-encrypts the snapshot and removes the automatic key. The password cannot be recovered. This covers credentials only. Downloaded mail and attachments remain outside the vault.

## Tauri surface rules
- capabilities/default.json: core:default, core:window:allow-start-dragging, core:window:allow-toggle-maximize, core:event:default, opener:default ONLY.
- `withGlobalTauri: false`: the frontend contract link (`tauriLink`) uses `@tauri-apps/api`, which calls `window.__TAURI_INTERNALS__`; the global `window.__TAURI__` injection is not enabled.
- `freezePrototype: true`: Tauri freezes built-in prototypes in the webview. The app does not monkey-patch built-in prototypes; the primary defenses remain strict CSP above, Rust-side sanitization of all email HTML before storage, and untrusted content confined to the sandboxed render path (T2).
- Every #[tauri::command] validates input with serde types (no raw strings into SQL/paths); commands scoped to mail domains (mail.*, drafts.*, connections.*, labels.*, settings.*).
- No command exposes arbitrary fs/db/shell. Attachment save = dialog + specific path write in Rust.
- CSP (tauri.conf.json): default-src 'self'; img-src 'self' data: blob: https:; style-src 'self' 'unsafe-inline'; font-src 'self'; script-src 'self'; connect-src 'self' ipc: http://ipc.localhost; frame-src 'self'; object-src 'none'; base-uri 'self'; form-action 'none'. `frame-src 'self'` (narrowed from `'none'`, which also blocked srcdoc in Chromium/WebKit) exists solely so the app can embed its own sandboxed srcdoc frames (mail reader/print, T2); no remote frame origin is allowed, and every frame the app creates carries a restrictive `sandbox` attribute plus its own document CSP.

## Network policy
- IMAP: 993 implicit TLS, 143 STARTTLS-upgrade; refuse unauthenticated plaintext after failed upgrade.
- SMTP: 465 implicit TLS, 587 STARTTLS; same rule.
- Autoconfig/discovery fetches (autoconfig.<domain>, autodiscover.<domain>) over HTTPS only; results must specify TLS ports or be rejected (T13).
- [Temporary alias creation](TEMPORARY_ALIASES.md) uses a native HTTPS POST to `https://api.emayler.com/v1/mail-client/temp-aliases` with redirects disabled. Rust retrieves the mailbox password from the OS credential store. The interface receives the resulting address or an error.
- Files talks to Emayler's server, the storage it names, and the WebDAV servers someone connects. Only the main window may ask. HTTPS is required, redirects are not followed by the native side, and a WebDAV password (kept in the Keychain) is sent only to the host and port it was entered for. Storage links stay on the native side and are fetched without the sign-in. Saved files go to Downloads under a safe name, never over an existing file, and carry the macOS quarantine mark. OpenMayl never opens them.
- Automatic macOS update checks contact GitHub for the public latest.json manifest. GitHub receives network request metadata, including IP address. No mailbox credentials or mail content are included. Disable automatic checks in Settings → General. Installation requires a user action and a signed version matching the manifest.

## Database
- SQLite database and its `-wal`/`-shm` sidecars live in the OS app-data directory and are restricted to 0600 (owner read/write) on Unix via Rust; the app-data, database and log directories are 0700, and rolling log files are 0600. Encryption-at-rest NOT claimed in v1 ; OS-level FileVault/BitLocker/LUKS apply. Do NOT claim E2EE.
- Schema migrations are forward-only. Before migrating, OpenMayl refuses to open a database whose applied schema version is newer than the build supports (`StorageError::SchemaTooNew`) without modifying or backing it up, and tells the user to upgrade.
- If opening or migrating the database fails for another reason, startup does not panic or delete data: the database and any `-wal`/`-shm` sidecars are copied beside the originals with a timestamped `.backup-<timestamp>` suffix, and the error plus backup location are logged and reported. A vault initialization failure also exits cleanly with an error instead of panicking, without deleting data.


## Migrating existing installations

On first access the app imports each current account secret and each shared refresh grant from its previous OS store. The OS may require approval for each old item. An access error aborts that import. The vault retains account IDs and rollback versions. Old native entries remain for rollback until disconnect. Rotated OAuth refresh tokens in older builds may no longer work. Always quit before upgrading. Do not alternate old and new app versions. Account deletion records an empty entry to prevent reimport and attempts legacy cleanup.

The local signing certificate does not provide Gatekeeper trust. See [macOS packaging](PACKAGING_MACOS.md).

## Optional AI

Smart features default to On request, separately for each mailbox. Automatic local views sample the latest non-draft message in up to 100 Inbox and 100 Sent conversations when Mail is visible, refreshing every five minutes. They inspect up to 1,800 characters per message locally. Example selection stores derived style guidance locally. Explicit enhancements send the indicated input to the selected model. Automatic proofreading checks a draft on Send and requires another Send action. It includes subject, text, recipient names or address prefixes and attachment count.

Batch unsubscribe is a separate user-confirmed action. It uses stored List-Unsubscribe headers and sends the one-click form to the displayed HTTPS host, without redirects or proxying. It requires a public IPv4 destination. The host receives the requester's network address and a sender-issued unsubscribe token. The app does not verify sender authenticity. Only approve trusted senders and hosts.

Settings → AI → Enable AI features applies to every mailbox on this device. Turning it off writes an empty `ai-disabled` marker. The native command checks this before provider lookup, blocks new requests and discards pending results. Requests already transmitted cannot be recalled. Turning it back on removes the marker and retains the selected provider and button defaults. The legacy hosted assistant stays disabled either way.

On supported Macs, Settings → AI lets users choose Apple Intelligence across all mailboxes. The native app stores a random selection ID in its local `apple-ai` file. While selected, each request uses a fresh on-device Foundation Models session. A missing model, rejected request or timeout returns an error without a cloud retry. Switching back restores any saved cloud connection. The selection file contains no email or credentials.

Build for Apple silicon with macOS SDK 26 or later. On a compatible Mac with Apple Intelligence enabled, run `cargo test -p emayl-client --lib local_model_smoke -- --ignored` to check a synthetic question and reply using a temporary selection file.

The native `local_ai` command accepts a finite provider list. Model requests use fixed HTTPS destinations with redirects disabled. The legacy hosted agent remains disabled. No application-funded provider, unattended model calls over the inbox, model-controlled actions or automatic sending is enabled. Cloud quick replies share the selected email and any draft notes on click. Editing actions share draft text and any selected style guidance. Ask AI allows context review before generation. Treat both mail and model output as untrusted. Responses are displayed as text and inserted as text nodes. A connected provider applies across mailboxes on this device.

The encrypted vault holds the active API key or OAuth session alongside mail passwords, under its own entry (`emayl-device-ai`). A successful read is cached in memory for the rest of the process, so later AI requests do not prompt again. Builds that stored the key under the service `com.emayler.emayl.ai` are copied into that entry on first read and the old item is then deleted. The renderer receives connection metadata only after setup. ChatGPT uses loopback OAuth, state, PKCE, nonce and signed ID-token validation. The local database retains a random installation ID and account registration mappings for reauthorization. Disconnect attempts refresh-token revocation before clearing local credentials. A local user wipe also removes the account mappings. OpenRouter OAuth issues a user-controlled key. Disconnect removes it locally and the user can revoke it at OpenRouter. External usage, charges and retention depend on the provider.
