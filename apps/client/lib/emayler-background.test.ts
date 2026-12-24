import { describe, expect, it, vi } from 'vitest';
import { MAILBOXES_TOAST_ID, settleMailboxes } from './emayler-background';

const deps = (status: unknown) => ({
  status: vi.fn().mockResolvedValue(status),
  dismiss: vi.fn(),
  failed: vi.fn(),
  changed: vi.fn(),
});

describe('settleMailboxes', () => {
  it('reports a result that finished before anything listened, then dismisses the toast', async () => {
    const d = deps({ pending: 0, results: [{ total: 2, saved: 1, failed: ['b@x.test'] }] });
    expect(await settleMailboxes(d)).toBe(false);
    expect(d.failed).toHaveBeenCalledWith(['b@x.test']);
    expect(d.changed).toHaveBeenCalledTimes(1);
    expect(d.dismiss).toHaveBeenCalledWith(MAILBOXES_TOAST_ID);
  });

  it('keeps the loading toast while saves are still running', async () => {
    const d = deps({ pending: 1, results: [] });
    expect(await settleMailboxes(d)).toBe(true);
    expect(d.dismiss).not.toHaveBeenCalled();
    expect(d.failed).not.toHaveBeenCalled();
  });

  it('dismisses when nothing is pending even without a result (nothing leaves a spinner behind)', async () => {
    const d = deps({ pending: 0, results: [] });
    expect(await settleMailboxes(d)).toBe(false);
    expect(d.dismiss).toHaveBeenCalledWith(MAILBOXES_TOAST_ID);
    expect(d.changed).not.toHaveBeenCalled();
  });

  it('tolerates a malformed status', async () => {
    const d = deps('nonsense');
    expect(await settleMailboxes(d)).toBe(false);
    expect(d.dismiss).toHaveBeenCalled();
  });
});
