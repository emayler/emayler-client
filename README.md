<div align="center">
  <img src="brand/icon-512.png" alt="OpenMayl" width="112" height="112" />
  <h1>OpenMayl for Mac</h1>
  <p><strong>A fast, 9 MB email app for your Mac. Free, open source, and built with Rust and Tauri.</strong></p>
  <p>
    <a href="https://github.com/emayler/openmayl/releases/latest">Download</a> ·
    <a href="#install">Install</a> ·
    <a href="#build-it-yourself">Build it yourself</a> ·
    <a href="CONTRIBUTING.md">Contribute</a>
  </p>
  <img src="docs/screenshots/inbox-light.png" alt="The OpenMayl inbox with a conversation open" width="900" />
</div>

## What it does

Add the email accounts you already have. OpenMayl talks to those mail servers directly from
your Mac. You don't need an Emayler account, and your mail never passes through a server of ours.

- **All your accounts together**, or one at a time.
- **Works offline.** Read, search and write without a connection. Outgoing mail waits and
  sends itself later.
- **Fast search** across everything on your Mac.
- **Calendar and contacts**, with invitations you can answer inside the message.
- **Files** from Dryve or your own WebDAV server, to attach, save and share.
- **AI only if you want it.** Apple Intelligence on your Mac, your ChatGPT plan, or your own key
  for Claude, OpenAI, Gemini or OpenRouter. It sums up threads and drafts replies. You send them.
- **Snooze, send later, stars, labels, templates and notes.**
- **Private by default.** Remote images and tracking pixels stay blocked until you allow them.
  No analytics, no crash reports.
- **Keyboard first**, with a command palette on `⌘ K`.
- **21 languages**, light and dark.

With an [Emayler](https://emayler.com) account you can also block senders, make filters, set a
vacation reply and create temporary addresses. Those run on the server, so they work while your
Mac is off.

<p align="center">
  <img src="docs/screenshots/inbox-dark.png" alt="The inbox in dark mode" width="440" />
  <img src="docs/screenshots/calendar-light.png" alt="The calendar" width="440" />
</p>

## Small and fast

The mail engine is written in Rust. The app is built with [Tauri](https://tauri.app), so it uses the
browser engine already in macOS instead of packing its own.

| On a Mac with an M5 chip | |
| --- | --- |
| Download | 9 MB |
| Installed | 16 MB (Thunderbird is 582 MB, Outlook is 1.6 GB) |
| Opens its window | in about 0.2 seconds |
| Searches 100,000 emails | in a quarter of a second or less |

[How we measured](docs/PERFORMANCE.md)

## Which accounts work

| Account | Works | How to sign in |
| --- | --- | --- |
| Emayler | Yes | Your address and mailbox password |
| Gmail | Yes | An [app password](https://support.google.com/accounts/answer/185833) |
| iCloud | Yes | An [app-specific password](https://support.apple.com/en-us/102654) |
| Fastmail, Yahoo, GMX, Yandex and others | Yes | Usually an app password |
| Your own server | Yes | IMAP and SMTP with a password |
| Outlook.com and Microsoft 365 | Not yet | Microsoft no longer accepts password sign-in |

## Install

You need a Mac with Apple silicon (M1 or later) and macOS 13.3 or later.

1. Download the `.dmg` from the [latest release](https://github.com/emayler/openmayl/releases/latest)
   and drag OpenMayl to Applications.
2. Open it. macOS will say it can't check the app, because this release isn't notarized by
   Apple. That needs a paid Apple developer account.
3. Go to **System Settings → Privacy & Security**, scroll down and choose **Open Anyway** next
   to OpenMayl. You only do this once.

If you'd rather not trust a download, you can [check its signature](docs/PACKAGING_MACOS.md#check-a-download)
or [build it yourself](#build-it-yourself).

**Updates.** OpenMayl checks GitHub once a day and asks before installing. You can turn that off
in **Settings → About → Updates**. After an update macOS may ask for your Mac password so
OpenMayl can read its saved mail passwords again.

This is version 0.1. It's used every day, but it's young. Linux and Windows may work if you
build them, but nobody has tested them. See [platform status](docs/PLATFORM_STATUS.md).

## Bring your own AI

Open **Settings → AI** in the desktop app. Choose one provider for this device.
OpenMayl supplies no inference credits. [ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source)
supports eligible plans via browser sign-in. [OpenRouter](https://openrouter.ai/docs/guides/overview/auth/oauth)
supports browser authorization or a key. [OpenCode Go](https://opencode.ai/docs/console/go/#where-can-i-use-it)
uses your subscribed workspace key. Go is designed for coding agents and may
reject email tasks. OpenMayl sends a random session ID for each assistant conversation
and a separate ID for each connection test. OpenCode Zen, Google Gemini, OpenAI API and
[Claude API](https://code.claude.com/docs/en/legal-and-compliance) use your own API key.
Consumer Claude plans do not cover this integration. Check the model ID against your
provider's catalog. Testing a key or changing models makes a short request that can incur usage.

On compatible Macs you can choose **Apple Intelligence** for on-device processing.
Use the AI menu in a thread to generate an editable reply. After you start
writing, **Polish** and **Shorten** use only your draft. Choose the defaults in
**Settings → AI**. Choosing **Ask AI** lets you review the included text first.
The × during generation discards the result. Provider usage may still count.

Open **Ask AI** on a thread to summarize it or extract tasks. In a draft or reply,
use it to write, shorten, polish or suggest a subject. Expand **Included text** to
review, edit or remove the context before submitting. No attachment files or recipient
lists are added, but quoted text and signatures may contain private information.
Suggestions are plain text. Applying a rewrite replaces the editor body and its formatting.
You review and send the message yourself.

Disconnect in Settings to remove credentials locally. For OpenRouter, revoke the generated
key in your provider account if you no longer need it. Provider retention policies apply.

## Security and privacy

1. **Credentials in the OS keychain.** Passwords and tokens are stored only in the
   keychain (macOS Keychain, Windows Credential Manager, Linux Secret Service), never in
   SQLite or in logs.
2. **Two-stage HTML sanitizing.** A Rust sanitizer (`crates/mail-security`) strips
   scripts, event handlers, tracking pixels and unsafe links before a message is stored.
   The result is then shown in an opaque-origin `<iframe sandbox>` with `script-src 'none'`.
3. **Remote images off by default**, so tracking beacons don't fire when you open a message.
4. **No telemetry.** No analytics, crash reporters or OpenMayl AI relay.

Things worth knowing:

- **Account setup lookups.** When you add an account, OpenMayl tries to detect your server
  settings. To do that it may query your mail domain's own autoconfig server, Mozilla's
  public Thunderbird autoconfig database, and Cloudflare's DNS-over-HTTPS service for
  MX records. AI connections are optional and separate from mail setup.
- **macOS keychain prompts.** On macOS, OpenMayl uses the native keychain, so only OpenMayl
  can read its credentials without asking you. macOS ties that access to the app's code
  signature: installing a build with a different signing identity can trigger a new Keychain prompt. Details in [docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md).
- The local database is not encrypted by OpenMayl; use your OS disk encryption (FileVault,
  BitLocker, LUKS).

Full threat model: [docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md). To report a
vulnerability, see [SECURITY.md](SECURITY.md).

## Build it yourself

You need:

- **Rust** stable and the Tauri CLI (`cargo install tauri-cli --version "^2" --locked`)
- **Node.js** 24 or later and **pnpm** 11 or later
- **macOS:** Xcode Command Line Tools (`xcode-select --install`)
- **Linux (untested):** `sudo apt-get install -y libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libdbus-1-dev`

```bash
git clone https://github.com/emayler/openmayl.git
cd openmayl
pnpm install --frozen-lockfile
cd apps/client
cargo tauri dev
```

`cargo tauri build` makes the app itself. The first build fetches two small translation plugins
from the jsDelivr CDN, so it needs a connection.

To work on the interface only, run it in a browser with made-up mail:

```bash
pnpm --filter @emayl/client dev   # then open http://localhost:1420
```

Checks:

```bash
cargo test --workspace
pnpm --filter @emayl/client test
pnpm --filter @emayl/client build
```

## How it's built

```text
apps/client/          The interface (React, Tailwind) and the Tauri 2 shell in src-tauri/
packages/contract/    Shared TypeScript types and the bridge to Rust
crates/mail-core      Message types, MIME, threading
crates/mail-protocol  IMAP and SMTP, finding server settings
crates/mail-security  HTML sanitizer, keychain
crates/mail-storage   SQLite storage, search index, outbox, drafts
crates/mail-search    Search query parser
crates/mail-sync      Background sync and sending
```

The mail engine is plain Rust and doesn't depend on Tauri. Some internal names still say
`emayl`, the app's name before it was called OpenMayl.

- [Architecture](docs/ARCHITECTURE.md)
- [Security model](docs/SECURITY_MODEL.md)
- [Data contracts](docs/DATA_CONTRACTS.md)
- [Sync behaviour](docs/IMAP_PORT_SPEC.md)
- [Performance](docs/PERFORMANCE.md)
- [Temporary aliases](docs/TEMPORARY_ALIASES.md)
- [Packaging for macOS](docs/PACKAGING_MACOS.md)

## Credits

OpenMayl started as a fork of **[Zero](https://github.com/Mail-0/Zero)**, the open-source email
client by Mail0, at commit `4b642dfd` (November 2026). The look has since been redone to match
Emayler on the web, but much of the interface code is still theirs, and the Rust sync engine
follows the design of Zero's. Thank you to everyone who built it. OpenMayl isn't affiliated with
or endorsed by Mail0.

## License

The code is [MIT](LICENSE), so you can use it, change it and share it. The OpenMayl and Emayler names, logos
and app icon aren't part of that: if you publish your own version, please give it your own name
and icon. See [NOTICE.md](NOTICE.md), [upstream credits](docs/UPSTREAM_ATTRIBUTION.md) and
[third-party licences](THIRD_PARTY_LICENSES.txt).
