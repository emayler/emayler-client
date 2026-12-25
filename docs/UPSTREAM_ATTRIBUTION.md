# Upstream attribution

## Where OpenMayl comes from

OpenMayl is a fork of **Zero**, the open-source email client by **Mail0**
(also known as Zero Email, hosted at 0.email):

- Repository: https://github.com/Mail-0/Zero
- Commit OpenMayl was forked from: `4b642dfd9890a1fdcb1b98a177fe74ca3142c445` (2026-11-15)
- License: MIT, Copyright (c) 2025 Zero Email. The original copyright notice is kept in [LICENSE](../LICENSE).

The interface OpenMayl started from (layout, components, interactions and the
composer) was built by Mail0's contributors. The look has since been redone to
match Emayler on the web, but much of the code underneath is still theirs. To
everyone who built Zero: thank you.

**OpenMayl is not affiliated with or endorsed by Mail0 / Zero Email.** The Mail0
and Zero names and logos belong to their owners and are not used as OpenMayl
branding. OpenMayl reuses MIT-licensed code as the license permits, with this
notice.

## What was reused

- The `apps/mail` frontend: React Router 7, Vite, Tailwind CSS v4,
  shadcn-style components, the TipTap composer, jotai state, the TanStack
  Query data layer, lucide icons and the i18n catalog.
- The design of Zero's IMAP/SMTP engine: incremental UID sync, QRESYNC and
  CONDSTORE handling, bounded backfill, folder mapping, keyword labels,
  message categorization and the sanitization pipeline. These were
  reimplemented in Rust from the TypeScript originals (see
  [IMAP_PORT_SPEC.md](IMAP_PORT_SPEC.md)).

## What OpenMayl replaced

- Zero's Cloudflare Workers backend, Durable Objects, Postgres and hosted
  accounts are replaced by a local Rust engine (`crates/`) running inside a
  Tauri 2 desktop shell. There is no hosted dependency.
- Mail0/Zero branding, logos, icons and links are replaced by OpenMayl branding.
  No upstream marks are redistributed in OpenMayl builds.
- Telemetry and analytics integrations present upstream (Sentry, PostHog, Dub,
  Intercom) are removed.

## Third-party licenses in what we ship

| Component | License | Source |
|-----------|---------|--------|
| Inter, Geist Mono (fonts) | SIL Open Font License 1.1 | `apps/client/public/fonts/inter`, @fontsource-variable/geist-mono |
| lucide icons | ISC | lucide-react |
| shadcn-style UI primitives | MIT | carried over from Zero's components |
| React, Vite, Tailwind, TipTap, TanStack Query, jotai, DOMPurify and other npm dependencies | MIT / Apache-2.0 / ISC per package | `pnpm-lock.yaml` |
| Tauri | MIT / Apache-2.0 | tauri 2 |
| rustls, tokio, rusqlite, mail-parser, lettre, ammonia, keyring and other crates | MIT / Apache-2.0 per crate | `Cargo.lock` |

Full licence texts: [THIRD_PARTY_LICENSES.txt](../THIRD_PARTY_LICENSES.txt), made by
`scripts/third-party-licenses.py`.

Zero's marketing images, team photographs and other brand media are not part of
OpenMayl.
