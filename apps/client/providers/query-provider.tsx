import {
  PersistQueryClientProvider,
  type PersistedClient,
  type Persister,
} from '@tanstack/react-query-persist-client';
import {
  QueryCache,
  QueryClient,
  hashKey,
} from '@tanstack/react-query';
import { createTRPCContext } from '@trpc/tanstack-react-query';
import { createTRPCClient } from '@trpc/client';
// Link-only subpath: the barrel also re-exports the zod schemas and AI
// prompts, which would otherwise land in the root bundle via this provider.
import { getMockTransport, registerMockTransport, tauriLink } from '@emayl/contract/link';
import { trimPersistedClient } from '@/lib/persist-trim';
import { shouldPersistQuery, stripSessionQuery } from '@/lib/query-persist';
import { SESSION_CHANGED_EVENT, SESSION_QUERY_KEY } from '@/lib/local-session';
import { useEffect, useMemo, type PropsWithChildren } from 'react';
import type { AppRouter } from '@emayl/contract';
import { CACHE_BURST_KEY } from '@/lib/constants';
import { get, set, del } from 'idb-keyval';

/**
 * The persist subscriber calls persistClient on *every* query/mutation cache event (each
 * fetch start/success, observer add, ...), and each IDB put structured-clones the whole
 * dehydrated cache on the main thread. Coalesce to at most one write per 5 seconds, done
 * when the main thread is idle, and flush when the page is hidden so nothing is lost on close.
 */
const PERSIST_THROTTLE_MS = 5000;

function createIDBPersister(idbValidKey: IDBValidKey = 'emayl-query-cache') {
  let pending: PersistedClient | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;

  const flush = async () => {
    timer = null;
    const client = pending;
    pending = null;
    if (client) await set(idbValidKey, trimPersistedClient(client));
  };
  const scheduleFlush = () => {
    if (timer) return;
    timer = setTimeout(() => {
      if (typeof requestIdleCallback === 'function') {
        requestIdleCallback(() => void flush(), { timeout: PERSIST_THROTTLE_MS });
      } else void flush();
    }, PERSIST_THROTTLE_MS);
  };

  const flushNow = () => {
    if (!pending) return;
    if (timer) clearTimeout(timer);
    void flush();
  };
  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'hidden') flushNow();
    });
  }
  if (typeof window !== 'undefined') {
    // Cmd-Q/close can skip visibilitychange→hidden; pagehide is the last
    // reliable chance to flush the pending snapshot.
    window.addEventListener('pagehide', flushNow);
  }

  return {
    persistClient: async (client: PersistedClient) => {
      pending = client;
      scheduleFlush();
    },
    restoreClient: async () => {
      const client = await get<PersistedClient>(idbValidKey);
      return client ? stripSessionQuery(client) : undefined;
    },
    removeClient: async () => {
      pending = null;
      if (timer) clearTimeout(timer);
      timer = null;
      await del(idbValidKey);
    },
  } satisfies Persister;
}

/**
 * In-memory lifetime of unused queries. Long enough that revisiting a thread within a
 * session is instant (mail.get has a 1h staleTime and is kept fresh by socket/focus
 * invalidation in mail-cache-sync); bounded so memory doesn't grow without limit.
 */
const IN_MEMORY_GC_TIME = 1000 * 60 * 30;

/**
 * How long the IndexedDB snapshot is trusted on reload. Restored data keeps its
 * original dataUpdatedAt, so anything past its staleTime refetches on mount in the
 * background while the restored rows stay on screen; 5 minutes keeps a quick
 * relaunch instant without trusting a stale day-old snapshot.
 */
const PERSISTED_MAX_AGE = 1000 * 60 * 5;

export const makeQueryClient = (connectionId: string | null) =>
  new QueryClient({
    queryCache: new QueryCache({
      onError: (err, { meta }) => {
        if (meta && meta.noGlobalError === true) return;
        if (meta && typeof meta.customError === 'string') console.error(meta.customError);
        else if (
          err.message === 'Required scopes missing' ||
          err.message.includes('Invalid connection')
        ) {
          console.warn('[emayl] query error (no auto sign-out in local client):', err.message);
          if (typeof window !== 'undefined') {
            window.dispatchEvent(
              new CustomEvent('emayl:query-error', { detail: { message: err.message } }),
            );
          }
        } else console.error(err.message || 'Something went wrong');
      },
    }),
    defaultOptions: {
      queries: {
        retry: false,
        staleTime: 1000 * 60, // 1 minute; per-hook overrides where freshness matters
        refetchOnWindowFocus: false,
        queryKeyHashFn: (queryKey) => hashKey([{ connectionId }, ...queryKey]),
        gcTime: IN_MEMORY_GC_TIME,
      },
      mutations: {
        onError: (err) => console.error(err.message),
      },
    },
  });

const browserQueryClient = {
  queryClient: null,
  activeConnectionId: null,
} as {
  queryClient: QueryClient | null;
  activeConnectionId: string | null;
};

const getQueryClient = (connectionId: string | null) => {
  if (typeof window === 'undefined') {
    return makeQueryClient(connectionId);
  } else {
    if (!browserQueryClient.queryClient || browserQueryClient.activeConnectionId !== connectionId) {
      browserQueryClient.queryClient = makeQueryClient(connectionId);
      browserQueryClient.activeConnectionId = connectionId;
    }
    return browserQueryClient.queryClient;
  }
};

// Browser/dev mock mode only: packaged Tauri builds never import the mock
// server chunk. Registration is still race-free because the lightweight shim
// registered synchronously below awaits the chunk before forwarding a call.
const isTauriWindow =
  typeof window !== 'undefined' &&
  ('__TAURI_INTERNALS__' in window || '__TAURI__' in window);

if (typeof window !== 'undefined' && !isTauriWindow) {
  const mockServerReady = import('@/lib/mock-mail-server').then(
    ({ registerMockMailServer }) => {
      registerMockMailServer();
    },
  );
  void mockServerReady.catch((error) => {
    console.error('[emayl] failed to load mock mail server:', error);
  });
  registerMockTransport(async (path, input) => {
    await mockServerReady;
    const transport = getMockTransport();
    if (!transport) throw new Error('Mock transport failed to register');
    return transport(path, input);
  });
}

export const { TRPCProvider, useTRPC, useTRPCClient } = createTRPCContext<AppRouter>();

export const trpcClient = createTRPCClient<AppRouter>({
  links: [
    // loggerLink({ enabled: () => true }),
    tauriLink(),
  ],
});

export function QueryProvider({
  children,
  connectionId,
}: PropsWithChildren<{ connectionId: string | null }>) {
  const persister = useMemo(
    () => createIDBPersister(`emayl-query-cache-${connectionId ?? 'default'}`),
    [connectionId],
  );
  const queryClient = useMemo(() => getQueryClient(connectionId), [connectionId]);

  // Profile creation / sign-out / another tab changing the profile must never
  // leave a cached null session in place: invalidate immediately, even when
  // no useSession() observer is currently mounted.
  useEffect(() => {
    const invalidate = () => {
      void queryClient.invalidateQueries({ queryKey: SESSION_QUERY_KEY });
    };
    if (typeof window === 'undefined') return undefined;
    window.addEventListener(SESSION_CHANGED_EVENT, invalidate);
    window.addEventListener('storage', invalidate);
    return () => {
      window.removeEventListener(SESSION_CHANGED_EVENT, invalidate);
      window.removeEventListener('storage', invalidate);
    };
  }, [queryClient]);

  return (
    <PersistQueryClientProvider
      client={queryClient}
      persistOptions={{
        persister,
        buster: CACHE_BURST_KEY,
        maxAge: PERSISTED_MAX_AGE,
        dehydrateOptions: { shouldDehydrateQuery: shouldPersistQuery },
      }}
    >
      <TRPCProvider trpcClient={trpcClient} queryClient={queryClient}>
        {children}
      </TRPCProvider>
    </PersistQueryClientProvider>
  );
}
