# Security policy

Email is untrusted content; credentials are the most sensitive data this app holds. Read docs/SECURITY_MODEL.md for the threat model and mandatory mitigations.

## Reporting a vulnerability

Please open a private security advisory on the repository, or contact security@emayler.com. Include reproduction steps and affected versions. We will acknowledge within 72 hours and keep you posted on the fix.

## Scope

In scope: HTML sanitization bypasses, credential storage/handling, TLS handling, IPC surface abuse, path traversal via attachments, MIME parsing memory safety, sync data corruption.

Out of scope: the user's own mail server security, phishing content that renders as phishing (that's email), upstream dependency CVEs without an exploit path in OpenMayl.

## Non-goals we state honestly

- OpenMayl does not claim end-to-end encryption.
- The local SQLite store is not app-level encrypted in v1; the OS account/disk encryption (FileVault/BitLocker/LUKS) applies.
