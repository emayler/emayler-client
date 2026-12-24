/**
 * IMAP/SMTP providers with their own tile in the Connect Email dialog. Choosing one skips
 * server autodiscovery and fills in these settings (username = the email address, whatever
 * the mailbox domain — presets are never matched against the entered domain).
 * Keep in sync with the engine-side presets in crates/mail-protocol/src/discovery.rs.
 */
export interface ImapPreset {
  id: string;
  name: string;
  imap: { host: string; port: number; security: 'tls' | 'starttls' };
  smtp: { host: string; port: number; security: 'tls' | 'starttls' };
  serverSavesSent: boolean;
  /** Example address shown as the email placeholder. */
  placeholder: string;
  note: string;
  helpUrl: string;
}

/**
 * Emayler is the first option in setup. Server values are Emayler's
 * published settings: IMAP imap.emayler.com:993 TLS,
 * SMTP smtp.emayler.com:465 TLS, mailbox email + password as credentials.
 * Works for @emayler.email addresses and custom-domain mailboxes alike —
 * the entered address is only used as the username, never for discovery.
 */
export const EMAYLER_PRESET: ImapPreset = {
  id: 'emayler',
  name: 'Emayler',
  imap: { host: 'imap.emayler.com', port: 993, security: 'tls' },
  smtp: { host: 'smtp.emayler.com', port: 465, security: 'tls' },
  serverSavesSent: false,
  placeholder: 'you@emayler.email',
  note: 'Use the address you already use for Emayler and a generated Mail Apps password for your @emayler.email or custom-domain mailbox.',
  helpUrl: 'https://emayler.com',
};

export const ICLOUD_PRESET: ImapPreset = {
  id: 'icloud',
  name: 'iCloud',
  imap: { host: 'imap.mail.me.com', port: 993, security: 'tls' },
  smtp: { host: 'smtp.mail.me.com', port: 587, security: 'starttls' },
  serverSavesSent: true,
  placeholder: 'you@icloud.com',
  note: 'iCloud requires an app-specific password. Create one at account.apple.com under Sign-In and Security → App-Specific Passwords.',
  helpUrl: 'https://support.apple.com/en-us/102654',
};

export const IMAP_PRESETS: ImapPreset[] = [EMAYLER_PRESET, ICLOUD_PRESET];

export function getImapPresetById(id: string): ImapPreset | undefined {
  return IMAP_PRESETS.find((preset) => preset.id === id);
}

/**
 * Server settings for a preset once the user has entered their address.
 * The mailbox domain is deliberately ignored: custom-domain Emayler
 * mailboxes (and every other preset) use the preset hosts unchanged,
 * with the full entered address as the username for both servers.
 */
export function resolvePresetServerSettings(preset: ImapPreset, email: string) {
  return {
    imap: { ...preset.imap, username: email },
    smtp: { ...preset.smtp, username: email },
    serverSavesSent: preset.serverSavesSent,
  };
}
