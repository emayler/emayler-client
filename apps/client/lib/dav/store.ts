// Calendars and contacts of every account, kept whole on this Mac: pages read
// from here and open at once, offline too. A sync brings over what changed.
import { isTauriRuntime } from '@emayl/contract/link';
import { useSyncExternalStore } from 'react';
import { get, set } from 'idb-keyval';
import { davClient, DavError, type Collection, type Item, type Kind, type Trial } from './client';

export interface Server {
  account: string;
  email: string;
  calendars: string | null;
  contacts: string | null;
  custom: boolean;
  emayler: boolean;
}

export type Problem = DavError['code'];

interface State {
  ready: boolean;
  syncing: boolean;
  servers: Server[];
  collections: Collection[];
  /** By `account kind`: why that part is not up to date. */
  problems: Record<string, Problem>;
}

const KEY = 'dav.v1';
let state: State = { ready: false, syncing: false, servers: [], collections: [], problems: {} };
const homes = new Map<string, string>();
const listeners = new Set<() => void>();
let writes = 0;
let running: Promise<void> | null = null;
let again = false;

function update(next: Partial<State>) {
  state = { ...state, ...next };
  listeners.forEach((l) => l());
}

export const davState = (): State => state;
export const useDav = (): State =>
  useSyncExternalStore((l) => { listeners.add(l); return () => listeners.delete(l); }, davState, davState);

const save = () => set(KEY, state.collections).catch(() => undefined);

async function load() {
  if (state.ready) return;
  const kept = await get<Collection[]>(KEY).catch(() => undefined);
  if (!state.ready) update({ ready: true, collections: Array.isArray(kept) ? kept : [] });
}

export async function call<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  if (!isTauriRuntime()) return (await import('@/lib/mock/dav')).mockCommand(command, args) as T;
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<T>(command, args);
}

/** What this kind of collection holds now, for one account. */
async function pullAll(server: Server, kind: Kind, trial?: Trial): Promise<Collection[]> {
  const start = trial?.server ?? server[kind];
  if (!start) return [];
  const client = davClient(server.account, kind, trial);
  const key = `${server.account} ${kind} ${start}`;
  const home = homes.get(key) ?? (await client.home(start));
  const listed = await client.list(home);
  homes.set(key, home);
  const out: Collection[] = [];
  for (const next of listed) out.push(await client.pull(next, state.collections.find((c) => c.url === next.url && c.account === next.account)));
  return out;
}

async function syncOnce() {
  let servers: Server[];
  try {
    servers = await call<Server[]>('dav_servers');
  } catch {
    // Only the main window may sync; the others read what it saved.
    return;
  }
  const known = new Set(servers.map((s) => s.account));
  const kept = state.collections.filter((c) => known.has(c.account));
  update({ servers, syncing: true, ...(kept.length === state.collections.length ? {} : { collections: kept }) });
  await Promise.all(servers.flatMap((server) => (['calendars', 'contacts'] as const).map(async (kind) => {
    const mine = (c: Collection) => c.account === server.account && c.kind === kind;
    const before = writes;
    try {
      const fresh = await pullAll(server, kind);
      // Something was saved meanwhile, so this copy may miss it: ask again.
      if (before !== writes) again = true;
      else update({ collections: [...state.collections.filter((c) => !mine(c)), ...fresh] });
      const { [`${server.account} ${kind}`]: _solved, ...rest } = state.problems;
      update({ problems: rest });
    } catch (error) {
      let code = error instanceof DavError ? error.code : 'failed';
      if (code === 'offline' && server.emayler && !(await call<boolean>('emayler_offers', { scope: 'mail:dav' }).catch(() => true))) code = 'soon';
      if (code === 'gone') homes.clear();
      update({ problems: { ...state.problems, [`${server.account} ${kind}`]: code } });
    }
  })));
  update({ syncing: false });
  await save();
}

/** Brings everything up to date. Calls while one runs share a second round. */
export function syncDav(): Promise<void> {
  if (running) {
    again = true;
    return running;
  }
  running = (async () => {
    await load();
    do {
      again = false;
      await syncOnce();
    } while (again);
  })().finally(() => { running = null; });
  return running;
}

/** Tries a typed-in server, and keeps it only when it answers. */
export async function connectServer(server: Server, trial: Trial): Promise<void> {
  const tries = await Promise.allSettled((['calendars', 'contacts'] as const).map((kind) => pullAll(server, kind, trial)));
  const refused = tries.find((t) => t.status === 'rejected' && t.reason instanceof DavError && t.reason.code === 'auth');
  if (refused || !tries.some((t) => t.status === 'fulfilled' && t.value.length > 0)) {
    const first = refused ?? tries.find((t) => t.status === 'rejected');
    throw first?.status === 'rejected' ? first.reason : new DavError('failed');
  }
  await call('dav_connect', { account: server.account, trial });
  homes.clear();
  await syncDav();
}

export async function disconnectServer(account: string): Promise<void> {
  await call('dav_disconnect', { account });
  homes.clear();
  update({ collections: state.collections.filter((c) => c.account !== account) });
  await syncDav();
}

function replace(url: string, items: (items: Item[]) => Item[]) {
  writes++;
  update({ collections: state.collections.map((c) => (c.url === url ? { ...c, tag: '', items: items(c.items) } : c)) });
  void save();
  void syncDav();
}

/** Saves one entry, new when `item` is null. The screen shows it at once. */
export async function putItem(collection: Collection, item: Item | null, uid: string, text: string): Promise<void> {
  const url = item?.url ?? `${collection.url}${encodeURIComponent(uid)}.${collection.kind === 'calendars' ? 'ics' : 'vcf'}`;
  try {
    const etag = await davClient(collection.account, collection.kind).put(url, text, item ? item.etag : null);
    replace(collection.url, (items) => [...items.filter((i) => i.url !== url), { url, etag, text }]);
  } catch (error) {
    if (error instanceof DavError && error.code === 'gone') void syncDav();
    throw error;
  }
}

/** Adds many new entries. The server is asked for the result once, at the end. */
export async function addItems(collection: Collection, entries: { uid: string; text: string }[]): Promise<{ added: number; refused: number }> {
  const client = davClient(collection.account, collection.kind);
  const saved: Item[] = [];
  const queue = [...entries];
  let refused = 0;
  let stopped: unknown;
  const work = async () => {
    for (let entry = queue.shift(); entry && !stopped; entry = queue.shift()) {
      // Some servers refuse unusual characters in a file name.
      const name = /^[\w.@-]{1,100}$/.test(entry.uid) ? entry.uid : crypto.randomUUID();
      const url = `${collection.url}${encodeURIComponent(name)}.${collection.kind === 'calendars' ? 'ics' : 'vcf'}`;
      try {
        saved.push({ url, etag: await client.put(url, entry.text, null), text: entry.text });
      } catch (error) {
        // One entry the server will not take does not stop the rest.
        if (error instanceof DavError && (error.code === 'failed' || error.code === 'gone')) refused++;
        else stopped = error;
      }
    }
  };
  await Promise.all(Array.from({ length: 4 }, work));
  if (saved.length) replace(collection.url, (items) => [...items, ...saved]);
  if (stopped) throw stopped;
  if (refused && !saved.length) throw new DavError('failed');
  return { added: saved.length, refused };
}

export async function removeItem(collection: Collection, item: Item): Promise<void> {
  try {
    await davClient(collection.account, collection.kind).remove(item.url, item.etag);
  } catch (error) {
    if (error instanceof DavError && error.code === 'gone') void syncDav();
    throw error;
  }
  replace(collection.url, (items) => items.filter((i) => i.url !== item.url));
}

/** For tests. */
export const resetDav = (next: Partial<State> = {}) => update({ ready: true, syncing: false, servers: [], collections: [], problems: {}, ...next });
