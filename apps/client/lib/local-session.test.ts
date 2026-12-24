import { QueryClient } from '@tanstack/react-query';
import { afterEach, expect, it, vi } from 'vitest';
import { createProfile, ensureLocalProfile, getSession, SESSION_QUERY_KEY, signOut } from './local-session';

afterEach(() => vi.unstubAllGlobals());

it('publishes the new session before the inbox mounts after logout', async () => {
  const storage = new Map<string, string>();
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value),
    removeItem: (key: string) => storage.delete(key),
  });
  const client = new QueryClient();
  await createProfile();
  await signOut();
  await client.fetchQuery({ queryKey: SESSION_QUERY_KEY, queryFn: getSession });
  expect(client.getQueryData(SESSION_QUERY_KEY)).toBeNull();
  await ensureLocalProfile(client);
  await client.invalidateQueries();
  expect(client.getQueryData(SESSION_QUERY_KEY)).toMatchObject({ user: { id: 'local-user' } });
  client.clear();
});
