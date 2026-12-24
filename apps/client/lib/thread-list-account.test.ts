import { describe, expect, it } from 'vitest';
import { resolveThreadListAccount, threadListInputWithAccount } from './thread-list-account';
import { shouldKeepPreviousThreadData } from './thread-list-placeholder';

const base = { folder: 'draft', q: '', labelIds: [] as string[] };

describe('thread list account gate', () => {
  it('waits while the active connection is unresolved', () => {
    expect(resolveThreadListAccount({ connectionId: undefined, isPending: true })).toEqual({
      enabled: false,
      accountId: '',
    });
    expect(resolveThreadListAccount({ connectionId: 'acc-1', isPending: true }).enabled).toBe(
      false,
    );
  });

  it('enables with the account id once the connection settles', () => {
    expect(resolveThreadListAccount({ connectionId: 'acc-1', isPending: false })).toEqual({
      enabled: true,
      accountId: 'acc-1',
    });
  });

  it('settles to the legacy empty key when no account is configured', () => {
    expect(resolveThreadListAccount({ connectionId: null, isPending: false })).toEqual({
      enabled: true,
      accountId: '',
    });
    expect(resolveThreadListAccount({ connectionId: undefined, isPending: false })).toEqual({
      enabled: true,
      accountId: '',
    });
  });

  it('keys the list input by account so accounts never share a cached list', () => {
    const acc1 = threadListInputWithAccount(base, 'acc-1');
    const acc2 = threadListInputWithAccount(base, 'acc-2');
    const pending = threadListInputWithAccount(base, '');
    expect(acc1.connectionId).toBe('acc-1');
    expect(acc1.folder).toBe('draft');
    expect(acc1).not.toEqual(acc2);
    expect(acc1).not.toEqual(pending);
    // The pending-key input is the one used before the account
    // resolves; it must differ from every settled account key.
    expect(pending.connectionId).toBe('');
  });
});

describe('thread list placeholder across accounts', () => {
  const key = (input: Record<string, unknown>) =>
    [['mail', 'listThreads'], { input, type: 'infinite' }] as const;

  it('keeps previous data only for the same account', () => {
    expect(
      shouldKeepPreviousThreadData(key({ ...base, connectionId: 'acc-1' }), {
        folder: 'draft',
        labelIds: [],
        connectionId: 'acc-1',
      }),
    ).toBe(true);
    expect(
      shouldKeepPreviousThreadData(key({ ...base, connectionId: 'acc-1' }), {
        folder: 'draft',
        labelIds: [],
        connectionId: 'acc-2',
      }),
    ).toBe(false);
    expect(
      shouldKeepPreviousThreadData(key({ ...base, connectionId: 'acc-1' }), {
        folder: 'draft',
        labelIds: [],
        connectionId: '',
      }),
    ).toBe(false);
  });
});
