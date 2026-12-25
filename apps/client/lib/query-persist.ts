import { defaultShouldDehydrateQuery } from '@tanstack/react-query';
import type { PersistedClient } from '@tanstack/react-query-persist-client';

const isTrpcPath = (queryKey: readonly unknown[], ...path: string[]) => {
  const head = queryKey[0];
  return Array.isArray(head) && path.every((segment, i) => head[i] === segment);
};

export const isSessionQueryKey = (queryKey: readonly unknown[]) =>
  queryKey[0] === 'emayl' && queryKey[1] === 'session';

/**
 * The persister re-serializes the whole dehydrated cache to IndexedDB on every cache
 * change (throttled ~5s) on the main thread, so keep the snapshot small:
 * - never persist file listings (they belong to the server and are read again when opened)
 * - never persist processed bodies / attachments (large, cheap to refetch)
 * - never persist the infinite mail lists (the bulk of the cache; a cold start refetches
 *   them locally in milliseconds, then rows render from their summaries)
 * - persist mail.get only for threads currently observed (open thread, rows without a list
 *   summary). Without this, the longer in-memory gcTime would make the snapshot grow with
 *   every thread visited.
 * - never persist auth/session state: a cached null session would otherwise outlive
 *   profile creation and keep the user signed out until IndexedDB is cleared.
 */
export const shouldPersistQuery: typeof defaultShouldDehydrateQuery = (query) => {
  if (isSessionQueryKey(query.queryKey)) return false;
  if (!defaultShouldDehydrateQuery(query)) return false;
  if (query.queryKey[0] === 'email-content' || query.queryKey[0] === 'files') return false;
  if (isTrpcPath(query.queryKey, 'mail', 'getMessageAttachments')) return false;
  if (
    isTrpcPath(query.queryKey, 'mail', 'listThreads') ||
    isTrpcPath(query.queryKey, 'mail', 'listUnifiedInbox')
  )
    return false;
  if (isTrpcPath(query.queryKey, 'mail', 'get')) return query.getObserversCount() > 0;
  // Must match the server's current default; a restored copy can point at another account.
  if (isTrpcPath(query.queryKey, 'connections', 'getDefault')) return false;
  // Operational queue state must be refetched live after reload: a
  // persisted failed/uncertain entry could otherwise be acted on twice
  // (duplicate send/draft) after the engine already consumed it.
  if (isTrpcPath(query.queryKey, 'outbox', 'list')) return false;
  return true;
};

/** Drop a previously persisted session query before it can be restored. */
export function stripSessionQuery(client: PersistedClient): PersistedClient {
  const queries = client.clientState.queries;
  if (!queries.some((query) => isSessionQueryKey(query.queryKey))) return client;
  return {
    ...client,
    clientState: {
      ...client.clientState,
      queries: queries.filter((query) => !isSessionQueryKey(query.queryKey)),
    },
  };
}

