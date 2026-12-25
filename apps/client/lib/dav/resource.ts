// Calendar entries and contact cards as CalDAV and CardDAV servers keep them.
// Copied from the Emayler server (packages/core/src/dav.ts). The text on the
// server is the source of truth: an edit here rewrites only the changed lines,
// so photos, travel times and single-day changes made elsewhere survive.
import {
  CALENDAR_LIMITS, CalendarError, cnParam, escapeIcsText, foldLine, formatIcsDate, parseIcsDate,
  parseRruleSubset, readParam, resolveIcsTimeZone, rruleFromString, rruleToIcs, rruleToString, unescapeIcs,
  type EventStatus, type OccurrenceOverride, type RsvpStatus,
} from './ics';

const CONTACT_LIMITS = { name: 100, organization: 100, phone: 40, notes: 2000 } as const;

// --- Content lines ------------------------------------------------------------

interface Component { name: string; items: (string | Component)[] }
interface Line { name: string; params: string; value: string }

function splitLine(line: string): Line | null {
  let quoted = false;
  for (let i = 0; i < line.length; i++) {
    if (line[i] === '"') quoted = !quoted;
    else if (line[i] === ':' && !quoted) {
      const head = line.slice(0, i);
      const raw = head.split(';')[0]!;
      return { name: raw.toUpperCase().replace(/^[A-Z0-9-]+\./, ''), params: head.slice(raw.length), value: line.slice(i + 1) };
    }
  }
  return null;
}

function parseComponent(text: string, expected: string): Component {
  if (text.includes('\u0000')) throw new CalendarError('dav_unreadable', 'The entry is not readable text.');
  const lines = text.replace(/^\uFEFF/, '').replace(/\r?\n[ \t]/g, '').split(/\r?\n/).filter((l) => l !== '');
  const stack: Component[] = [];
  let root: Component | null = null;
  for (const line of lines) {
    const p = splitLine(line);
    if (p?.name === 'BEGIN') {
      if (root) throw new CalendarError('dav_unreadable', 'Send one entry at a time.');
      const c: Component = { name: p.value.trim().toUpperCase(), items: [] };
      if (stack.length >= 6) throw new CalendarError('dav_unreadable', 'The entry is nested too deeply.');
      stack[stack.length - 1]?.items.push(c);
      stack.push(c);
    } else if (p?.name === 'END') {
      const c = stack.pop();
      if (!c || c.name !== p.value.trim().toUpperCase()) throw new CalendarError('dav_unreadable', 'The entry is not complete.');
      if (stack.length === 0) root = c;
    } else if (stack.length) stack[stack.length - 1]!.items.push(line);
  }
  if (!root || stack.length || root.name !== expected) throw new CalendarError('dav_unreadable', `Expected one complete ${expected}.`);
  return root;
}

const serialize = (c: Component): string[] =>
  [`BEGIN:${c.name}`, ...c.items.flatMap((i) => (typeof i === 'string' ? [foldLine(i)] : serialize(i))), `END:${c.name}`];
const children = (c: Component, name: string): Component[] => c.items.filter((i): i is Component => typeof i !== 'string' && i.name === name);
const props = (c: Component, name: string): Line[] =>
  c.items.flatMap((i) => { const p = typeof i === 'string' ? splitLine(i) : null; return p?.name === name ? [p] : []; });
const prop = (c: Component, name: string): Line | null => props(c, name)[0] ?? null;

// Replaces every line with these names by the new ones, at the place the
// first of them stood.
function replaceLines(c: Component, names: string[], lines: string[]): void {
  const hit = (i: string | Component) => typeof i === 'string' && names.includes(splitLine(i)?.name ?? '');
  const at = c.items.findIndex(hit);
  const rest = c.items.filter((i) => !hit(i));
  const firstChild = rest.findIndex((i) => typeof i !== 'string');
  rest.splice(at >= 0 ? at : firstChild >= 0 ? firstChild : rest.length, 0, ...lines);
  c.items = rest;
}

// eslint-disable-next-line no-control-regex
const clean = (v: string, max: number): string => v.replace(/[\x00-\x08\x0B\x0C\x0E-\x1F\x7F]/g, '').trim().slice(0, max);
const same = (a: unknown, b: unknown): boolean => JSON.stringify(a) === JSON.stringify(b);

// --- Events -------------------------------------------------------------------

export interface DavAttendee { email: string; displayName: string; rsvp: RsvpStatus; isOrganizer: boolean }
export interface DavEvent {
  uid: string;
  title: string;
  description: string;
  location: string;
  start: Date;
  end: Date;
  allDay: boolean;
  timeZone: string;
  rrule: string | null;
  exdates: string[];
  sequence: number;
  status: EventStatus;
  organizerEmail: string | null;
  attendees: DavAttendee[];
  overrides: OccurrenceOverride[];
  /** Minutes before the start, 0 at the start, or none. */
  reminder: number | null;
}

interface When { date: Date; allDay: boolean; zone: string }
function readWhen(line: Line | null, fallbackZone: string): When | null {
  if (!line) return null;
  const value = line.value.trim();
  const tzid = readParam(line.params, 'TZID')?.value ?? '';
  const known = tzid ? resolveIcsTimeZone(tzid).iana : null;
  const utc = value.endsWith('Z');
  const zone = utc ? 'UTC' : known ?? fallbackZone;
  const parsed = parseIcsDate(value, utc ? '' : `;TZID=${zone}`);
  const year = parsed?.date.getUTCFullYear() ?? 0;
  return parsed && year >= 1 && year <= 9998 ? { ...parsed, zone } : null;
}

function durationMs(value: string): number | null {
  const m = /^\+?P(?:(\d+)W)?(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:(\d+)S)?)?$/.exec(value.trim().toUpperCase());
  if (!m) return null;
  const [w, d, h, mi, s] = m.slice(1).map((x) => Number(x ?? 0));
  return ((((w! * 7 + d!) * 24 + h!) * 60 + mi!) * 60 + s!) * 1000;
}

// An event always lasts at least a minute here: calendars allow a zero-length
// one, the database does not.
function readTimes(c: Component, fallbackZone: string): { start: When; end: Date } | null {
  const start = readWhen(prop(c, 'DTSTART'), fallbackZone);
  if (!start) return null;
  const duration = prop(c, 'DURATION');
  const end = readWhen(prop(c, 'DTEND'), start.zone)?.date.getTime()
    ?? start.date.getTime() + ((duration && durationMs(duration.value)) || (start.allDay ? 86_400_000 : 0));
  return { start, end: new Date(Math.max(end, start.date.getTime() + (start.allDay ? 86_400_000 : 60_000))) };
}

const text = (c: Component, name: string, max: number) => clean(unescapeIcs(prop(c, name)?.value ?? ''), max);
const mailto = (v: string) => v.replace(/^mailto:/i, '').trim().toLowerCase();
const EMAIL_RE = /^[^\s@<>,;]+@[^\s@<>,;]+\.[^\s@<>,;]+$/;
const PARTSTAT: Record<string, RsvpStatus> = { ACCEPTED: 'accepted', DECLINED: 'declined', TENTATIVE: 'tentative' };
const masterOf = (events: Component[]) => events.find((e) => !prop(e, 'RECURRENCE-ID')) ?? events[0];

function readAttendees(c: Component): { organizerEmail: string | null; attendees: DavAttendee[] } {
  const organizer = mailto(prop(c, 'ORGANIZER')?.value ?? '');
  const organizerEmail = EMAIL_RE.test(organizer) && organizer.length <= 254 ? organizer : null;
  const attendees = new Map<string, DavAttendee>();
  for (const p of props(c, 'ATTENDEE')) {
    const email = mailto(p.value);
    if (!EMAIL_RE.test(email) || email.length > 254 || attendees.size >= CALENDAR_LIMITS.maxAttendeesPerEvent) continue;
    const cn = readParam(p.params, 'CN');
    attendees.set(email, {
      email, displayName: clean(cn ? (cn.quoted ? cn.value : unescapeIcs(cn.value)) : '', 200),
      rsvp: PARTSTAT[(readParam(p.params, 'PARTSTAT')?.value ?? '').toUpperCase()] ?? 'needs_action',
      isOrganizer: email === organizerEmail,
    });
  }
  return { organizerEmail, attendees: [...attendees.values()].sort((a, b) => a.email.localeCompare(b.email)) };
}

// The first plain "so long before the start" alarm. Anything else (a fixed
// time, after the end) is left in the text and not shown.
function readReminder(c: Component): number | null {
  for (const alarm of children(c, 'VALARM')) {
    const trigger = prop(alarm, 'TRIGGER');
    const before = trigger && !/RELATED=END|VALUE=DATE-TIME/i.test(trigger.params) ? /^(-?)(P.*)$/i.exec(trigger.value.trim()) : null;
    const ms = before ? durationMs(before[2]!) : null;
    if (ms !== null && (before![1] || ms === 0)) return Math.round(ms / 60_000);
  }
  return null;
}

export function readDavEvent(raw: string, fallbackZone: string): DavEvent {
  const events = children(parseComponent(raw, 'VCALENDAR'), 'VEVENT');
  const master = masterOf(events);
  if (!master) throw new CalendarError('dav_unsupported_component', 'This calendar holds events only.');
  const uid = prop(master, 'UID')?.value.trim() ?? '';
  if (!uid || uid.length > 255 || events.some((e) => prop(e, 'UID')?.value.trim() !== uid)) {
    throw new CalendarError('ics_missing_uid', 'An event needs one UID of up to 255 characters.');
  }
  const times = readTimes(master, fallbackZone);
  if (!times) throw new CalendarError('ics_missing_dtstart', 'The event has no readable start time.');
  const { start, end } = times;
  // A rule we cannot expand is kept in the text and shown as a single event;
  // refusing it would leave the phone retrying forever.
  const rule = prop(master, 'RRULE') ? parseRruleSubset(prop(master, 'RRULE')!.value.trim()).rule : null;
  const exdates = props(master, 'EXDATE').flatMap((p) => p.value.split(',').flatMap((v) => {
    const at = readWhen({ ...p, value: v }, start.zone);
    return at ? [at.date.toISOString()] : [];
  })).slice(0, CALENDAR_LIMITS.maxRecurrenceCount).sort();
  const overrides = events.filter((e) => e !== master).flatMap((e): OccurrenceOverride[] => {
    const id = readWhen(prop(e, 'RECURRENCE-ID'), start.zone);
    if (!id) return [];
    if (prop(e, 'STATUS')?.value.trim().toUpperCase() === 'CANCELLED') return [{ recurrenceId: id.date.toISOString(), cancelled: true }];
    const at = readTimes(e, start.zone);
    return at ? [{
      recurrenceId: id.date.toISOString(), start: at.start.date.toISOString(), end: at.end.toISOString(),
      title: text(e, 'SUMMARY', CALENDAR_LIMITS.maxTitleLength) || '(no title)', location: text(e, 'LOCATION', CALENDAR_LIMITS.maxLocationLength),
    }] : [];
  }).slice(0, 500);
  const sequence = Number(prop(master, 'SEQUENCE')?.value);
  const status = prop(master, 'STATUS')?.value.trim().toUpperCase();
  return {
    uid,
    title: text(master, 'SUMMARY', CALENDAR_LIMITS.maxTitleLength) || '(no title)',
    description: text(master, 'DESCRIPTION', CALENDAR_LIMITS.maxDescriptionLength),
    location: text(master, 'LOCATION', CALENDAR_LIMITS.maxLocationLength),
    start: start.date, end, allDay: start.allDay, timeZone: start.zone,
    rrule: rule ? rruleToString(rule) : null,
    exdates, overrides, reminder: readReminder(master),
    sequence: Number.isInteger(sequence) && sequence >= 0 && sequence < 2 ** 31 ? sequence : 0,
    status: status === 'CANCELLED' ? 'cancelled' : status === 'TENTATIVE' ? 'tentative' : 'confirmed',
    ...readAttendees(master),
  };
}

function whenLine(name: string, date: Date, allDay: boolean, zone: string): string {
  if (allDay && date.getTime() % 86_400_000 === 0) return `${name};VALUE=DATE:${formatIcsDate(date, true)}`;
  if (!allDay && zone === 'UTC') return `${name}:${formatIcsDate(date, false)}`;
  // ponytail: the zone name goes out without a VTIMEZONE block (RFC 7809);
  // Apple, Thunderbird and DAVx5 all know IANA names. Add one if a client does not.
  const p = Object.fromEntries(new Intl.DateTimeFormat('en-US', {
    timeZone: zone, hourCycle: 'h23', year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit',
  }).formatToParts(date).map((x) => [x.type, x.value]));
  // An all-day event an older app saved at midnight in the person's zone.
  if (allDay) return `${name};VALUE=DATE:${p.year!.padStart(4, '0')}${p.month}${p.day}`;
  return `${name};TZID=${zone}:${p.year!.padStart(4, '0')}${p.month}${p.day}T${p.hour}${p.minute}${p.second}`;
}

export type DavEventFields = Omit<DavEvent, 'overrides'> & { updatedAt: Date };

// The text for a stored event: the client's own when nothing changed since,
// otherwise that text with the changed lines replaced.
export function writeDavEvent(event: DavEventFields, raw: string | null, fallbackZone: string): string {
  let root: Component | null = null;
  let had: DavEvent | null = null;
  if (raw) {
    try { had = readDavEvent(raw, fallbackZone); root = parseComponent(raw, 'VCALENDAR'); } catch { root = null; had = null; }
  }
  const hasGuests = (list: DavAttendee[]) => list.some((a) => !a.isOrganizer);
  // An event with no guests is not a meeting, even though our own app records
  // who made it: phones lock events that carry an organizer.
  const people = hasGuests(event.attendees)
    ? { organizerEmail: event.organizerEmail, attendees: [...event.attendees].sort((a, b) => a.email.localeCompare(b.email)) }
    : had && !hasGuests(had.attendees) ? { organizerEmail: had.organizerEmail, attendees: had.attendees } : { organizerEmail: null, attendees: [] };
  const want = { ...event, exdates: [...event.exdates].sort(), ...people };
  if (!root) {
    root = { name: 'VCALENDAR', items: ['VERSION:2.0', 'PRODID:-//Emayler//OpenMayl//EN', { name: 'VEVENT', items: [`UID:${event.uid}`, `DTSTAMP:${formatIcsDate(event.updatedAt, false)}`] }] };
  }
  const master = masterOf(children(root, 'VEVENT'))!;
  let changed = false;
  const set = (differs: boolean, names: string[], lines: string[]) => {
    if (!differs) return;
    changed = true;
    replaceLines(master, names, lines);
  };
  const optional = (name: string, v: string) => (v ? [`${name}:${escapeIcsText(v.replace(/\r\n?/g, '\n'))}`] : []);
  set(want.title !== had?.title, ['SUMMARY'], optional('SUMMARY', want.title));
  set(want.description !== (had?.description ?? ''), ['DESCRIPTION', 'X-ALT-DESC'], optional('DESCRIPTION', want.description));
  set(want.location !== (had?.location ?? ''), ['LOCATION', 'GEO', 'X-APPLE-STRUCTURED-LOCATION'], optional('LOCATION', want.location));
  const rule = rruleFromString(want.rrule);
  const moved = !had || +want.start !== +had.start || +want.end !== +had.end || want.allDay !== had.allDay
    || want.rrule !== had.rrule || (!!rule && !want.allDay && want.timeZone !== had.timeZone);
  if (moved) {
    set(true, ['DTSTART'], [whenLine('DTSTART', want.start, want.allDay, want.timeZone)]);
    set(true, ['DTEND', 'DURATION'], [whenLine('DTEND', want.end, want.allDay, want.timeZone)]);
    // Single-day changes hang off the old times; the web moved the series.
    root.items = root.items.filter((i) => typeof i === 'string' || i.name !== 'VEVENT' || i === master);
  }
  set(!had || want.rrule !== had.rrule, ['RRULE'], rule ? [`RRULE:${rruleToIcs(rule, want.allDay)}`] : []);
  set(moved ? !!had?.exdates.length || want.exdates.length > 0 : !same(want.exdates, had?.exdates), ['EXDATE'],
    want.exdates.map((d) => whenLine('EXDATE', new Date(d), want.allDay, want.timeZone)));
  set(want.status !== (had?.status ?? 'confirmed'), ['STATUS'], [`STATUS:${want.status.toUpperCase()}`]);
  set(want.organizerEmail !== (had?.organizerEmail ?? null), ['ORGANIZER'], want.organizerEmail ? [`ORGANIZER:mailto:${want.organizerEmail}`] : []);
  if (!same(want.attendees, had?.attendees ?? [])) {
    const old = new Map((had?.attendees ?? []).map((a) => [a.email, a]));
    const lines = new Map(master.items.flatMap((i) => {
      const p = typeof i === 'string' ? splitLine(i) : null;
      return p?.name === 'ATTENDEE' ? [[mailto(p.value), i as string] as const] : [];
    }));
    set(true, ['ATTENDEE'], want.attendees.map((a) => (same(old.get(a.email), a) && lines.get(a.email))
      || `ATTENDEE${a.displayName ? cnParam(a.displayName) : ''};PARTSTAT=${a.rsvp.toUpperCase().replace('_', '-')}:mailto:${a.email}`));
  }
  if (want.reminder !== (had?.reminder ?? null)) {
    changed = true;
    master.items = master.items.filter((i) => typeof i === 'string' || i.name !== 'VALARM');
    if (want.reminder !== null) {
      master.items.push({ name: 'VALARM', items: ['ACTION:DISPLAY', `DESCRIPTION:${escapeIcsText(want.title)}`, `TRIGGER:-PT${want.reminder}M`] });
    }
  }
  if (raw && had && !changed) return raw;
  set(true, ['SEQUENCE'], [`SEQUENCE:${Math.max(want.sequence, had?.sequence ?? 0)}`]);
  return `${serialize(root).join('\r\n')}\r\n`;
}

// --- Invitations --------------------------------------------------------------

export type Answer = Exclude<RsvpStatus, 'needs_action'>;
export interface Invite { method: 'REQUEST' | 'CANCEL'; event: DavEvent; raw: string }

/** The invitation in a file from an email, or null when it is something else. */
export function readInvite(raw: string, fallbackZone: string): Invite | null {
  try {
    const method = prop(parseComponent(raw, 'VCALENDAR'), 'METHOD')?.value.trim().toUpperCase();
    return method === 'REQUEST' || method === 'CANCEL' ? { method, event: readDavEvent(raw, fallbackZone), raw } : null;
  } catch {
    return null;
  }
}

const withParam = (params: string, name: string, value: string): string =>
  `${(params.match(/;[^;="]+=(?:"[^"]*"|[^;"])*/g) ?? []).filter((p) => ![name, 'RSVP'].includes(p.slice(1).split('=')[0]!.toUpperCase())).join('')};${name}=${value}`;

// Has every line of that name say who sends the emails. Without it, some
// calendar servers send their own next to ours.
function sendsItself(event: Component, name: 'ORGANIZER' | 'ATTENDEE'): void {
  event.items = event.items.map((i) => {
    const p = typeof i === 'string' ? splitLine(i) : null;
    return p?.name === name ? `${name}${withParam(p.params, 'SCHEDULE-AGENT', 'CLIENT')}:${p.value}` : i;
  });
}
export function withGuestsTold(raw: string): string {
  const root = parseComponent(raw, 'VCALENDAR');
  for (const event of children(root, 'VEVENT')) sendsItself(event, 'ATTENDEE');
  return `${serialize(root).join('\r\n')}\r\n`;
}

/** The invitation as this person's calendar keeps it, with their answer. `had` is the copy already there. */
export function answeredCopy(raw: string, email: string, answer: Answer, had: string | null, quiet: boolean): string {
  let root = parseComponent(raw, 'VCALENDAR');
  root.items = root.items.filter((i) => typeof i !== 'string' || splitLine(i)?.name !== 'METHOD');
  const events = children(root, 'VEVENT');
  for (const event of events) {
    event.items = event.items.map((i) => {
      const p = typeof i === 'string' ? splitLine(i) : null;
      return p?.name === 'ATTENDEE' && mailto(p.value) === email ? `ATTENDEE${withParam(p.params, 'PARTSTAT', answer.toUpperCase())}:${p.value}` : i;
    });
    if (quiet) sendsItself(event, 'ORGANIZER');
  }
  if (had && had !== raw) {
    const old = parseComponent(had, 'VCALENDAR');
    const day = (e: Component) => prop(e, 'RECURRENCE-ID')?.value.trim() ?? '';
    if (events.every(day)) {
      // One day of a repeating event: the other days stay as they were.
      const days = events.map(day);
      old.items = [...old.items.filter((i) => typeof i === 'string' || i.name !== 'VEVENT' || !days.includes(day(i))), ...events];
      root = old;
    } else {
      // Their own reminder outlives an update from the organizer.
      const alarms = children(masterOf(children(old, 'VEVENT')) ?? old, 'VALARM');
      const master = masterOf(events)!;
      if (alarms.length) master.items = [...master.items.filter((i) => typeof i === 'string' || i.name !== 'VALARM'), ...alarms];
    }
  }
  return `${serialize(root).join('\r\n')}\r\n`;
}

// A repeating event keeps its local time across clock changes only when the
// zone travels with it: Outlook does not know zones by name.
function zoneComponent(zone: string, from: Date): Component {
  const offset = (at: number) => zonedOffset(zone, new Date(at));
  const stamp = (at: number) => formatIcsDate(new Date(at), false).slice(0, 15);
  const text = (min: number) => `${min < 0 ? '-' : '+'}${String(Math.floor(Math.abs(min) / 60)).padStart(2, '0')}${String(Math.abs(min) % 60).padStart(2, '0')}`;
  const part = (name: string, at: number, before: number, after: number): Component =>
    ({ name, items: [`DTSTART:${stamp(at + before * 60_000)}`, `TZOFFSETFROM:${text(before)}`, `TZOFFSETTO:${text(after)}`] });
  const start = +from - 366 * 86_400_000;
  let now = offset(start);
  const parts = [part('STANDARD', start, now, now)];
  // ponytail: five years of clock changes, longer than an event of ours repeats weekly; raise if one runs on.
  for (let at = start; at < start + 6 * 366 * 86_400_000; at += 3_600_000 * 24) {
    const next = offset(at + 86_400_000);
    if (next === now) continue;
    let [low, high] = [at, at + 86_400_000];
    while (high - low > 60_000) {
      const mid = Math.floor((low + high) / 120_000) * 60_000;
      if (mid <= low) break;
      if (offset(mid) === now) low = mid; else high = mid;
    }
    parts.push(part(next > now ? 'DAYLIGHT' : 'STANDARD', high, now, next));
    now = next;
  }
  return { name: 'VTIMEZONE', items: [`TZID:${zone}`, ...parts] };
}
function zonedOffset(zone: string, at: Date): number {
  const p = Object.fromEntries(new Intl.DateTimeFormat('en-US', {
    timeZone: zone, hourCycle: 'h23', year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit',
  }).formatToParts(at).map((x) => [x.type, Number(x.value)]));
  return Math.round((Date.UTC(p.year!, p.month! - 1, p.day, p.hour, p.minute, p.second) - Math.floor(+at / 1000) * 1000) / 60_000);
}

/** The calendar part of an email about an event: an invitation, a cancellation or an answer. */
export function inviteFile(method: 'REQUEST' | 'CANCEL' | 'REPLY', event: DavEvent, people: DavAttendee[], raw: string | null = null): string {
  const zoned = !!event.rrule && !event.allDay && event.timeZone !== 'UTC';
  const zone = zoned ? event.timeZone : 'UTC';
  // An answer about one day of a repeating event names that day.
  const events = raw ? children(parseComponent(raw, 'VCALENDAR'), 'VEVENT') : [];
  const day = events.length > 0 && events.every((e) => prop(e, 'RECURRENCE-ID')) ? prop(events[0]!, 'RECURRENCE-ID') : null;
  const line = (name: string, v: string) => (v ? [`${name}:${escapeIcsText(v.replace(/\r\n?/g, '\n'))}`] : []);
  const rule = rruleFromString(event.rrule);
  return `${serialize({
    name: 'VCALENDAR',
    items: ['VERSION:2.0', 'PRODID:-//Emayler//OpenMayl//EN', `METHOD:${method}`, ...(zoned ? [zoneComponent(zone, event.start)] : []), {
      name: 'VEVENT',
      items: [
        `UID:${event.uid}`, `DTSTAMP:${formatIcsDate(new Date(), false)}`, `SEQUENCE:${event.sequence}`,
        ...(day ? [`RECURRENCE-ID${day.params}:${day.value}`] : []),
        ...line('SUMMARY', event.title), whenLine('DTSTART', event.start, event.allDay, zone), whenLine('DTEND', event.end, event.allDay, zone),
        ...(method === 'REPLY' ? [] : [...line('DESCRIPTION', event.description), ...line('LOCATION', event.location)]),
        ...(rule && !day ? [`RRULE:${rruleToIcs(rule, event.allDay)}`] : []),
        ...(method === 'REPLY' ? [] : event.exdates.map((d) => whenLine('EXDATE', new Date(d), event.allDay, zone))),
        ...(event.organizerEmail ? [`ORGANIZER:mailto:${event.organizerEmail}`] : []),
        ...people.map((a) => `ATTENDEE${a.displayName ? cnParam(a.displayName) : ''}${method === 'REQUEST' && !a.isOrganizer ? ';RSVP=TRUE' : ''};PARTSTAT=${a.rsvp.toUpperCase().replace('_', '-')}:mailto:${a.email}`),
        `STATUS:${method === 'CANCEL' ? 'CANCELLED' : 'CONFIRMED'}`,
      ],
    }],
  }).join('\r\n')}\r\n`;
}

// --- Contacts -----------------------------------------------------------------

export interface DavContact {
  uid: string;
  name: string;
  address: string | null;
  organization: string;
  phone: string;
  notes: string;
  birthday: string | null;
}

const preferred = (lines: Line[]) => lines.find((l) => /PREF/i.test(l.params)) ?? lines[0] ?? null;
const splitValues = (v: string) => v.split(/(?<!\\);/).map((x) => unescapeIcs(x).trim());

export function readDavContact(raw: string): DavContact {
  const c = parseComponent(raw, 'VCARD');
  const kind = prop(c, 'X-ADDRESSBOOKSERVER-KIND') ?? prop(c, 'KIND');
  if (kind?.value.trim().toLowerCase() === 'group') throw new CalendarError('dav_unsupported_component', 'Contact groups are not synced.');
  const uid = prop(c, 'UID')?.value.trim() ?? '';
  if (uid.length > 255) throw new CalendarError('dav_unreadable', 'The contact UID is too long.');
  const email = mailto(unescapeIcs(preferred(props(c, 'EMAIL'))?.value ?? ''));
  const address = EMAIL_RE.test(email) && email.length <= 254 ? email : null;
  const n = splitValues(prop(c, 'N')?.value ?? '');
  const organization = clean(splitValues(prop(c, 'ORG')?.value ?? '')[0] ?? '', CONTACT_LIMITS.organization);
  const phone = clean(unescapeIcs(preferred(props(c, 'TEL'))?.value ?? '').replace(/^tel:/i, ''), CONTACT_LIMITS.phone);
  const bday = /^(\d{4})-?(\d{2})-?(\d{2})/.exec(prop(c, 'BDAY')?.value.trim() ?? '');
  const day = bday ? `${bday[1]}-${bday[2]}-${bday[3]}` : null;
  const real = day && !Number.isNaN(Date.parse(day)) && new Date(day).toISOString().startsWith(day);
  return {
    uid, address, organization, phone,
    name: clean(unescapeIcs(prop(c, 'FN')?.value ?? ''), CONTACT_LIMITS.name)
      || clean([n[1], n[0]].filter(Boolean).join(' '), CONTACT_LIMITS.name) || organization || address || phone || 'No name',
    notes: clean(unescapeIcs(prop(c, 'NOTE')?.value ?? ''), CONTACT_LIMITS.notes),
    // Apple writes 1604 for a birthday without a year.
    birthday: real && bday![1] !== '1604' ? day : null,
  };
}

export function writeDavContact(contact: DavContact, raw: string | null): string {
  let root: Component | null = null;
  let had: DavContact | null = null;
  if (raw) {
    try { had = readDavContact(raw); root = parseComponent(raw, 'VCARD'); } catch { root = null; had = null; }
  }
  root ??= { name: 'VCARD', items: ['VERSION:3.0', 'PRODID:-//Emayler//OpenMayl//EN', `UID:${contact.uid}`] };
  const target = root;
  let changed = false;
  // Only the value shown on the web is replaced; a second address or number
  // on the card stays.
  const set = (name: string, before: string | null | undefined, after: string | null, line: string | null) => {
    if ((before ?? '') === (after ?? '')) return;
    changed = true;
    const old = preferred(props(target, name));
    const at = old ? target.items.findIndex((i) => typeof i === 'string' && same(splitLine(i), old)) : -1;
    if (at >= 0) {
      const head = (target.items[at] as string).slice(0, (target.items[at] as string).length - old!.value.length);
      target.items.splice(at, 1, ...(line === null ? [] : [head + line]));
    } else if (line !== null) target.items.push(`${name}:${line}`);
  };
  const esc = (v: string) => escapeIcsText(v.replace(/\r\n?/g, '\n'));
  if (contact.name !== had?.name) {
    const words = contact.name.split(/\s+/);
    const family = words.length > 1 ? words.pop()! : '';
    set('N', had?.name, contact.name, `${esc(family)};${esc(words.join(' '))};;;`);
    set('FN', had?.name, contact.name, esc(contact.name));
  }
  // An address our app could not index (two cards sharing one) is not a change.
  if (contact.address || !had) set('EMAIL', had?.address, contact.address, contact.address);
  set('ORG', had?.organization, contact.organization, contact.organization ? esc(contact.organization) : null);
  set('TEL', had?.phone, contact.phone, contact.phone || null);
  set('NOTE', had?.notes, contact.notes, contact.notes ? esc(contact.notes) : null);
  set('BDAY', had?.birthday, contact.birthday, contact.birthday);
  return raw && had && !changed ? raw : `${serialize(root).join('\r\n')}\r\n`;
}

// --- Files --------------------------------------------------------------------

/** One .ics file as separate entries: a calendar server keeps one event each. */
export function splitIcs(text: string): string[] {
  const file = parseComponent(text, 'VCALENDAR');
  const zones = children(file, 'VTIMEZONE');
  const events = new Map<string, Component[]>();
  for (const event of children(file, 'VEVENT')) {
    const uid = prop(event, 'UID')?.value.trim() || crypto.randomUUID();
    if (!prop(event, 'UID')) event.items.unshift(`UID:${uid}`);
    events.set(uid, [...(events.get(uid) ?? []), event]);
  }
  return [...events.values()].map((group) =>
    `${serialize({ name: 'VCALENDAR', items: ['VERSION:2.0', 'PRODID:-//Emayler//OpenMayl//EN', ...zones, ...group] }).join('\r\n')}\r\n`);
}

/** All entries of a calendar as one .ics file. */
export function joinIcs(texts: string[]): string {
  const zones = new Map<string, Component>();
  const events: Component[] = [];
  for (const text of texts) {
    try {
      const entry = parseComponent(text, 'VCALENDAR');
      for (const zone of children(entry, 'VTIMEZONE')) zones.set(prop(zone, 'TZID')?.value ?? '', zone);
      events.push(...children(entry, 'VEVENT'));
    } catch {
      // An entry we cannot read has nothing to export.
    }
  }
  return `${serialize({ name: 'VCALENDAR', items: ['VERSION:2.0', 'PRODID:-//Emayler//OpenMayl//EN', ...zones.values(), ...events] }).join('\r\n')}\r\n`;
}
