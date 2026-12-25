// Local session for the OpenMayl desktop client: replaces better-auth with a
// profile stored in localStorage ('emayl.profile'). Exports an
// authClient-compatible surface so existing call sites keep compiling.
import { type QueryClient, useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback, useEffect } from 'react';
import { clear as clearIdb } from 'idb-keyval';

export interface LocalProfile {
  name: string;
  email: string;
}

export interface SessionUser {
  id: string;
  name: string;
  email: string;
  image?: string | null;
  phoneNumber?: string | null;
  phoneNumberVerified?: boolean;
}

export interface Session {
  user: SessionUser;
  session: {
    id: string;
    userId: string;
    expiresAt: string;
    createdAt: string;
    updatedAt: string;
  };
  token?: string;
}

export const LOCAL_PROFILE_KEY = 'emayl.profile';
export const SESSION_CHANGED_EVENT = 'emayl:session-changed';

export const SESSION_QUERY_KEY = ['emayl', 'session'] as const;

function readProfile(): LocalProfile | null {
  try {
    const raw = typeof localStorage !== 'undefined' ? localStorage.getItem(LOCAL_PROFILE_KEY) : null;
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<LocalProfile>;
    if (typeof parsed.name !== 'string' || typeof parsed.email !== 'string') return null;
    return { name: parsed.name, email: parsed.email };
  } catch {
    return null;
  }
}

function toSession(profile: LocalProfile): Session {
  const now = new Date().toISOString();
  return {
    user: {
      id: 'local-user',
      name: profile.name,
      email: profile.email,
      image: null,
      phoneNumber: null,
      phoneNumberVerified: false,
    },
    session: {
      id: 'local-session',
      userId: 'local-user',
      expiresAt: new Date(Date.now() + 1000 * 60 * 60 * 24 * 365).toISOString(),
      createdAt: now,
      updatedAt: now,
    },
  };
}

export async function getSession(): Promise<Session | null> {
  const profile = readProfile();
  return profile ? toSession(profile) : null;
}

export async function createProfile(input?: Partial<LocalProfile>): Promise<Session> {
  const existing = readProfile();
  const profile: LocalProfile = {
    name: input?.name?.trim() || existing?.name || 'Local User',
    email: input?.email?.trim() || existing?.email || 'local@emayl.local',
  };
  try {
    localStorage.setItem(LOCAL_PROFILE_KEY, JSON.stringify(profile));
  } catch {
    // storage unavailable (tests/native) — session still returns in-memory below via storage read fallback
  }
  if (typeof window !== 'undefined') window.dispatchEvent(new Event(SESSION_CHANGED_EVENT));
  return toSession(profile);
}

export async function ensureLocalProfile(client: QueryClient): Promise<Session> {
  if (!readProfile()) await createProfile();
  // An inactive query retains its old null value even after invalidation.
  // Publish the saved profile before the inbox checks its first render.
  await client.cancelQueries({ queryKey: SESSION_QUERY_KEY, exact: true });
  const session = await getSession();
  if (!session) throw new Error('Could not save the local profile.');
  client.setQueryData(SESSION_QUERY_KEY, session);
  return session;
}

export async function signOut(options?: { fetchOptions?: { onSuccess?: () => void } }): Promise<{ error: null }> {
  try {
    localStorage.removeItem(LOCAL_PROFILE_KEY);
  } catch {
    // ignore
  }
  try {
    await clearIdb();
  } catch {
    // ignore — IndexedDB may be unavailable
  }
  if (typeof window !== 'undefined') window.dispatchEvent(new Event(SESSION_CHANGED_EVENT));
  options?.fetchOptions?.onSuccess?.();
  return { error: null };
}

const notAvailable = (message: string) => ({ data: null, error: { message, code: 'NOT_AVAILABLE' } });

export const signIn = {
  social: async (_params?: Record<string, unknown>) =>
    notAvailable('Social sign-in is not available in the local client. Connect an email account instead.'),
  email: async (params?: { name?: string; email?: string; password?: string }) => {
    const session = await createProfile({ name: params?.name, email: params?.email });
    return { data: { user: session.user, session: session.session }, error: null };
  },
};

export const signUp = {
  email: async (params?: { name?: string; email?: string; password?: string }) => {
    const session = await createProfile({ name: params?.name, email: params?.email });
    return { data: { user: session.user, session: session.session }, error: null };
  },
};

export function useSession() {
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: SESSION_QUERY_KEY,
    queryFn: () => getSession(),
    staleTime: Infinity,
    gcTime: Infinity,
  });

  const refetch = useCallback(async () => {
    return queryClient.fetchQuery({
      queryKey: SESSION_QUERY_KEY,
      queryFn: () => getSession(),
      staleTime: 0,
    });
  }, [queryClient]);

  useEffect(() => {
    const onChanged = () => {
      void queryClient.invalidateQueries({ queryKey: SESSION_QUERY_KEY });
    };
    if (typeof window !== 'undefined') {
      window.addEventListener(SESSION_CHANGED_EVENT, onChanged);
      window.addEventListener('storage', onChanged);
      return () => {
        window.removeEventListener(SESSION_CHANGED_EVENT, onChanged);
        window.removeEventListener('storage', onChanged);
      };
    }
    return undefined;
  }, [queryClient]);

  return {
    data: query.data ?? null,
    isPending: query.isPending,
    isLoading: query.isLoading,
    error: query.error,
    refetch,
    status: query.data ? ('authenticated' as const) : ('unauthenticated' as const),
  };
}

async function authGetSession() {
  return { data: await getSession(), error: null };
}

export const authClient = {
  getSession: authGetSession,
  signIn,
  signUp,
  signOut,
  useSession,
  linkSocial: async (_params?: Record<string, unknown>) =>
    notAvailable('Linking a social account is not available in the local client. Connect an email account instead.'),
  updateUser: async (_params?: Record<string, unknown>) => notAvailable('Updating the local profile is not available.'),
  phoneNumber: {
    sendOtp: async (_params?: Record<string, unknown>) => notAvailable('Phone sign-in is not available in the local client.'),
    verify: async (_params?: Record<string, unknown>) => notAvailable('Phone sign-in is not available in the local client.'),
  },
  $fetch: async () => notAvailable('Remote requests are not available in the local client.'),
};

export const recoveryAuthClient = authClient;

export const $fetch = authClient.$fetch;