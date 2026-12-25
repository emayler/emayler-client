import { mailboxSyncView, type MailboxSyncViewState } from './mailbox-sync-view';
import { describe, expect, it } from 'vitest';

const state: MailboxSyncViewState = {
  importedThreads: 7700,
  remainingThreads: 38100,
  pendingImports: 38102,
  blockedImports: 0,
  queuedChanges: 0,
  confirmingChanges: 0,
  blockedChanges: 0,
  paused: false,
  reason: null,
  retryAt: 0,
  backfillResumeAt: 0,
  reconciling: false,
};

describe('clear initial-import progress', () => {
  it('shows discovered totals without double-counting already imported verification jobs', () => {
    const view = mailboxSyncView(state, 0)!;
    expect(view.heading).toBe('Importing older mail · 7,700 of 45,800 threads stored');
    expect(view.detail).toContain('38,100 remaining');
    expect(view.detail).toContain('You can keep using OpenMayl');
    expect(view.percent).toBe(16);
  });

  it('does not claim a complete total while discovering the mailbox', () => {
    const view = mailboxSyncView({ ...state, reconciling: true }, 0)!;
    expect(view.heading).toBe('Discovering mailbox threads · 7,700 stored');
    expect(view.heading).not.toContain('of');
    expect(view.percent).toBeNull();
  });

  it('distinguishes quota pauses from temporary errors and normal scheduled recovery', () => {
    const paused = mailboxSyncView({ ...state, backfillResumeAt: 60000 }, 0)!;
    expect(paused.heading).toContain('Import paused');
    expect(paused.detail).toContain('server capacity');
    const error = mailboxSyncView({ ...state, reason: 'transient', retryAt: 60000 }, 0)!;
    expect(error.heading).toContain('Import retrying');
    expect(error.detail).toContain('Temporary sync error');
    const normal = mailboxSyncView({ ...state, retryAt: 60000 }, 0)!;
    expect(normal.heading).toContain('Importing older mail');
    expect(normal.detail).not.toContain('server capacity');
  });

  it('keeps import progress visible during label delivery and gives actionable blocked-state context', () => {
    expect(mailboxSyncView({ ...state, queuedChanges: 2 }, 0)?.detail).toContain(
      '2 label changes syncing',
    );
    const blocked = mailboxSyncView({ ...state, paused: true, reason: 'reauth_required' }, 0)!;
    expect(blocked.heading).toContain('Import needs attention');
    expect(blocked.detail).toContain('Reconnect your account');
    expect(blocked.attention).toBe(true);
  });

  it('never rounds an unfinished import up to 100% and hides idle completed sync', () => {
    expect(
      mailboxSyncView({ ...state, importedThreads: 10000, remainingThreads: 1 }, 0)?.percent,
    ).toBe(99);
    expect(mailboxSyncView({ ...state, remainingThreads: 0, pendingImports: 0 }, 0)).toBeNull();
  });

  it('surfaces dead-letter outbox failures with the rejected address and clear copy', () => {
    const view = mailboxSyncView(
      {
        ...state,
        remainingThreads: 0,
        pendingImports: 0,
        blockedChanges: 1,
        failedOutbox: 1,
        lastOutboxError:
          'recipient(s) rejected permanently by server: bad@test.emayl (550 5.1.1 user unknown)',
      },
      0,
    )!;
    expect(view.heading).toBe('Outbox needs attention');
    expect(view.attention).toBe(true);
    expect(view.detail).toContain('1 outbox item failed permanently and needs attention.');
    expect(view.detail).toContain('bad@test.emayl');
    expect(view.detail).toContain('Retry from the outbox below.');
    // Older payloads without failedOutbox fall back to blockedChanges once.
    const legacy = mailboxSyncView(
      { ...state, remainingThreads: 0, pendingImports: 0, blockedChanges: 2 },
      0,
    )!;
    expect(legacy.heading).toBe('Outbox needs attention');
    expect(legacy.detail).toContain('2 outbox items failed permanently');
    expect(legacy.detail).not.toContain('blocked operations');
  });
});
