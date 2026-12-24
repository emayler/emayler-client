import {
  EMAYLER_PRESET,
  getImapPresetById,
  IMAP_PRESETS,
  resolvePresetServerSettings,
} from '../components/connection/imap-presets';
import { describe, expect, it } from 'vitest';

describe('Emayler preset', () => {
  it('is the first preset offered in setup', () => {
    expect(IMAP_PRESETS[0]).toBe(EMAYLER_PRESET);
    expect(getImapPresetById('emayler')).toBe(EMAYLER_PRESET);
  });

  it('uses the documented Emayler servers with correct ports and security', () => {
    expect(EMAYLER_PRESET.imap).toEqual({
      host: 'imap.emayler.com',
      port: 993,
      security: 'tls',
    });
    expect(EMAYLER_PRESET.smtp).toEqual({
      host: 'smtp.emayler.com',
      port: 465,
      security: 'tls',
    });
    expect(EMAYLER_PRESET.serverSavesSent).toBe(false);
  });

  it('guides users to their existing Emayler credentials, custom domains included', () => {
    expect(EMAYLER_PRESET.placeholder).toContain('@emayler.email');
    expect(EMAYLER_PRESET.note).toMatch(/already use for Emayler/);
    expect(EMAYLER_PRESET.note).toMatch(/custom-domain/);
    expect(EMAYLER_PRESET.helpUrl).toBe('https://emayler.com');
  });

  it('works with any mailbox domain: hosts are fixed, username is the full address', () => {
    for (const email of ['you@emayler.email', 'hello@emayler.com', 'team@your-company.example']) {
      const resolved = resolvePresetServerSettings(EMAYLER_PRESET, email);
      expect(resolved.imap).toEqual({
        host: 'imap.emayler.com',
        port: 993,
        security: 'tls',
        username: email,
      });
      expect(resolved.smtp).toEqual({
        host: 'smtp.emayler.com',
        port: 465,
        security: 'tls',
        username: email,
      });
      expect(resolved.serverSavesSent).toBe(false);
    }
  });
});

describe('other presets stay supported', () => {
  it('keeps iCloud as an app-password preset after Emayler', () => {
    expect(IMAP_PRESETS.map((preset) => preset.id)).toEqual(['emayler', 'icloud']);
    expect(getImapPresetById('icloud')?.imap.host).toBe('imap.mail.me.com');
    expect(getImapPresetById('does-not-exist')).toBeUndefined();
  });
});
