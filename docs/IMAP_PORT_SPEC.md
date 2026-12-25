# IMAP engine port spec

The design notes used to port Zero's TypeScript IMAP engine (`apps/server/src/lib/imap` upstream) to the Rust crates `mail-protocol` and `mail-sync`. Kept as a reference for how the sync semantics were meant to behave.

Source files: sync.ts (378L), folders.ts (199L), keywords.ts (83L), categorize.ts (82L), search.ts (166L), imap-store.ts (881L), client.ts (779L), message.ts (140L), parser.ts (284L), discovery.ts (264L), oauth.ts (178L), outgoing-mime.ts (266L), smtp/client.ts (249L), mail-search-overlay.ts (224L). Tests exist for client/sync/store/parser/smtp + fake-socket.ts - port their cases.

## Crate choices (mature libraries, do NOT hand-roll protocol parsing)
- IMAP client: `async-imap` + `tokio-rustls`.
- SMTP: `lettre` (tokio feature) for send; raw STARTTLS/TLS via its transport. XOAUTH2 via lettre's `SmtpTransport` custom credentials... verify support, else implement AUTH XOAUTH2 manually over `tokio-smtp`-style min client.
- MIME parse: `mail-parser` (Stalwart). MIME build: `mail-builder` or lettre builder (match outgoing-mime.ts semantics: multipart/alternative, inline images cid:, attachments, In-Reply-To/References threading, UTF-8 base64/quoted-printable, CRLF line endings).
- HTML sanitize: `ammonia` with policy mirroring upstream email-processor.ts + dompurify defaults.
- TLS: rustls with `webpki-roots` (strict cert validation; no danger_accept).

## Sync engine semantics (PORT EXACTLY - this is correctness-critical)
Run loop driven by scheduler; per run:
1. budget = 400 messages across ALL folders; reschedule while complete=false.
2. Folder list refresh every 15 runs (or on demand). LIST → mapFolders.
3. Per folder (sync order: INBOX, SENT, DRAFT, SPAM, TRASH, ARCHIVE, then user folders alpha):
   - STATUS(folder, [UIDNEXT UIDVALIDITY MESSAGES (+HIGHESTMODSEQ if CONDSTORE)]).
   - UIDVALIDITY change → reset folder state, re-init (delete local index rows for that folder, backfill cursor = UIDNEXT).
   - Unchanged (same UIDNEXT+MESSAGES+HIGHESTMODSEQ, backfillDone, and no rescan due) → polls++, skip. Without CONDSTORE: rescan INBOX every run, others every 5 polls.
   - SELECT readOnly with QRESYNC (uidValidity, modseq) when server enabled it and we have highestModseq>0.
   - QRESYNC: apply info.vanished (removeLocations), info.changed (updateFlags with modseq).
   - New: UID SEARCH uidNext:* → filter uid >= uidNext; takeBudget; UID FETCH batches of 100: items = UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID IN-REPLY-TO REFERENCES SUBJECT DATE <CATEGORY_HEADERS>)] (+MODSEQ if CONDSTORE). If take < fresh: not fullyCaughtUp, uidNext = last+1 else max(info.uidNext, last+1).
   - Flag changes no-QRESYNC: CONDSTORE → UID FETCH minKnown:* (CHANGEDSINCE highestModseq); else rescan recent flagRescanWindow=300 UIDs.
   - Expunges no-QRESYNC: if exists < state.messages or polls%5==0: UID SEARCH minKnown:* → remove known UIDs < uidNext not present.
   - backfill: limit 2000 (system) / 500 (user), newest-first (UID SEARCH 1:cursor-1 SINCE date(90d)), bounded by budget; backfillCursor=min taken; done when take>=candidates or have+take>=limit.
   - Folder errors are isolated (log + continue) unless client closed.
4. INBOX live new mail (non-draft, category != promotions) → recordNewMail queue for notifications/AI.
5. Categorize backfill: 200 msgs/run for pre-category inbox mail.
Defaults: backfillDays=90, batch=100, budget=400, flagRescanWindow=300, folderRefreshEvery=15.

## Folder mapping (folders.ts) - PORT EXACTLY
- System labels INBOX/SENT/DRAFT/SPAM/TRASH/ARCHIVE each map to ≤1 folder: literal INBOX; then SPECIAL-USE attrs (\Sent \Drafts \Junk \Trash \Archive; \All \Flagged \Important → skip); then name hints (multi-language lists in source) restricted to top-level (depth ≤1, or ≤2 under INBOX.), excluding \NoSelect/\Nonexistent and already-assigned.
- User folders → label id `F_<base64url(path)>`; display name = path split by delimiter joined with '/', INBOX. prefix dropped (Dovecot/Courier nesting).
- Sync order: system folders in fixed rank, then user alpha by path. skip = NoSelect/Nonexistent/unassigned special-use-skip.

## Keywords (labels without folders) (keywords.ts) - PORT EXACTLY
- Tag labels: `K_<base64url(keyword)>`. App-created keywords: `Zero_<slug>`, slug = NFKD ascii-fied ≤40 chars, else fallback `Zero_label_<fnv1a-hash6>` on collision.
- isKeywordAtom: 1..64 printable chars, no (){%*"\]. Reserved (never surfaced): \*, $Important/$Forwarded/…/Junk/$NotJunk/$Phishing…, \-prefixed.
- canStoreKeyword: PERMANENTFLAGS contains \* or the keyword itself; empty list → treat unsupported (keep label app-side).

## IDLE (client.ts: waitForInboxChange)
- IDLE on INBOX; DONE after 20s (IDLE_CLOSE_MS) or external abort; reconnect on socket error; 'unsupported' when server lacks IDLE. Re-sync after 'changed'.

## Search translation (search.ts + mail-search-overlay.ts)
- Gmail-style query terms (is:/in:/from:/to:/subject:/has:attachment after:… before:…) → IMAP SEARCH charset+criteria for server-side, AND local overlay for label/keyword terms answered from the index (LOCAL_LABEL_TERMS map in imap.ts: is:unread/read, is:starred, is:important, is:sent, is:draft(s), is:inbox, in:spam/trash/bin/archive, category:personal/promotions/updates/social/forums, to:me=false). OpenMayl: local index = our SQLite FTS5 (mail-search) - the overlay merges FTS matches with label filters.

## Message parsing (message.ts / imap-store.ts)
- toParsedMessage: sender/title derivation, tags from folder+flags+keywords, receivedOn from INTERNALDATE, body from cached raw (R2 → OpenMayl: message_blobs table), processedHtml = sanitize process, attachments listed with attachmentId = "<mailboxId>:<uid>:<partId>", threading via Message-ID/References/In-Reply-To with subject-based fallback.

## Sending (outgoing-mime.ts + smtp/client.ts)
- buildOutgoingMime: multipart/alternative (text+html) or text-only; attachments → multipart/mixed; inline images → related + cid:; threading headers set; Bcc stripped from headers (stripBccHeader) but delivered as envelope RCPT; CRLF normalize; APPEND to Sent (or skip when serverSavesSent; detect via capabilities/LIST special-use).
- SmtpClient: EHLO, STARTTLS when advertised (require), MAIL FROM, RCPT xN, DATA dot-stuffing, QUIT; XOAUTH2 or LOGIN/PLAIN fallback.

## Discovery (discovery.ts) - autoconfig
- Thunderbird autoconfig (autoconfig.<domain>/mail/config-v1.1.xml), MS autodiscover (autodiscover.<domain>/Autodiscover.xml), DNS MX + well-known table (Gmail/Outlook/iCloud/Fastmail/Yahoo…), port/guess matrix per domain. Cache results. Manual override always available.

## OAuth (imap.ts oauth.ts)
- XOAUTH2: Gmail + Microsoft; PKCE where supported; refresh flow with onSecretRotated persistence; OAuthRefreshError permanent → AUTH_FAILED status + re-auth UI. (Client IDs are upstream-hosted secrets - OpenMayl users needing Gmail OAuth must register own developer credentials initially; IMAP app-passwords work for all providers.)

## Differences from upstream (intentional)
- No R2 blob cache: raw MIME + processed html + body_text live in mail-storage SQLite (message_blobs), with 25MB cache cap per message (MAX_CACHED_MESSAGE_BYTES) respected: larger → store header-only, fetch on open.
- No DO alarms: tokio scheduler loop (Interval/backoff) in mail-sync; IDLE thread per account.
- CredentialCipher → OS keychain via mail-security (keyring crate); DB never stores secrets.
