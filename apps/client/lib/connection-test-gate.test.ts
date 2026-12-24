import { describe, expect, it } from 'vitest';
import {
  connectionTestProblems,
  isPasswordMissing,
  serverSettingsChanged,
  type ServerFieldsLike,
} from '@/components/connection/connection-test-gate';

const server = (over: Partial<ServerFieldsLike>): ServerFieldsLike => ({
  host: '127.0.0.1',
  port: 993,
  security: 'tls',
  username: 'alice@example.com',
  ...over,
});

describe('serverSettingsChanged', () => {
  const initial = { imap: server({}), smtp: server({ port: 465 }) };

  it('is false when nothing changed', () => {
    expect(serverSettingsChanged(initial, initial.imap, initial.smtp)).toBe(false);
  });

  it('detects an SMTP port change (the closed-port edit)', () => {
    expect(
      serverSettingsChanged(initial, initial.imap, server({ port: 14099 })),
    ).toBe(true);
  });

  it('detects host/security/username changes on either server', () => {
    expect(serverSettingsChanged(initial, server({ host: 'imap.other' }), initial.smtp)).toBe(true);
    expect(
      serverSettingsChanged(initial, initial.imap, server({ port: 465, security: 'starttls' })),
    ).toBe(true);
    expect(
      serverSettingsChanged(initial, initial.imap, server({ port: 465, username: 'bob' })),
    ).toBe(true);
  });

  it('treats a missing initial (new account) as changed', () => {
    expect(serverSettingsChanged(undefined, initial.imap, initial.smtp)).toBe(true);
  });
});

describe('isPasswordMissing', () => {
  it('is true only for the empty string (backend rejects empty, no keep-stored path)', () => {
    expect(isPasswordMissing('')).toBe(true);
    expect(isPasswordMissing('audit-pass')).toBe(false);
  });

  it('treats whitespace as an entered password', () => {
    expect(isPasswordMissing(' ')).toBe(false);
  });
});

describe('connectionTestProblems', () => {
  it('is empty when both sides pass', () => {
    expect(connectionTestProblems({ imap: { ok: true }, smtp: { ok: true } })).toEqual([]);
  });

  it('names the failing side and surfaces the server error', () => {
    expect(
      connectionTestProblems({
        imap: { ok: true },
        smtp: { ok: false, error: 'connection error: Connection refused (os error 61)' },
      }),
    ).toEqual(['SMTP: connection error: Connection refused (os error 61)']);
  });

  it('falls back to generic wording without an error string', () => {
    expect(
      connectionTestProblems({ imap: { ok: false }, smtp: { ok: false, error: '  ' } }),
    ).toEqual(['IMAP: connection failed', 'SMTP: connection failed']);
  });
});
