// The CalDAV and CardDAV conversation: find the collections of an account and
// bring over what changed. Requests go through the native side, which adds the
// sign-in (src-tauri/src/dav.rs); the page itself has no network access.
import { isTauriRuntime } from '@emayl/contract/link';

export type Kind = 'calendars' | 'contacts';

export interface Trial {
  server: string;
  username: string;
  password: string;
}

export interface DavRequest {
  account: string;
  method: 'PROPFIND' | 'REPORT' | 'GET' | 'PUT' | 'DELETE';
  url: string;
  depth?: 0 | 1;
  ifMatch?: string;
  ifNoneMatch?: string;
  contentType?: string;
  body?: string;
  trial?: Trial;
}

export interface DavReply {
  status: number;
  etag: string | null;
  location: string | null;
  body: string;
}

export interface Item {
  url: string;
  etag: string;
  text: string;
}

export interface Collection {
  url: string;
  account: string;
  kind: Kind;
  name: string;
  color: string | null;
  readOnly: boolean;
  /** Changes whenever anything inside does. */
  tag: string;
  items: Item[];
}

/** `auth`: the server refused the sign-in. `gone`: it has changed or left since. `soon`: Emayler does not serve it yet. */
export class DavError extends Error {
  constructor(readonly code: 'auth' | 'offline' | 'gone' | 'failed' | 'soon') {
    super(code);
    this.name = 'DavError';
  }
}

export type Send = (request: DavRequest) => Promise<DavReply>;

export const send: Send = async (request) => {
  if (!isTauriRuntime()) return (await import('@/lib/mock/dav')).mockDav(request);
  const { invoke } = await import('@tauri-apps/api/core');
  try {
    return await invoke<DavReply>('dav_request', { request });
  } catch {
    throw new DavError('offline');
  }
};

const DAV = 'DAV:';
const SPACES: Record<Kind, string> = { calendars: 'urn:ietf:params:xml:ns:caldav', contacts: 'urn:ietf:params:xml:ns:carddav' };
const OPEN = `<?xml version="1.0" encoding="utf-8"?>`;
const NS = 'xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav" xmlns:card="urn:ietf:params:xml:ns:carddav" xmlns:cs="http://calendarserver.org/ns/" xmlns:ic="http://apple.com/ns/ical/"';
const propfind = (props: string) => `${OPEN}<d:propfind ${NS}><d:prop>${props}</d:prop></d:propfind>`;

function check(reply: DavReply, reading: boolean): DavReply {
  if (reply.status === 401 || (reply.status === 403 && reading)) throw new DavError('auth');
  if (reply.status === 404 || reply.status === 409 || reply.status === 410 || reply.status === 412) throw new DavError('gone');
  if (reply.status < 200 || reply.status >= 300) throw new DavError('failed');
  return reply;
}

interface Row {
  url: string;
  prop: (space: string, name: string) => Element | null;
}

// Every <response>, with the properties the server did find.
export function rows(reply: Pick<DavReply, 'body'>, base: string): Row[] {
  const xml = new DOMParser().parseFromString(reply.body, 'application/xml');
  return [...xml.getElementsByTagNameNS(DAV, 'response')].flatMap((response) => {
    const href = response.getElementsByTagNameNS(DAV, 'href')[0]?.textContent?.trim();
    if (!href) return [];
    const found = [...response.getElementsByTagNameNS(DAV, 'propstat')]
      .filter((p) => / 200( |$)/.test(p.getElementsByTagNameNS(DAV, 'status')[0]?.textContent?.trim() ?? ''));
    return [{
      url: new URL(href, base).href,
      prop: (space: string, name: string) => {
        for (const p of found) {
          const hit = p.getElementsByTagNameNS(space, name)[0];
          if (hit) return hit;
        }
        return null;
      },
    }];
  });
}

/** One account's side of the conversation. */
export function davClient(account: string, kind: Kind, trial?: Trial, transport: Send = send) {
  const space = SPACES[kind];

  // Servers move people to their own host, so redirects are followed here and
  // each new address is checked natively before the password goes along.
  async function ask(request: Omit<DavRequest, 'account' | 'trial'>): Promise<{ reply: DavReply; url: string }> {
    let url = request.url;
    for (let hop = 0; hop < 6; hop++) {
      const reply = await transport({ account, ...(trial ? { trial } : {}), ...request, url });
      if (reply.status < 300 || reply.status > 308 || !reply.location) return { reply: check(reply, request.method === 'PROPFIND' || request.method === 'REPORT'), url };
      url = new URL(reply.location, url).href;
    }
    throw new DavError('failed');
  }

  const find = async (url: string, depth: 0 | 1, props: string) => {
    const got = await ask({ method: 'PROPFIND', url, depth, contentType: 'application/xml; charset=utf-8', body: propfind(props) });
    return rows(got.reply, got.url);
  };
  const inner = (row: Row | undefined, base: string, ns: string, name: string): string | null => {
    const href = row?.prop(ns, name)?.getElementsByTagNameNS(DAV, 'href')[0]?.textContent?.trim();
    return href ? new URL(href, base).href : null;
  };

  /** The address under which this person's calendars or address books live. */
  async function home(server: string): Promise<string> {
    const set = kind === 'calendars' ? 'cal:calendar-home-set' : 'card:addressbook-home-set';
    const setName = set.split(':')[1]!;
    const known = new URL(kind === 'calendars' ? '/.well-known/caldav' : '/.well-known/carddav', server).href;
    const starts = new URL(server).pathname === '/' ? [known, server] : [server, known];
    let problem: unknown = new DavError('failed');
    for (const start of starts) {
      try {
        const row = (await find(start, 0, `<d:current-user-principal/><${set}/>`))[0];
        const direct = inner(row, row?.url ?? start, space, setName);
        if (direct) return direct;
        const principal = inner(row, row?.url ?? start, DAV, 'current-user-principal');
        if (!principal) continue;
        const own = inner((await find(principal, 0, `<${set}/>`))[0], principal, space, setName);
        if (own) return own;
      } catch (error) {
        // A refused sign-in is the answer; anything else, try the next address.
        if (error instanceof DavError && (error.code === 'auth' || error.code === 'offline')) throw error;
        problem = error;
      }
    }
    throw problem;
  }

  async function list(homeUrl: string): Promise<Omit<Collection, 'items'>[]> {
    const found = await find(homeUrl, 1, '<d:resourcetype/><d:displayname/><d:current-user-privilege-set/><cs:getctag/><d:sync-token/><ic:calendar-color/><cal:supported-calendar-component-set/>');
    return found.flatMap((row) => {
      const type = row.prop(DAV, 'resourcetype');
      if (!type?.getElementsByTagNameNS(space, kind === 'calendars' ? 'calendar' : 'addressbook').length) return [];
      const holds = row.prop(SPACES.calendars, 'supported-calendar-component-set');
      // iCloud keeps to-do lists as calendars; those hold no events.
      if (kind === 'calendars' && holds && ![...holds.getElementsByTagNameNS(SPACES.calendars, 'comp')].some((c) => c.getAttribute('name') === 'VEVENT')) return [];
      const may = row.prop(DAV, 'current-user-privilege-set');
      const readOnly = !!may && !['write', 'write-content', 'all'].some((p) => may.getElementsByTagNameNS(DAV, p).length > 0);
      const text = (ns: string, name: string) => row.prop(ns, name)?.textContent?.trim() ?? '';
      const color = /^#[0-9a-f]{6}/i.exec(text('http://apple.com/ns/ical/', 'calendar-color'))?.[0] ?? null;
      return [{
        url: row.url, account, kind, readOnly, color,
        name: text(DAV, 'displayname') || decodeURIComponent(row.url.split('/').filter(Boolean).pop() ?? ''),
        tag: text('http://calendarserver.org/ns/', 'getctag') || text(DAV, 'sync-token'),
      }];
    });
  }

  /** The collection as it is now, asking only for entries that changed. */
  async function pull(next: Omit<Collection, 'items'>, before: Collection | undefined): Promise<Collection> {
    if (before?.tag && before.tag === next.tag) return { ...next, items: before.items };
    const listed = (await find(next.url, 1, '<d:getetag/><d:resourcetype/>'))
      .filter((r) => r.url !== next.url && !r.prop(DAV, 'resourcetype')?.getElementsByTagNameNS(DAV, 'collection').length)
      .map((r) => ({ url: r.url, etag: r.prop(DAV, 'getetag')?.textContent?.trim() ?? '' }));
    const had = new Map((before?.items ?? []).map((i) => [i.url, i]));
    const items = new Map<string, Item>();
    const missing: string[] = [];
    for (const { url, etag } of listed) {
      const old = had.get(url);
      if (old && etag && old.etag === etag) items.set(url, old);
      else missing.push(url);
    }
    const [report, data] = kind === 'calendars' ? ['cal:calendar-multiget', 'cal:calendar-data'] : ['card:addressbook-multiget', 'card:address-data'];
    for (let i = 0; i < missing.length; i += 100) {
      const hrefs = missing.slice(i, i + 100).map((u) => `<d:href>${new URL(u).pathname.replace(/&/g, '&amp;')}</d:href>`).join('');
      const got = await ask({
        method: 'REPORT', url: next.url, depth: 1, contentType: 'application/xml; charset=utf-8',
        body: `${OPEN}<${report} ${NS}><d:prop><d:getetag/><${data}/></d:prop>${hrefs}</${report}>`,
      });
      for (const row of rows(got.reply, got.url)) {
        const text = row.prop(space, data!.split(':')[1]!)?.textContent;
        if (text) items.set(row.url, { url: row.url, etag: row.prop(DAV, 'getetag')?.textContent?.trim() ?? '', text });
      }
    }
    return { ...next, items: [...items.values()] };
  }

  /** Saves one entry. Without `etag` it must be new; with it, unchanged since. */
  async function put(url: string, text: string, etag: string | null): Promise<string> {
    const { reply } = await ask({
      method: 'PUT', url, body: text, contentType: kind === 'calendars' ? 'text/calendar; charset=utf-8' : 'text/vcard; charset=utf-8',
      ...(etag === null ? { ifNoneMatch: '*' } : etag ? { ifMatch: etag } : {}),
    });
    return reply.etag ?? '';
  }

  async function remove(url: string, etag: string): Promise<void> {
    await ask({ method: 'DELETE', url, ...(etag ? { ifMatch: etag } : {}) });
  }

  return { home, list, pull, put, remove };
}
