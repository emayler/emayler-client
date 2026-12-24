import {
  humanizeOutboxError,
  normalizeOutboxEntries,
  normalizeOutboxEntry,
  outboxSummary,
  parseRejectedRecipients,
  uncertainResendWarning,
} from './outbox-view';
import { refreshMailboxQueries } from './mail-cache-sync';
import { QueryClient, QueryObserver, hashKey } from '@tanstack/react-query';
import { describe, expect, it } from 'vitest';

describe('outbox view: undo window and interrupted sends', () => {
  it('marks a send interrupted by quitting as Not sent with Send now / Edit actions', () => {
    const view = normalizeOutboxEntry({
      id: 3,
      kind: 'send',
      status: 'failed',
      subject: 'Hello',
      error: 'closed_before_send',
      canRetry: true,
      canRestoreDraft: true,
    });
    // The engine reports dead entries to the wire as "failed".
    expect(view.notSent).toBe(true);
    expect(view.statusLabel).toBe('Not sent');
    const dead = normalizeOutboxEntry({
      id: 3,
      kind: 'send',
      status: 'dead',
      subject: 'Hello',
      error: 'closed_before_send',
      canRetry: true,
      canRestoreDraft: true,
    });
    expect(dead.notSent).toBe(true);
    expect(dead.canRetry && dead.canRestoreDraft).toBe(true);
    expect(dead.errorMessage).toMatch(/closed/i);
  });

  it('shows a held send as waiting, not as a retry', () => {
    const view = normalizeOutboxEntry({
      id: 4,
      kind: 'send',
      status: 'queued',
      subject: 'Soon',
      held: true,
      nextAttemptAt: '2099-01-01T00:00:05Z',
      canRetry: false,
      canRestoreDraft: false,
    });
    expect(view.pendingUndo).toBe(true);
    expect(view.retryAt).toBeUndefined();
    expect(view.holdUntil).toBe('2099-01-01T00:00:05Z');
    expect(view.needsAttention).toBe(false);
  });

  it('shows a scheduled send as scheduled: no undo countdown, no retry line', () => {
    const view = normalizeOutboxEntry({
      id: 6,
      kind: 'send',
      status: 'queued',
      subject: 'Later',
      held: true,
      scheduled: true,
      nextAttemptAt: '2099-01-01T09:00:00Z',
      canRetry: false,
      canRestoreDraft: false,
    });
    expect(view.isScheduled).toBe(true);
    expect(view.pendingUndo).toBe(false);
    expect(view.scheduledFor).toBe('2099-01-01T09:00:00Z');
    expect(view.retryAt).toBeUndefined();
    expect(view.holdUntil).toBeUndefined();
    expect(view.needsAttention).toBe(false);
    expect(view.statusLabel).toMatch(/2099/);
  });

  it('a released scheduled send is an ordinary queued send', () => {
    const view = normalizeOutboxEntry({ id: 7, kind: 'send', status: 'queued', held: false, scheduled: false });
    expect(view.isScheduled).toBe(false);
  });

  it('treats a raw `held` wire status as waiting, not unknown', () => {
    const view = normalizeOutboxEntry({ id: 5, kind: 'send', status: 'held', subject: 'Soon' });
    expect(view.status).toBe('queued');
    expect(view.needsAttention).toBe(false);
  });
});

describe('outbox view normalization', () => {
  it('labels failed sends/moves with kind-aware status and subject fallbacks', () => {
    const send = normalizeOutboxEntry({
      id: 7,
      kind: 'send',
      status: 'failed',
      subject: 'Hello',
      error: 'Connection timed out while contacting the mail server.',
      canRetry: true,
      canRestoreDraft: true,
    });
    expect(send).toMatchObject({
      id: '7',
      rawId: 7,
      kindLabel: 'Send',
      statusLabel: "Couldn't send",
      canRetry: true,
      canRestoreDraft: true,
      isUncertain: false,
      needsAttention: true,
    });
    expect(send.errorMessage).toContain('Connection timed out');

    const move = normalizeOutboxEntry({
      id: 'm1',
      kind: 'move',
      status: 'dead',
      subject: null,
      error: null,
      canRetry: false,
      canRestoreDraft: true,
    });
    expect(move.statusLabel).toContain('Move failed');
    expect(move.subject).toBe('Message move');
    expect(
      humanizeOutboxError(
        'invalid input: destination mailbox for label SPAM cannot be resolved yet',
        'move',
        'failed',
      ),
    ).toContain('couldn’t find the Spam folder');
    // Moves have no body to restore, even if the engine says otherwise.
    expect(move.canRestoreDraft).toBe(false);
    expect(move.errorMessage).toContain('automatic retries stopped');

    const noSubject = normalizeOutboxEntry({
      id: 's1',
      kind: 'send',
      status: 'failed',
      subject: '  ',
      error: null,
      canRetry: true,
      canRestoreDraft: true,
    });
    expect(noSubject.subject).toBe('(No subject)');
  });

  it('detects uncertain delivery from status tokens and ambiguous send errors', () => {
    for (const status of ['uncertain', 'unknown', 'ambiguous', 'processing', 'in_flight']) {
      const entry = normalizeOutboxEntry({
        id: status,
        kind: 'send',
        status,
        subject: 'Hi',
        error: null,
        canRetry: true,
        canRestoreDraft: true,
      });
      expect(entry.isUncertain, status).toBe(true);
      expect(entry.statusLabel).not.toBe("Couldn't send");
    }
    const ambiguousError = normalizeOutboxEntry({
      id: 'a1',
      kind: 'send',
      status: 'failed',
      subject: 'Hi',
      error: "SMTP connection dropped; the message may have been delivered",
      canRetry: true,
      canRestoreDraft: true,
    });
    expect(ambiguousError.isUncertain).toBe(true);
    expect(uncertainResendWarning(ambiguousError)).toContain('second copy');
    expect(uncertainResendWarning(ambiguousError)).toContain('Hi');

    // A failed move can be safely retried: identical error text is not a
    // duplicate-delivery risk.
    const move = normalizeOutboxEntry({
      id: 'mv1',
      kind: 'move',
      status: 'failed',
      subject: 'Thread',
      error: 'the message may have been delivered',
      canRetry: true,
      canRestoreDraft: false,
    });
    expect(move.isUncertain).toBe(false);
  });

  it('humanizes operational errors: maps codes, hides bare codes, caps prose', () => {
    expect(humanizeOutboxError('auth_failed', 'send', 'failed')).toContain('reconnect');
    expect(humanizeOutboxError('ECONNREFUSED', 'send', 'failed')).toContain("didn't send");
    expect(humanizeOutboxError(null, 'move', 'queued')).toContain('Waiting');
    expect(humanizeOutboxError('  ', 'send', 'uncertain')).toContain('already have arrived');
    const long = humanizeOutboxError('x'.repeat(40) + ' ' + 'y'.repeat(300), 'send', 'failed');
    expect(long.length).toBeLessThanOrEqual(221);
    expect(humanizeOutboxError('first line\nsecond stack line', 'send', 'failed')).toBe(
      'first line',
    );
  });

  it('derives capability defaults only when the engine omits them', () => {
    const omitted = normalizeOutboxEntry({
      id: 'd1',
      kind: 'send',
      status: 'dead',
      subject: 'Old',
      error: null,
    });
    expect(omitted.canRestoreDraft).toBe(true);
    const queued = normalizeOutboxEntry({
      id: 'd2',
      kind: 'send',
      status: 'queued',
      subject: 'Soon',
      error: null,
    });
    expect(queued.canRetry).toBe(false);
    expect(queued.needsAttention).toBe(false);
  });

  it('labels durable appendSent entries as Sent copy with retry and no restore-draft', () => {
    const entry = normalizeOutboxEntry({
      id: 'as1',
      kind: 'appendSent',
      status: 'failed',
      subject: 'Design review',
      error: null,
      canRetry: true,
      canRestoreDraft: true,
    });
    expect(entry.kind).toBe('appendSent');
    expect(entry.kindLabel).toBe('Sent copy');
    expect(entry.statusLabel).toBe("Couldn't save Sent copy");
    expect(entry.canRetry).toBe(true);
    expect(entry.canRestoreDraft).toBe(false);
    expect(entry.isUncertain).toBe(false);
    expect(entry.errorMessage).toMatch(/sent.*Sent copy/i);
    expect(entry.errorMessage).toMatch(/without sending again/i);
    const dead = normalizeOutboxEntry({
      id: 'as2',
      kind: 'appendSent',
      status: 'dead',
      subject: '',
      error: null,
      canRetry: true,
      canRestoreDraft: false,
    });
    expect(dead.statusLabel).toBe('Sent copy failed. Action needed');
    expect(dead.subject).toBe('Sent copy');
    expect(dead.errorMessage).toMatch(/will not resend/i);
  });

  it('shows permanent recipient rejections with the rejected addresses from the error', () => {
    const raw =
      'recipient(s) rejected permanently by server: bad@test.emayl, other@test.emayl (550 5.1.1 user unknown)';
    expect(parseRejectedRecipients(raw)).toEqual(['bad@test.emayl', 'other@test.emayl']);
    expect(
      humanizeOutboxError(raw, 'send', 'dead'),
    ).toBe(
      'The server permanently rejected recipients bad@test.emayl, other@test.emayl. The message was not sent.',
    );
    expect(
      humanizeOutboxError(
        'recipients rejected permanently: bad@test.emayl; 550 unknown',
        'send',
        'failed',
      ),
    ).toBe('The server permanently rejected recipient bad@test.emayl. The message was not sent.');
    expect(parseRejectedRecipients('Connection timed out')).toEqual([]);
  });

  it('drops delivered entries and summarizes attention counts', () => {
    const entries = normalizeOutboxEntries([
      { id: '1', kind: 'send', status: 'sent', subject: 'Done', error: null, canRetry: false, canRestoreDraft: false },
      { id: '2', kind: 'send', status: 'uncertain', subject: 'Maybe', error: null, canRetry: true, canRestoreDraft: true },
      { id: '3', kind: 'move', status: 'failed', subject: 'Thread', error: null, canRetry: true, canRestoreDraft: false },
      { id: '4', kind: 'send', status: 'queued', subject: 'Later', error: null, canRetry: false, canRestoreDraft: false },
    ]);
    expect(entries.map((e) => e.id)).toEqual(['2', '3', '4']);
    expect(outboxSummary(entries)).toEqual({
      count: 3,
      attentionCount: 2,
      uncertainCount: 1,
      label: 'Outbox · 2 need attention',
    });
    expect(outboxSummary([])).toBeNull();
  });
});

describe('outbox query invalidation', () => {
  it('refreshMailboxQueries invalidates the account outbox list when passed', async () => {
    const client = new QueryClient({
      defaultOptions: {
        queries: { staleTime: 3600000, retry: false, queryKeyHashFn: (key) => hashKey([{ connectionId: 'acc-1' }, ...key]) },
      },
    });
    const outboxKey = [['outbox', 'list'], { input: { accountId: 'acc-1' }, type: 'query' }] as const;
    client.setQueryData(outboxKey, [{ id: '1' }]);
    let fetches = 0;
    const observer = new QueryObserver(client, {
      queryKey: outboxKey,
      queryFn: async () => {
        fetches++;
        return [{ id: '2' }];
      },
    });
    const unsubscribe = observer.subscribe(() => {});
    await refreshMailboxQueries(client, {
      lists: [['mail', 'listThreads']],
      counts: [['mail', 'count']],
      outbox: outboxKey,
    });
    expect(client.getQueryData(outboxKey)).toEqual([{ id: '2' }]);
    expect(fetches).toBe(1);
    unsubscribe();
    client.clear();
  });
});
