import { useTRPC } from '@/providers/query-provider';
import { useCallback } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';

export const useConnections = () => {
  const trpc = useTRPC();
  const connectionsQuery = useQuery(trpc.connections.list.queryOptions());
  return connectionsQuery;
};

/**
 * The server resolves every mail query against the user's default connection, so this must
 * always agree with it. It's cheap, so revalidate on mount/focus (another tab may have
 * switched accounts) and never restore it from the IndexedDB snapshot (see query-provider).
 */
export const useActiveConnection = () => {
  const trpc = useTRPC();
  const connectionsQuery = useQuery(
    trpc.connections.getDefault.queryOptions(void 0, {
      staleTime: 1000 * 30,
      refetchOnWindowFocus: true,
      refetchOnReconnect: true,
    }),
  );
  return connectionsQuery;
};

export function useRefreshAccountQueries() {
  const trpc = useTRPC();
  const client = useQueryClient();
  return useCallback(async (keepUnified = false) => {
    const list = trpc.connections.list.queryKey();
    const active = trpc.connections.getDefault.queryKey();
    const preserved = [list, active].map((key) => JSON.stringify(key[0]));
    if (keepUnified) preserved.push(JSON.stringify(trpc.mail.listUnifiedInbox.pathKey()[0]));
    const predicate = (q: { queryKey: readonly unknown[] }) =>
      !preserved.includes(JSON.stringify(q.queryKey[0]));

    // Keep the account strip mounted while clearing all mailbox-specific data.
    await client.cancelQueries({ predicate });
    await Promise.all([
      client.resetQueries({ predicate }),
      client.invalidateQueries({ queryKey: active }),
      client.invalidateQueries({ queryKey: list }),
    ]);
  }, [client, trpc]);
}
