import { describe, expect, it } from 'vitest';
import { createAuthFailureTracker, parseLoginOutcome } from './auth-failure';

describe('auth failure tracker', () => {
  it('notifies once for the IMAP, SMTP and IDLE failures of one episode', () => {
    const tracker = createAuthFailureTracker();
    const events = ['syncing', 'authFailed', 'syncing', 'authFailed', 'offline', 'authFailed'];
    const told = events.filter((status) => tracker.shouldNotify('acc-a', status));
    expect(told).toHaveLength(1);
  });

  it('keeps accounts apart', () => {
    const tracker = createAuthFailureTracker();
    expect(tracker.shouldNotify('acc-a', 'authFailed')).toBe(true);
    expect(tracker.shouldNotify('acc-b', 'authFailed')).toBe(true);
    expect(tracker.shouldNotify('acc-a', 'authFailed')).toBe(false);
  });

  it('starts a new episode after the account is active again', () => {
    const tracker = createAuthFailureTracker();
    expect(tracker.shouldNotify('acc-a', 'authFailed')).toBe(true);
    expect(tracker.shouldNotify('acc-a', 'active')).toBe(false);
    expect(tracker.shouldNotify('acc-a', 'authFailed')).toBe(true);
  });

  it('stays quiet for an account the login result already reported', () => {
    const tracker = createAuthFailureTracker();
    tracker.markNotified('acc-b');
    expect(tracker.shouldNotify('acc-b', 'authFailed')).toBe(false);
    tracker.reset('acc-b');
    expect(tracker.shouldNotify('acc-b', 'authFailed')).toBe(true);
  });
});

describe('parseLoginOutcome', () => {
  it('reads the disconnected addresses', () => {
    expect(
      parseLoginOutcome({ id: 'acc-a', disconnected: [{ address: 'b@x.example', accountId: 'acc-b' }] }),
    ).toEqual({ id: 'acc-a', disconnected: [{ address: 'b@x.example', accountId: 'acc-b' }], pending: [] });
    expect(parseLoginOutcome({ id: 'a', disconnected: [], pending: ['c@x.example', 4] }).pending).toEqual(['c@x.example']);
  });

  it('accepts a bare account id and ignores malformed entries', () => {
    expect(parseLoginOutcome('acc-a')).toEqual({ id: 'acc-a', disconnected: [], pending: [] });
    expect(parseLoginOutcome({ id: 'a', disconnected: [null, { address: '' }, 3] }).disconnected).toEqual([]);
  });
});

describe('locale messages', () => {
  it('ships the address-naming strings in every locale', async () => {
    const { readdirSync, readFileSync } = await import('node:fs');
    const dir = new URL('../messages/', import.meta.url);
    for (const file of readdirSync(dir).filter((f) => f.endsWith('.json'))) {
      const bridge = JSON.parse(readFileSync(new URL(file, dir), 'utf8')).common.syncBridge;
      expect(bridge.signInFailedFor, file).toContain('{address}');
      expect(bridge.mailboxDisconnected, file).toContain('{address}');
      expect(bridge.reconnect, file).toBeTruthy();
    }
  });
});
