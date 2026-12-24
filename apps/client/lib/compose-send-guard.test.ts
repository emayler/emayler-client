import { createSendGuard, persistedDraftId, runWithSendGuard } from './compose-send-guard';
import { describe, expect, it } from 'vitest';

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

describe('send guard re-entry', () => {
  it('claims synchronously: a second send in the same tick is rejected', async () => {
    const guard = createSendGuard();
    const gate = deferred();
    let calls = 0;

    const first = runWithSendGuard(guard, async () => {
      calls++;
      await gate.promise;
    });
    // Not yet rendered / flushed — the state flag would still read "not loading" here.
    const second = runWithSendGuard(guard, async () => {
      calls++;
    });

    await expect(second).resolves.toBe(false);
    expect(calls).toBe(1);
    expect(guard.held).toBe(true);

    gate.resolve();
    await expect(first).resolves.toBe(true);
    expect(guard.held).toBe(false);
  });

  it('rejects re-entry from inside the send itself', async () => {
    const guard = createSendGuard();
    let inner: boolean | undefined;
    const ran = await runWithSendGuard(guard, async () => {
      inner = await runWithSendGuard(guard, async () => {});
    });
    expect(ran).toBe(true);
    expect(inner).toBe(false);
    expect(guard.held).toBe(false);
  });

  it('releases after a failed send so a retry can run', async () => {
    const guard = createSendGuard();
    await expect(
      runWithSendGuard(guard, async () => {
        throw new Error('send failed');
      }),
    ).rejects.toThrow('send failed');
    expect(guard.held).toBe(false);

    let calls = 0;
    await expect(
      runWithSendGuard(guard, async () => {
        calls++;
      }),
    ).resolves.toBe(true);
    expect(calls).toBe(1);
  });

  it('releases after an early return (validation / canceled send)', async () => {
    const guard = createSendGuard();
    await expect(
      runWithSendGuard(guard, async () => {
        return;
      }),
    ).resolves.toBe(true);
    expect(guard.held).toBe(false);
    await expect(runWithSendGuard(guard, async () => {})).resolves.toBe(true);
  });
});

describe('persistedDraftId', () => {
  it('passes a valid persisted id through', () => {
    expect(persistedDraftId('draft-123')).toBe('draft-123');
  });

  it('treats null, undefined, and blank ids as not persisted', () => {
    expect(persistedDraftId(null)).toBeNull();
    expect(persistedDraftId(undefined)).toBeNull();
    expect(persistedDraftId('')).toBeNull();
    expect(persistedDraftId('   ')).toBeNull();
  });
});
