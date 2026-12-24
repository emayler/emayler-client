import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { runPendingSend, type PendingSendUi } from './pending-send';

function fakeUi() {
  const events: string[] = [];
  let undo: (() => void) | null = null;
  const ui: PendingSendUi = {
    countdown: ({ secondsLeft, onUndo }) => {
      events.push(`count:${secondsLeft}`);
      undo = onUndo;
    },
    working: () => events.push('working'),
    undoFailed: () => events.push('undoFailed'),
    outcome: (o) => events.push(`outcome:${o.kind}`),
    sendFailed: () => events.push('sendFailed'),
    dismiss: () => events.push('dismiss'),
    scheduled: (at) => events.push(`scheduled:${at}`),
  };
  return { ui, events, clickUndo: () => undo?.() };
}

const payload = { to: [{ email: 'bob@x.test' }], subject: 'Hi', message: '<p>body</p>' };

describe('runPendingSend', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('binds the message to the account captured at Send, not the active one later', async () => {
    let activeAccount = 'work';
    const send = vi.fn(async (p: Record<string, unknown>) => {
      void activeAccount;
      return { outboxId: 7, ...p } as { outboxId: number };
    });
    const { ui } = fakeUi();
    const accountAtSend = activeAccount;
    const done = runPendingSend({
      accountId: accountAtSend,
      seconds: 5,
      payload,
      send,
      undo: vi.fn(),
      fetchOutbox: async () => [],
      ui,
      onUndone: vi.fn(),
    });
    // The user switches the sidebar to another mailbox during the delay.
    activeAccount = 'personal';
    await vi.advanceTimersByTimeAsync(6000);
    await done;
    expect(send).toHaveBeenCalledTimes(1);
    expect(send.mock.calls[0]![0]).toMatchObject({ accountId: 'work', sendDelaySeconds: 5 });
  });

  it('counts down in the toast, then reports the real outcome', async () => {
    const { ui, events } = fakeUi();
    const done = runPendingSend({
      accountId: 'a',
      seconds: 3,
      payload,
      send: async () => ({ outboxId: 1 }),
      undo: vi.fn(),
      fetchOutbox: async () => [], // entry left the list => delivered
      ui,
      onUndone: vi.fn(),
    });
    await vi.advanceTimersByTimeAsync(4000);
    await done;
    expect(events[0]).toBe('count:3');
    expect(events).toContain('count:2');
    expect(events.slice(-2)).toEqual(['working', 'outcome:sent']);
  });

  it('undo restores the full draft and never reports a send', async () => {
    const { ui, events, clickUndo } = fakeUi();
    const onUndone = vi.fn();
    const undo = vi.fn(async () => ({ draftId: 'draft-restored-1' }));
    const done = runPendingSend({
      accountId: 'work',
      seconds: 5,
      payload,
      send: async () => ({ outboxId: 42 }),
      undo,
      fetchOutbox: async () => [],
      ui,
      onUndone,
    });
    await vi.advanceTimersByTimeAsync(1500);
    clickUndo();
    await vi.advanceTimersByTimeAsync(10_000);
    await done;
    expect(undo).toHaveBeenCalledWith({ accountId: 'work', id: 42 });
    expect(onUndone).toHaveBeenCalledWith('draft-restored-1');
    expect(events).toContain('dismiss');
    expect(events.some((e) => e.startsWith('outcome'))).toBe(false);
  });

  it('a late undo keeps the send and reports its outcome (never sent twice)', async () => {
    const { ui, events, clickUndo } = fakeUi();
    const send = vi.fn(async () => ({ outboxId: 9 }));
    const onUndone = vi.fn();
    const done = runPendingSend({
      accountId: 'work',
      seconds: 5,
      payload,
      send,
      undo: async () => {
        throw new Error('not waiting in its undo window');
      },
      fetchOutbox: async () => [],
      ui,
      onUndone,
    });
    await vi.advanceTimersByTimeAsync(1000);
    clickUndo();
    await vi.advanceTimersByTimeAsync(2000);
    await done;
    expect(send).toHaveBeenCalledTimes(1);
    expect(onUndone).not.toHaveBeenCalled();
    expect(events).toContain('undoFailed');
    expect(events.at(-1)).toBe('outcome:sent');
  });

  it('a hung undo IPC times out instead of freezing the toast', async () => {
    const { ui, events, clickUndo } = fakeUi();
    const onUndone = vi.fn();
    const done = runPendingSend({
      accountId: 'work',
      seconds: 5,
      payload,
      send: async () => ({ outboxId: 9 }),
      undo: () => new Promise<{ draftId: string }>(() => {}),
      fetchOutbox: async () => [],
      ui,
      onUndone,
      outcomeTimeoutMs: 1000,
    });
    await vi.advanceTimersByTimeAsync(1000);
    clickUndo();
    await vi.advanceTimersByTimeAsync(5000);
    await done;
    expect(onUndone).not.toHaveBeenCalled();
    expect(events).toContain('undoFailed');
  });

  it('drives the countdown from the engine deadline, not the local delay', async () => {
    const { ui, events } = fakeUi();
    const holdUntil = new Date(Date.now() + 8000).toISOString();
    const done = runPendingSend({
      accountId: 'a',
      seconds: 5,
      payload,
      send: async () => ({ outboxId: 1, holdUntil }),
      undo: vi.fn(),
      fetchOutbox: async () => [],
      ui,
      onUndone: vi.fn(),
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(events[0]).toBe('count:8');
    // Still counting (and Undo still offered) after the local 5 s have passed.
    await vi.advanceTimersByTimeAsync(5500);
    expect(events).not.toContain('working');
    await vi.advanceTimersByTimeAsync(4000);
    await done;
    expect(events.slice(-2)).toEqual(['working', 'outcome:sent']);
  });

  it('recovers a lost undo response by retrying (idempotent) and never reports sent', async () => {
    const { ui, events, clickUndo } = fakeUi();
    const onUndone = vi.fn();
    const undo = vi
      .fn()
      .mockRejectedValueOnce(new Error('response lost'))
      .mockResolvedValueOnce({ draftId: 'draft-restored-3' });
    const done = runPendingSend({
      accountId: 'work',
      seconds: 5,
      payload,
      send: async () => ({ outboxId: 3 }),
      undo,
      fetchOutbox: async () => [],
      ui,
      onUndone,
    });
    await vi.advanceTimersByTimeAsync(1000);
    clickUndo();
    await vi.advanceTimersByTimeAsync(10_000);
    await done;
    expect(undo).toHaveBeenCalledTimes(2);
    expect(onUndone).toHaveBeenCalledWith('draft-restored-3');
    expect(events.some((e) => e.startsWith('outcome'))).toBe(false);
    expect(events).not.toContain('undoFailed');
  });

  it('an exception in onUndone is not treated as a failed undo', async () => {
    const { ui, events, clickUndo } = fakeUi();
    const err = vi.spyOn(console, 'error').mockImplementation(() => {});
    const undo = vi.fn(async () => ({ draftId: 'd-9' }));
    const done = runPendingSend({
      accountId: 'work',
      seconds: 5,
      payload,
      send: async () => ({ outboxId: 9 }),
      undo,
      fetchOutbox: async () => [],
      ui,
      onUndone: () => {
        throw new Error('ui blew up');
      },
    });
    await vi.advanceTimersByTimeAsync(1000);
    clickUndo();
    await vi.advanceTimersByTimeAsync(10_000);
    await done;
    expect(undo).toHaveBeenCalledTimes(1);
    expect(events).not.toContain('undoFailed');
    expect(events.some((e) => e.startsWith('outcome'))).toBe(false);
    err.mockRestore();
  });

  it('delay 0 sends immediately with no countdown', async () => {
    const { ui, events } = fakeUi();
    const send = vi.fn(async (_p: Record<string, unknown>) => ({ outboxId: 3 }));
    const done = runPendingSend({
      accountId: 'a',
      seconds: 0,
      payload,
      send,
      undo: vi.fn(),
      fetchOutbox: async () => [],
      ui,
      onUndone: vi.fn(),
    });
    await vi.advanceTimersByTimeAsync(500);
    await done;
    expect(send.mock.calls[0]![0]).toMatchObject({ sendDelaySeconds: 0 });
    expect(events.some((e) => e.startsWith('count'))).toBe(false);
    expect(events.at(-1)).toBe('outcome:sent');
  });

  it('keeps an uncertain delivery visible instead of claiming success', async () => {
    const { ui, events } = fakeUi();
    const done = runPendingSend({
      accountId: 'a',
      seconds: 1,
      payload,
      send: async () => ({ outboxId: 5 }),
      undo: vi.fn(),
      fetchOutbox: async () => [{ id: 5, status: 'uncertain', error: 'x' }],
      ui,
      onUndone: vi.fn(),
    });
    await vi.advanceTimersByTimeAsync(2000);
    await done;
    expect(events.at(-1)).toBe('outcome:uncertain');
  });

  it('reports a failure to hand the message to the engine', async () => {
    const { ui, events } = fakeUi();
    await runPendingSend({
      accountId: 'a',
      seconds: 5,
      payload,
      send: async () => {
        throw new Error('boom');
      },
      undo: vi.fn(),
      fetchOutbox: async () => [],
      ui,
      onUndone: vi.fn(),
    });
    expect(events).toEqual(['sendFailed']);
  });

  it('a scheduled send skips the undo countdown and the outcome wait', async () => {
    const send = vi.fn(async (_p: Record<string, unknown>) => ({ outboxId: 9, scheduledFor: '2026-12-21T15:00:00Z' }));
    const fetchOutbox = vi.fn(async () => []);
    const { ui, events } = fakeUi();
    await runPendingSend({
      accountId: 'work',
      seconds: 10,
      scheduleAt: '2026-12-21T15:00:00.000Z',
      payload,
      send,
      undo: vi.fn(),
      fetchOutbox,
      ui,
      onUndone: vi.fn(),
    });
    expect(send.mock.calls[0]![0]).toMatchObject({
      accountId: 'work',
      sendDelaySeconds: 0,
      sendAt: '2026-12-21T15:00:00.000Z',
    });
    expect(events).toEqual(['scheduled:2026-12-21T15:00:00Z']);
    expect(fetchOutbox).not.toHaveBeenCalled();
  });

  it('a refused scheduled send reports a failed hand-off', async () => {
    const { ui, events } = fakeUi();
    await runPendingSend({
      accountId: 'work',
      seconds: 0,
      scheduleAt: '2020-01-01T00:00:00Z',
      payload,
      send: async () => {
        throw new Error('scheduled time must be in the future');
      },
      undo: vi.fn(),
      fetchOutbox: async () => [],
      ui,
      onUndone: vi.fn(),
    });
    expect(events).toEqual(['sendFailed']);
  });
});
