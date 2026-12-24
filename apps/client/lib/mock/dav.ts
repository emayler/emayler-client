// Browser-only stand-in for the native side of calendar and contacts sync: a
// tiny server that speaks enough CalDAV and CardDAV for the real client code.
import type { DavReply, DavRequest } from '@/lib/dav/client';

const ACCOUNT = 'conn-personal';
const HOST = 'https://dav.emayler.com';
const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;');
const files = new Map<string, { text: string; etag: string }>();
const folders: { path: string; kind: 'calendar' | 'addressbook'; name: string; color?: string; readOnly?: boolean }[] = [
  { path: '/me/calendars/work/', kind: 'calendar', name: 'Studio', color: '#7EA0C9FF' },
  { path: '/me/calendars/personal/', kind: 'calendar', name: 'Personal', color: '#CF9A6FFF' },
  { path: '/me/calendars/holidays/', kind: 'calendar', name: 'Holidays', color: '#679D8FFF', readOnly: true },
  { path: '/me/contacts/', kind: 'addressbook', name: 'Contacts' },
];
let revision = 0;
const put = (path: string, text: string) => files.set(path, { text, etag: `"${++revision}"` });

function seed() {
  if (files.size) return;
  const at = (day: number, hour: number, minute = 0) => {
    const d = new Date();
    d.setDate(d.getDate() - ((d.getDay() + 6) % 7) + day);
    d.setHours(hour, minute, 0, 0);
    return d.toISOString().replace(/[-:]|\.\d+/g, '');
  };
  const date = (day: number) => {
    const d = new Date();
    d.setDate(d.getDate() - ((d.getDay() + 6) % 7) + day);
    return `${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, '0')}${String(d.getDate()).padStart(2, '0')}`;
  };
  const event = (cal: string, uid: string, lines: string[]) =>
    put(`/me/calendars/${cal}/${uid}.ics`, ['BEGIN:VCALENDAR', 'VERSION:2.0', 'BEGIN:VEVENT', `UID:${uid}`, 'DTSTAMP:20261201T000000Z', ...lines, 'END:VEVENT', 'END:VCALENDAR', ''].join('\r\n'));
  event('work', 'standup', ['SUMMARY:Stand-up', `DTSTART:${at(-7, 9, 30)}`, `DTEND:${at(-7, 10)}`, 'RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR', 'BEGIN:VALARM', 'ACTION:DISPLAY', 'TRIGGER:-PT15M', 'END:VALARM']);
  event('work', 'cover', ['SUMMARY:Cover review', 'LOCATION:Studio\\, 2nd floor', `DTSTART:${at(1, 11)}`, `DTEND:${at(1, 12, 45)}`, 'ORGANIZER:mailto:sofia@atelier.example',
    'ATTENDEE;CN=Sofia Marin;PARTSTAT=ACCEPTED:mailto:sofia@atelier.example', 'ATTENDEE;CN=Theo Lang;PARTSTAT=TENTATIVE:mailto:theo@atelier.example', 'DESCRIPTION:Bring the three printed covers.']);
  event('work', 'press', ['SUMMARY:Print deadline', `DTSTART:${at(3, 15)}`, `DTEND:${at(3, 16)}`]);
  event('work', 'catalogue', ['SUMMARY:Winter catalogue', `DTSTART:${at(0, 13)}`, `DTEND:${at(0, 15)}`]);
  event('work', 'photos', ['SUMMARY:Photo shoot', 'LOCATION:North room', `DTSTART:${at(2, 13)}`, `DTEND:${at(2, 16)}`]);
  event('work', 'planning', ['SUMMARY:Spring planning', `DTSTART:${at(3, 11)}`, `DTEND:${at(3, 12, 30)}`]);
  event('personal', 'swim', ['SUMMARY:Swim', `DTSTART:${at(2, 8)}`, `DTEND:${at(2, 9)}`]);
  event('personal', 'hike', ['SUMMARY:Ridge hike', `DTSTART:${at(5, 9)}`, `DTEND:${at(5, 14)}`]);
  event('personal', 'dentist', ['SUMMARY:Dentist', `DTSTART:${at(1, 11, 30)}`, `DTEND:${at(1, 12, 15)}`]);
  event('personal', 'dinner', ['SUMMARY:Dinner with Noor', 'LOCATION:Café Lune', `DTSTART:${at(4, 19)}`, `DTEND:${at(4, 21, 30)}`]);
  event('holidays', 'winter', ['SUMMARY:Winter break', `DTSTART;VALUE=DATE:${date(3)}`, `DTEND;VALUE=DATE:${date(5)}`]);
  for (const [name, email, org, tel] of [['Sofia Marin', 'sofia@atelier.example', 'Atelier Marin', '+1 604 555 0142'], ['Theo Lang', 'theo@atelier.example', 'Atelier Marin', ''], ['Noor Haddad', 'noor@example.com', '', '+44 20 7946 0958']] as const) {
    const uid = name.toLowerCase().replace(' ', '-');
    put(`/me/contacts/${uid}.vcf`, ['BEGIN:VCARD', 'VERSION:3.0', `UID:${uid}`, `FN:${name}`, `EMAIL:${email}`, ...(org ? [`ORG:${org}`] : []), ...(tel ? [`TEL:${tel}`] : []), 'END:VCARD', ''].join('\r\n'));
  }
}

const inside = (path: string) => [...files].filter(([p]) => p.startsWith(path));
const response = (path: string, props: string) => `<d:response><d:href>${esc(path)}</d:href><d:propstat><d:prop>${props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>`;
const multi = (rows: string[]): DavReply => ({
  status: 207, etag: null, location: null,
  body: `<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:r="urn:ietf:params:xml:ns:carddav" xmlns:s="http://calendarserver.org/ns/" xmlns:i="http://apple.com/ns/ical/">${rows.join('')}</d:multistatus>`,
});
const plain = (status: number, etag: string | null = null, location: string | null = null): DavReply => ({ status, etag, location, body: '' });

export async function mockDav(request: DavRequest): Promise<DavReply> {
  seed();
  const { pathname: path } = new URL(request.url);
  if (request.trial && request.trial.password === 'wrong') return plain(401);
  if (path.startsWith('/.well-known/')) return plain(301, null, `${HOST}/`);
  if (request.method === 'PUT') {
    const old = files.get(path);
    if (request.ifNoneMatch ? old : request.ifMatch && old?.etag !== request.ifMatch) return plain(412);
    put(path, request.body ?? '');
    return plain(201, files.get(path)!.etag);
  }
  if (request.method === 'DELETE') return plain(files.delete(path) ? (revision++, 204) : 404);
  if (request.method === 'REPORT') {
    return multi([...(request.body ?? '').matchAll(/<d:href>([^<]+)<\/d:href>/g)].flatMap(([, href]) => {
      const file = files.get(href!);
      const tag = path.includes('/calendars/') ? 'c:calendar-data' : 'r:address-data';
      return file ? [response(href!, `<d:getetag>${esc(file.etag)}</d:getetag><${tag}>${esc(file.text)}</${tag}>`)] : [];
    }));
  }
  if (path === '/') return multi([response('/', '<d:current-user-principal><d:href>/me/</d:href></d:current-user-principal>')]);
  if (path === '/me/' && request.depth === 0) {
    return multi([response('/me/', '<c:calendar-home-set><d:href>/me/calendars/</d:href></c:calendar-home-set><r:addressbook-home-set><d:href>/me/</d:href></r:addressbook-home-set>')]);
  }
  const folder = folders.find((f) => f.path === path);
  if (folder) return multi([response(path, '<d:resourcetype><d:collection/></d:resourcetype>'), ...inside(path).map(([p, f]) => response(p, `<d:getetag>${esc(f.etag)}</d:getetag>`))]);
  return multi(folders.filter((f) => f.path.startsWith(path)).map((f) => response(f.path,
    `<d:resourcetype><d:collection/>${f.kind === 'calendar' ? '<c:calendar/>' : '<r:addressbook/>'}</d:resourcetype><d:displayname>${f.name}</d:displayname>`
    + `<d:current-user-privilege-set><d:privilege><d:read/></d:privilege>${f.readOnly ? '' : '<d:privilege><d:write-content/></d:privilege>'}</d:current-user-privilege-set>`
    + `<s:getctag>${inside(f.path).map(([, x]) => x.etag).join('').replace(/"/g, '-')}</s:getctag>${f.color ? `<i:calendar-color>${f.color}</i:calendar-color>` : ''}`)));
}

let custom = false;
let rules: Record<string, unknown>[] = [];
let vacation: unknown = null;
function mockSettings({ method, path, body }: Record<string, unknown>): unknown {
  if (path === 'vacation') return method === 'PUT' ? (vacation = body) : vacation;
  if (method === 'POST') rules = [...rules, { id: `flt_${rules.length + 1}`, enabled: true, ...(body as object) }];
  if (method === 'DELETE') rules = rules.filter((r) => `filters/${String(r.id)}` !== path);
  return method === 'POST' ? rules.at(-1) : rules;
}
export async function mockCommand(command: string, args: Record<string, unknown>): Promise<unknown> {
  if (command === 'dav_connect') custom = true;
  if (command === 'dav_disconnect') custom = false;
  if (command === 'emayler_offers') return true;
  if (command === 'mail_settings') return mockSettings(args);
  if (command !== 'dav_servers') return null;
  return [
    { account: ACCOUNT, email: 'robin@example.com', calendars: `${HOST}/`, contacts: `${HOST}/`, custom: false, emayler: true },
    { account: 'conn-other', email: 'maya@gmail.com', calendars: custom ? `${HOST}/` : null, contacts: custom ? `${HOST}/` : null, custom, emayler: false },
  ];
}
