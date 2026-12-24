import { describe, expect, it } from 'vitest';
import {
  isSessionQueryKey,
  shouldPersistQuery,
  stripSessionQuery,
} from './query-persist';

const query = (queryKey: readonly unknown[]) =>
  ({
    queryKey,
    state: { status: 'success', data: { ok: true } },
    getObserversCount: () => 0,
  }) as unknown as Parameters<typeof shouldPersistQuery>[0];

const trpcKey = (...path: string[]) => [[...path], { input: {}, type: 'query' }] as const;

describe('query persistence filters', () => {
  it('never persists the local session query', () => {
    expect(shouldPersistQuery(query(['emayl', 'session']))).toBe(false);
    expect(isSessionQueryKey(['emayl', 'session'])).toBe(true);
    expect(shouldPersistQuery(query(['emayl', 'settings']))).toBe(true);
  });

  it('still excludes sensitive/operational queries', () => {
    expect(shouldPersistQuery(query(['email-content', 'x']))).toBe(false);
    expect(shouldPersistQuery(query(trpcKey('mail', 'listThreads')))).toBe(false);
    expect(shouldPersistQuery(query(trpcKey('connections', 'getDefault')))).toBe(false);
    expect(shouldPersistQuery(query(trpcKey('outbox', 'list')))).toBe(false);
  });

  it('strips a previously persisted session query on restore', () => {
    const other = { queryKey: ['other'], queryHash: 'other', state: {} };
    const session = { queryKey: ['emayl', 'session'], queryHash: 'session', state: { data: null } };
    const client = {
      timestamp: 0,
      buster: '',
      clientState: { queries: [session, other], mutations: [] },
    } as never;
    const out = stripSessionQuery(client);
    expect(out.clientState.queries).toEqual([other]);
    expect(stripSessionQuery(out)).toBe(out);
  });
});
