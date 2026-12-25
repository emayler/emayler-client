// Files next to the mail: Dryve for Emayler accounts, and any WebDAV server
// someone connects (Nextcloud, ownCloud, a home server). Requests go through
// the native side, which adds the sign-in (src-tauri/src/files.rs).
import { isTauriRuntime } from '@emayl/contract/link';
import { useQuery, type QueryClient, type UseQueryOptions } from '@tanstack/react-query';
import { rows } from '@/lib/dav/client';
import { call, type Server } from '@/lib/dav/store';

/** One place files are kept. */
export interface Drive {
  key: string;
  kind: 'dryve' | 'webdav';
  /** Whose Dryve, or which server. */
  name: string;
  /** The mail account whose sign-in opens this Dryve. */
  account: string;
  /** The folder a WebDAV server starts from. */
  root: string;
  /** Can hand out links that open a file for anyone. */
  links: boolean;
  /** Dryve needs one approval in the browser first. */
  approve: boolean;
}

export interface Entry {
  /** Dryve's own id, or the address on a WebDAV server. */
  id: string;
  name: string;
  folder: boolean;
  bytes: number;
  at: string | null;
  /** Someone else's file can be opened and saved, not changed. */
  mine: boolean;
}

/** Where someone is. `null` is the top; `SHARED` holds what others gave access to. */
export type Folder = string | null;
export const SHARED = 'shared';

export class FilesError extends Error {
  constructor(readonly code: string) {
    super(code);
    this.name = 'FilesError';
  }
}

interface Listing {
  owner: string;
  can_create_links: boolean;
  folders: { id: string; name: string; parent_id: string | null; updated_at: string; trashed: boolean }[];
  files: { id: string; name: string; bytes: number; updated_at: string; folder_id: string | null; mine: boolean; trashed: boolean; scan: string }[];
}

async function ask<T>(command: string, args: Record<string, unknown>): Promise<T> {
  try {
    if (!isTauriRuntime()) return (await (await import('@/lib/mock/files')).mockFiles(command, args)) as T;
    return await call<T>(command, args);
  } catch (error) {
    throw error instanceof FilesError ? error : new FilesError(typeof error === 'string' ? error : 'failed');
  }
}
async function sendBytes(command: string, headers: Record<string, string>, bytes = new Uint8Array()): Promise<number> {
  try {
    if (!isTauriRuntime()) return (await (await import('@/lib/mock/files')).mockBytes(command, headers, bytes)) as number;
    const { invoke } = await import('@tauri-apps/api/core');
    return await invoke<number>(command, bytes, { headers });
  } catch (error) {
    throw new FilesError(typeof error === 'string' ? error : 'failed');
  }
}

const dryve = <T>(drive: Pick<Drive, 'account'>, method: string, path: string, body?: unknown) =>
  ask<T>('dryve', { account: drive.account, method, path, body: body ?? null });

// ---------------------------------------------------------------- Drives

interface FileServer { id: string; url: string; username: string }

/** Everything connected here. Two mailboxes of one person share one Dryve. */
async function findDrives(queries: QueryClient): Promise<Drive[]> {
  // Refused outside the main window, so nothing is offered there.
  const [accounts, servers] = await Promise.all([
    ask<Server[]>('dav_servers', {}), ask<FileServer[]>('webdav_servers', {}),
  ]).catch(() => [[], []] as [Server[], FileServer[]]);
  const emayler = accounts.filter((a) => a.emayler);
  const offered = emayler.length > 0 && (await ask<boolean>('emayler_offers', { scope: 'mail:dryve' }).catch(() => true));
  const seen = new Set<string>();
  const found = await Promise.all((offered ? emayler : []).map(async ({ account, email }): Promise<Drive | null> => {
    const base = { kind: 'dryve' as const, name: email, account, root: '' };
    try {
      const listing = await dryve<Listing>({ account }, 'GET', 'dryve');
      if (seen.has(listing.owner)) return null;
      seen.add(listing.owner);
      const drive = { ...base, key: `dryve:${listing.owner}`, links: listing.can_create_links, approve: false };
      queries.setQueryData(['files', drive.key], listing);
      return drive;
    } catch (error) {
      const code = error instanceof FilesError ? error.code : 'failed';
      return { ...base, key: `dryve:${account}`, links: false, approve: code === 'approve' };
    }
  }));
  const own = found.filter((d) => d !== null);
  return [
    ...own.filter((d) => !d.approve), ...own.filter((d) => d.approve),
    ...servers.map((s): Drive => ({ key: `webdav:${s.id}`, kind: 'webdav', name: new URL(s.url).host, account: s.id, root: s.url, links: false, approve: false })),
  ];
}

export function useDrives() {
  return useQuery({ queryKey: ['files', 'drives'], queryFn: ({ client }) => findDrives(client), staleTime: 5 * 60_000 });
}

// ---------------------------------------------------------------- Looking

const byName = (a: Entry, b: Entry) => Number(b.folder) - Number(a.folder) || a.name.localeCompare(b.name, undefined, { numeric: true });

const matches = (name: string, find: string) => name.toLowerCase().includes(find.toLowerCase());

/** One folder, or with `find` everything by that name wherever it is. */
export function dryveEntries({ files, folders }: Listing, folder: Folder, sharedName: string, find = ''): Entry[] {
  const live = files.filter((f) => !f.trashed && f.scan !== 'blocked');
  const known = new Set(folders.filter((f) => !f.trashed).map((f) => f.id));
  const theirs = live.filter((f) => !f.mine);
  const file = (f: Listing['files'][number]): Entry => ({ id: f.id, name: f.name, folder: false, bytes: f.bytes, at: f.updated_at, mine: f.mine });
  const dir = (f: Listing['folders'][number]): Entry => ({ id: f.id, name: f.name, folder: true, bytes: 0, at: f.updated_at, mine: true });
  if (find) return [...folders.filter((f) => !f.trashed).map(dir), ...live.map(file)].filter((e) => matches(e.name, find)).sort(byName);
  if (folder === SHARED) return theirs.map(file).sort(byName);
  // Something whose folder is gone is still found at the top.
  const place = (parent: string | null) => (parent && known.has(parent) ? parent : null);
  return [
    ...(folder === null && theirs.length ? [{ id: SHARED, name: sharedName, folder: true, bytes: 0, at: null, mine: false }] : []),
    ...[
      ...folders.filter((f) => !f.trashed && place(f.parent_id) === folder).map(dir),
      ...live.filter((f) => f.mine && place(f.folder_id) === folder).map(file),
    ].sort(byName),
  ];
}

interface DavReply { status: number; location: string | null; body: string }
interface Trial { url: string; username: string; password: string }

function refused(status: number): void {
  if (status >= 200 && status < 300) return;
  if (status === 401 || status === 403) throw new FilesError('auth');
  if (status === 404 || status === 409) throw new FilesError('not_found');
  if (status === 405 || status === 412) throw new FilesError('name_taken');
  if (status === 507 || status === 413) throw new FilesError('storage_full');
  throw new FilesError('failed');
}

const plain = (text: string) => {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
};
const folderUrl = (url: string) => (url.endsWith('/') ? url : `${url}/`);

export function davEntries(body: string, url: string): Entry[] {
  const here = plain(new URL(folderUrl(url)).pathname);
  return rows({ body }, url).flatMap((row): Entry[] => {
    // A server behind a proxy can name itself wrongly; only the path counts.
    const path = new URL(row.url).pathname;
    const decoded = plain(path);
    if (folderUrl(decoded) === here) return [];
    const folder = !!row.prop('DAV:', 'resourcetype')?.getElementsByTagNameNS('DAV:', 'collection').length;
    const name = decoded.split('/').filter(Boolean).pop() ?? '';
    // Hidden files stay hidden, as they do in the Finder.
    if (!name || name.startsWith('.')) return [];
    const at = Date.parse(row.prop('DAV:', 'getlastmodified')?.textContent ?? '');
    return [{
      id: new URL(folder ? folderUrl(path) : path, url).href, name, folder, mine: true,
      bytes: Number(row.prop('DAV:', 'getcontentlength')?.textContent) || 0, at: Number.isNaN(at) ? null : new Date(at).toISOString(),
    }];
  }).sort(byName);
}

async function look(server: string, start: string, trial?: Trial): Promise<{ url: string; entries: Entry[] }> {
  let url = folderUrl(start);
  for (let hop = 0; hop < 5; hop++) {
    const reply = await ask<DavReply>('webdav_request', { request: { server, method: 'PROPFIND', url, ...(trial ? { trial } : {}) } });
    if (reply.status >= 300 && reply.status < 400 && reply.location) {
      url = folderUrl(new URL(reply.location, url).href);
      continue;
    }
    refused(reply.status);
    // A web page can answer 200 too; only a listing says 207.
    if (reply.status !== 207) break;
    return { url, entries: davEntries(reply.body, url) };
  }
  throw new FilesError('failed');
}

export function folderQuery(drive: Drive, folder: Folder, sharedName: string, find = ''): UseQueryOptions<unknown, Error, Entry[]> {
  return drive.kind === 'dryve'
    ? {
        queryKey: ['files', drive.key], queryFn: (): Promise<unknown> => dryve<Listing>(drive, 'GET', 'dryve'), staleTime: 15_000, retry: false,
        select: (listing) => dryveEntries(listing as Listing, folder, sharedName, find),
      }
    : {
        queryKey: ['files', drive.key, folder], queryFn: async (): Promise<unknown> => (await look(drive.account, folder ?? drive.root)).entries, staleTime: 15_000, retry: false,
        // A WebDAV server has no search of its own, so this looks in the open folder.
        select: (entries) => (entries as Entry[]).filter((e) => matches(e.name, find)),
      };
}
export const refreshDrive = (queries: QueryClient, drive: Drive) => queries.invalidateQueries({ queryKey: ['files', drive.key] });

// ---------------------------------------------------------------- Connecting

/** Tries a typed-in address, and keeps it only when it lists files. */
export async function connectFiles(typed: string, username: string, password: string): Promise<string> {
  const start = folderUrl(typed.trim().includes('://') ? typed.trim() : `https://${typed.trim()}`);
  if (!URL.canParse(start) || !start.startsWith('https://')) throw new FilesError('bad_address');
  // Nextcloud and ownCloud keep files under this path, which nobody knows by heart.
  const tries = start.includes('/remote.php/') ? [start] : [start, `${start}remote.php/webdav/`];
  let problem = new FilesError('failed');
  for (const url of tries) {
    try {
      const found = await look('', url, { url, username, password });
      return await ask<string>('webdav_connect', { trial: { url: found.url, username, password } });
    } catch (error) {
      if (!(error instanceof FilesError) || error.code === 'offline') throw error;
      if (problem.code !== 'auth') problem = error;
    }
  }
  throw problem;
}
export const disconnectFiles = (drive: Drive) => ask<null>('webdav_disconnect', { id: drive.account });

// ---------------------------------------------------------------- Changing

const source = (drive: Drive, entry: Entry) =>
  drive.kind === 'dryve' ? { kind: 'dryve', account: drive.account, id: entry.id } : { kind: 'webdav', server: drive.account, url: entry.id };
const change = async (drive: Drive, method: string, url: string, to?: string) =>
  refused((await ask<DavReply>('webdav_request', { request: { server: drive.account, method, url, to } })).status);
const inside = (drive: Drive, folder: Folder, name: string) => folderUrl(folder ?? drive.root) + encodeURIComponent(name);
const path = (entry: Entry) => `${entry.folder ? 'file-folders' : 'files'}/${entry.id}`;

export function goodName(name: string): string {
  const clean = name.trim();
  // eslint-disable-next-line no-control-regex
  if (!clean || clean.length > 120 || clean === '.' || clean === '..' || /[\u0000-\u001f\u007f/\\]/.test(clean)) throw new FilesError('bad_name');
  return clean;
}

export async function makeFolder(drive: Drive, parent: Folder, typed: string): Promise<void> {
  const name = goodName(typed);
  if (drive.kind === 'dryve') await dryve(drive, 'POST', 'file-folders', { name, parent_id: parent });
  else await change(drive, 'MKCOL', `${inside(drive, parent, name)}/`);
}

export async function renameEntry(drive: Drive, entry: Entry, typed: string): Promise<void> {
  const name = goodName(typed);
  if (drive.kind === 'dryve') await dryve(drive, 'PATCH', path(entry), { name });
  else await change(drive, 'MOVE', entry.id, new URL(encodeURIComponent(name) + (entry.folder ? '/' : ''), entry.folder ? new URL('..', entry.id) : entry.id).href);
}

export async function moveEntry(drive: Drive, entry: Entry, to: Folder): Promise<void> {
  if (drive.kind === 'dryve') await dryve(drive, 'PATCH', path(entry), entry.folder ? { parent_id: to } : { folder_id: to });
  else await change(drive, 'MOVE', entry.id, inside(drive, to, entry.name) + (entry.folder ? '/' : ''));
}

/** Dryve keeps it in Trash for 30 days; a WebDAV server decides for itself. */
export async function removeEntry(drive: Drive, entry: Entry): Promise<void> {
  if (drive.kind === 'dryve') await dryve(drive, 'POST', `${path(entry)}/trash`);
  else await change(drive, 'DELETE', entry.id);
}
export const restoreEntry = (drive: Drive, entry: Entry) => dryve<null>(drive, 'POST', `${path(entry)}/restore`);

export const linkTo = (drive: Drive, id: string) => dryve<{ url: string; expires_at: string }>(drive, 'POST', `files/${id}/share`);

export async function openEntry(drive: Drive, entry: Entry): Promise<File> {
  const bytes = await ask<ArrayBuffer>('files_open', { source: source(drive, entry) });
  return new File([bytes], entry.name, { type: typeOf(entry.name) });
}

/** Saves to Downloads and answers with the name it got there. */
export async function saveEntry(drive: Drive, entry: Entry, onProgress: (loaded: number) => void): Promise<string> {
  if (!isTauriRuntime()) return ask<string>('files_save', { name: entry.name });
  const { Channel } = await import('@tauri-apps/api/core');
  const progress = new Channel<number>();
  progress.onmessage = onProgress;
  return ask<string>('files_save', { source: source(drive, entry), name: entry.name, progress });
}

const TYPES: Record<string, string> = { png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', pdf: 'application/pdf', txt: 'text/plain', csv: 'text/csv', zip: 'application/zip' };
export const typeOf = (name: string) => TYPES[name.split('.').pop()!.toLowerCase()] ?? 'application/octet-stream';

// ---------------------------------------------------------------- Sending

const PIECE = 4 * 1024 * 1024;
const bytesOf = async (part: Blob) => new Uint8Array(await part.arrayBuffer());

/** The same name with a number, when the folder already has one. */
export function freeName(name: string, taken: ReadonlySet<string>): string {
  if (!taken.has(name.toLowerCase())) return name;
  const dot = name.lastIndexOf('.') > 0 ? name.lastIndexOf('.') : name.length;
  for (let n = 2; ; n++) {
    const next = `${name.slice(0, dot)} ${n}${name.slice(dot)}`;
    if (!taken.has(next.toLowerCase())) return next;
  }
}

/** Uploads one file and answers with its id. */
export async function uploadFile(drive: Drive, folder: Folder, file: File, onProgress: (loaded: number) => void, signal: AbortSignal): Promise<string> {
  const stopped = () => { if (signal.aborted) throw new FilesError('stopped'); };
  if (file.size === 0 && drive.kind === 'dryve') throw new FilesError('file_empty');
  if (drive.kind === 'dryve') {
    const up = await dryve<{ file_id: string; part_bytes: number; parts: number }>(drive, 'POST', 'files/uploads', {
      name: file.name, bytes: file.size, content_type: file.type || undefined, folder_id: folder,
    });
    try {
      for (let part = 1; part <= up.parts; part++) {
        const bytes = await bytesOf(file.slice((part - 1) * up.part_bytes, part * up.part_bytes));
        await patiently(() => { stopped(); return sendBytes('dryve_part', { account: drive.account, file: up.file_id, part: String(part) }, bytes); });
        onProgress(Math.min(file.size, part * up.part_bytes));
      }
      await patiently(() => { stopped(); return dryve(drive, 'POST', `files/uploads/${up.file_id}/finish`); });
      return up.file_id;
    } catch (error) {
      // Frees the space now; the server does it by itself within two days.
      void dryve(drive, 'DELETE', `files/uploads/${up.file_id}`).catch(() => undefined);
      throw error;
    }
  }
  const taken = new Set((await look(drive.account, folder ?? drive.root)).entries.map((e) => e.name.toLowerCase()));
  const url = inside(drive, folder, freeName(file.name, taken));
  const upload = crypto.randomUUID();
  await sendBytes('webdav_put', { step: 'start', upload, server: drive.account, url, size: String(file.size) });
  try {
    for (let at = 0; at < file.size; at += PIECE) {
      stopped();
      await sendBytes('webdav_put', { step: 'piece', upload }, await bytesOf(file.slice(at, at + PIECE)));
      onProgress(Math.min(file.size, at + PIECE));
    }
    stopped();
    refused(await sendBytes('webdav_put', { step: 'end', upload }));
    return url;
  } catch (error) {
    void sendBytes('webdav_put', { step: 'stop', upload }).catch(() => undefined);
    throw error;
  }
}

// A lost connection or a busy server is waited out for about a minute.
async function patiently<T>(run: () => Promise<T>): Promise<T> {
  for (let tries = 0; ; tries++) {
    try {
      return await run();
    } catch (error) {
      const passing = error instanceof FilesError && ['offline', 'busy', 'upload_not_ready', 'scan_unavailable'].includes(error.code);
      if (!passing || tries >= 5) throw error;
      await new Promise((resolve) => setTimeout(resolve, 1000 * 2 ** tries));
    }
  }
}
