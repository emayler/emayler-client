import { classifySendEntry, waitForSendOutcome, type SendOutboxEntryLike } from './send-outcome';
import { describe, expect, it } from 'vitest';

const noSleep = async () => {};
const entry = (overrides: Partial<SendOutboxEntryLike>): SendOutboxEntryLike => ({
  id: 7,
  status: 'queued',
  error: null,
  ...overrides,
});

/** fetchEntries stub replaying a scripted sequence (last value repeats). */
const scripted = (sequence: (SendOutboxEntryLike[] | Error)[]) => {
  let index = 0;
  return async () => {
    const step = sequence[Math.min(index++, sequence.length - 1)]!;
    if (step instanceof Error) throw step;
    return step;
  };
};

describe('classifySendEntry', () => {
  it('treats in-flight statuses as no outcome yet', () => {
    for (const status of ['queued', 'sending', 'processing', 'pending', 'waiting']) {
      expect(classifySendEntry(entry({ status }))).toBeNull();
    }
  });

  it('maps failed/dead to failed and uncertain states to uncertain', () => {
    expect(classifySendEntry(entry({ status: 'failed', error: 'boom' }))).toEqual({
      kind: 'failed',
      error: 'boom',
    });
    expect(classifySendEntry(entry({ status: 'dead' }))).toEqual({ kind: 'failed', error: null });
    expect(classifySendEntry(entry({ status: 'uncertain', error: '?' }))).toEqual({
      kind: 'uncertain',
      error: '?',
    });
  });
});

describe('waitForSendOutcome', () => {
  it('is sent immediately without an outbox id (synchronous/mock send)', async () => {
    let calls = 0;
    const outcome = await waitForSendOutcome({
      outboxId: null,
      fetchEntries: async () => {
        calls++;
        return [entry({})];
      },
      sleep: noSleep,
    });
    expect(outcome).toEqual({ kind: 'sent' });
    expect(calls).toBe(0);
  });

  it('is sent once the entry leaves the outbox list', async () => {
    const outcome = await waitForSendOutcome({
      outboxId: 7,
      fetchEntries: scripted([[entry({ status: 'sending' })], []]),
      timeoutMs: 1000,
      intervalMs: 250,
      sleep: noSleep,
    });
    expect(outcome).toEqual({ kind: 'sent' });
  });

  it('reports failed (with the outbox error) as soon as SMTP failure lands', async () => {
    const outcome = await waitForSendOutcome({
      outboxId: '7',
      fetchEntries: scripted([
        [entry({ status: 'queued' })],
        [entry({ status: 'failed', error: 'Connection refused (os error 61)' })],
      ]),
      timeoutMs: 5000,
      intervalMs: 250,
      sleep: noSleep,
    });
    expect(outcome).toEqual({ kind: 'failed', error: 'Connection refused (os error 61)' });
  });

  it('reports uncertain deliveries as uncertain, not sent', async () => {
    const outcome = await waitForSendOutcome({
      outboxId: 7,
      fetchEntries: scripted([[entry({ status: 'uncertain', error: 'lost' })]]),
      timeoutMs: 1000,
      intervalMs: 250,
      sleep: noSleep,
    });
    expect(outcome).toEqual({ kind: 'uncertain', error: 'lost' });
  });

  it('stays queued while the entry remains in flight past the budget', async () => {
    const outcome = await waitForSendOutcome({
      outboxId: 7,
      fetchEntries: scripted([[entry({ status: 'sending' })]]),
      timeoutMs: 500,
      intervalMs: 250,
      sleep: noSleep,
    });
    expect(outcome).toEqual({ kind: 'queued' });
  });

  it('ignores other entries and transient fetch errors', async () => {
    const outcome = await waitForSendOutcome({
      outboxId: 7,
      fetchEntries: scripted([
        new Error('transient'),
        [entry({ id: 99, status: 'failed', error: 'someone else' })],
        [],
      ]),
      timeoutMs: 2000,
      intervalMs: 250,
      sleep: noSleep,
    });
    // Entry 99 failing is not our send; ours absent on the next poll = sent.
    expect(outcome).toEqual({ kind: 'sent' });
  });
});
