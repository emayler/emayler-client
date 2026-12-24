import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

/**
 * Exercises the synthetic mock transport's outbox procedures with a fresh
 * module per test (the mock state is a module singleton), covering
 * account scoping, retry consumption, and duplicate-safe draft restore.
 */
async function loadTransport() {
  vi.resetModules();
  const mod = await import('./mock-mail-server');
  return mod.mockTrpcTransport;
}

describe('mock outbox transport', () => {
  beforeEach(() => vi.resetModules());
  afterEach(() => vi.resetModules());

  it('lists entries only for their own account', async () => {
    const transport = await loadTransport();
    const own = (await transport('outbox.list', { accountId: 'conn-personal' })) as {
      id: string;
    }[];
    expect(own.length).toBeGreaterThan(0);
    expect(await transport('outbox.list', { accountId: 'conn-work' })).toEqual([]);
  });

  it('retry consumes the entry and rejects unknown/account-mismatched ids', async () => {
    const transport = await loadTransport();
    await expect(
      transport('outbox.retry', { accountId: 'conn-work', id: 'outbox-send-failed-1' }),
    ).rejects.toThrow(/not found/i);
    await expect(
      transport('outbox.retry', { accountId: 'conn-personal', id: 'outbox-send-failed-1' }),
    ).resolves.toEqual({ success: true });
    const after = (await transport('outbox.list', { accountId: 'conn-personal' })) as {
      id: string;
    }[];
    expect(after.some((e) => e.id === 'outbox-send-failed-1')).toBe(false);
  });

  it('uncertain retry requires acknowledgement and otherwise changes nothing', async () => {
    const transport = await loadTransport();
    await expect(
      transport('outbox.retry', { accountId: 'conn-personal', id: 'outbox-send-uncertain-1' }),
    ).rejects.toThrow(/uncertain.*duplicate|duplicate/i);
    const stillThere = (await transport('outbox.list', { accountId: 'conn-personal' })) as {
      id: string;
    }[];
    expect(stillThere.some((e) => e.id === 'outbox-send-uncertain-1')).toBe(true);
    await expect(
      transport('outbox.retry', {
        accountId: 'conn-personal',
        id: 'outbox-send-uncertain-1',
        acknowledgeUncertain: true,
      }),
    ).resolves.toEqual({ success: true });
  });

  it('restoreDraft creates one draft, consumes the entry, and refuses moves', async () => {
    const transport = await loadTransport();
    await expect(
      transport('outbox.restoreDraft', { accountId: 'conn-personal', id: 'outbox-move-failed-1' }),
    ).rejects.toThrow(/draft/i);

    const restored = (await transport('outbox.restoreDraft', {
      accountId: 'conn-personal',
      id: 'outbox-send-failed-1',
    })) as { draftId: string };
    expect(restored.draftId).toBeTruthy();

    const draft = (await transport('drafts.get', { id: restored.draftId })) as {
      subject?: string;
    };
    expect(draft.subject).toBe('Design review: onboarding flow');

    // Second restore of the consumed entry must not mint a duplicate draft.
    await expect(
      transport('outbox.restoreDraft', { accountId: 'conn-personal', id: 'outbox-send-failed-1' }),
    ).rejects.toThrow(/not found/i);
  });

  it('syncStatus blockedChanges tracks dead outbox entries', async () => {
    const transport = await loadTransport();
    const before = (await transport('mail.syncStatus', undefined)) as {
      blockedChanges: number;
      failedOutbox: number;
      lastOutboxError: string | null;
    };
    expect(before.blockedChanges).toBe(1);
    expect(before.failedOutbox).toBe(1);
    expect(before.lastOutboxError).toBeTruthy();
    await transport('outbox.restoreDraft', {
      accountId: 'conn-personal',
      id: 'outbox-send-dead-1',
    });
    const after = (await transport('mail.syncStatus', undefined)) as {
      blockedChanges: number;
      failedOutbox: number;
      lastOutboxError: string | null;
    };
    expect(after.blockedChanges).toBe(0);
    expect(after.failedOutbox).toBe(0);
    expect(after.lastOutboxError).toBeNull();
  });

  it('a delayed send is held in Outbox for its account and undo restores the draft', async () => {
    const transport = await loadTransport();
    const sent = (await transport('mail.send', {
      to: [{ email: 'bob@example.com' }],
      subject: 'Held',
      message: '<p>x</p>',
      accountId: 'conn-work',
      sendDelaySeconds: 30,
    })) as { outboxId: string };
    const work = (await transport('outbox.list', { accountId: 'conn-work' })) as {
      id: string;
      held?: boolean;
    }[];
    expect(work.map((e) => e.id)).toContain(sent.outboxId);
    expect(work.find((e) => e.id === sent.outboxId)?.held).toBe(true);
    const personal = (await transport('outbox.list', { accountId: 'conn-personal' })) as {
      id: string;
    }[];
    expect(personal.map((e) => e.id)).not.toContain(sent.outboxId);
    const { draftId } = (await transport('outbox.undoSend', {
      accountId: 'conn-work',
      id: sent.outboxId,
    })) as { draftId: string };
    const draft = (await transport('drafts.get', { id: draftId })) as { subject: string };
    expect(draft.subject).toBe('Held');
    // Idempotent: a repeat undo returns the same draft.
    await expect(
      transport('outbox.undoSend', { accountId: 'conn-work', id: sent.outboxId }),
    ).resolves.toEqual({ draftId });
  });
});
