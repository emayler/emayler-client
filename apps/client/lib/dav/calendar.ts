// What the calendar pages show and save, on top of the synced copies.
import type { Collection, Item } from './client';
import { applyOverrides, expandOccurrences, rruleFromString } from './ics';
import { joinIcs, readDavContact, readDavEvent, splitIcs, withGuestsTold, writeDavContact, writeDavEvent, type DavAttendee, type DavContact, type DavEvent } from './resource';
import { addItems, putItem } from './store';
import { readContactFile } from './contact-files';

const DAY = 86_400_000;
export const localZone = (): string => Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';

/** One calendar event with where it is kept. */
export interface CalendarEvent extends DavEvent {
  calendar: Collection;
  item: Item;
}
/** One day an event falls on; a single day can carry its own title or place. */
export interface Occurrence {
  event: CalendarEvent;
  title: string;
  location: string;
  start: Date;
  end: Date;
}
export interface Contact extends DavContact {
  book: Collection;
  item: Item;
}

// All-day events are plain dates, kept at UTC midnight. Days on screen are the
// viewer's own, so they move to local midnight when shown and back when saved.
export const toLocalDay = (d: Date): Date => new Date(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate());
export const toPlainDay = (d: Date): Date => new Date(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()));

// Reading an entry takes a while, and the same text always reads the same.
const events = new WeakMap<Item, DavEvent | null>();
const cards = new WeakMap<Item, DavContact | null>();
function readOnce<T>(cache: WeakMap<Item, T | null>, item: Item, read: () => T): T | null {
  let found = cache.get(item);
  if (found === undefined) {
    try { found = read(); } catch { found = null; }
    cache.set(item, found);
  }
  return found;
}

export function occurrencesIn(collections: Collection[], from: Date, to: Date): Occurrence[] {
  const out: Occurrence[] = [];
  for (const calendar of collections) {
    if (calendar.kind !== 'calendars') continue;
    for (const item of calendar.items) {
      const e = readOnce(events, item, () => readDavEvent(item.text, localZone()));
      if (!e || e.status === 'cancelled') continue;
      const event: CalendarEvent = { ...e, calendar, item };
      // Repeats are listed by when they start, so look back one length further.
      const since = new Date(+from - (+e.end - +e.start) - DAY);
      const until = new Date(+to + DAY);
      const days = applyOverrides(expandOccurrences(
        { startUtc: e.start, endUtc: e.end, allDay: e.allDay, timeZone: e.timeZone, rrule: rruleFromString(e.rrule), exdates: e.exdates }, since, until,
      ), e.overrides, since, until);
      for (const d of days) {
        const start = e.allDay ? toLocalDay(d.startUtc) : d.startUtc;
        const end = e.allDay ? toLocalDay(d.endUtc) : d.endUtc;
        if (start < to && end > from) out.push({ event, start, end, title: d.title ?? e.title, location: d.location ?? e.location });
      }
    }
  }
  return out.sort((a, b) => +a.start - +b.start);
}

export interface EventInput {
  title: string;
  description: string;
  location: string;
  start: Date;
  end: Date;
  allDay: boolean;
  timeZone: string;
  rrule: string | null;
  reminder: number | null;
}

/** Who is invited, and by whom. `quiet` keeps the calendar server from emailing them too. */
export interface Meeting { organizerEmail: string; attendees: DavAttendee[]; quiet: boolean }

export async function saveEvent(calendar: Collection, editing: CalendarEvent | null, input: EventInput, meeting?: Meeting): Promise<DavEvent> {
  const uid = editing?.uid ?? crypto.randomUUID();
  let text = writeDavEvent({
    uid, exdates: editing?.exdates ?? [], // The organizer counts the versions; a guest's own changes, like a reminder, are not one.
    sequence: editing?.organizerEmail && !meeting ? editing.sequence : (editing?.sequence ?? -1) + 1, status: editing?.status ?? 'confirmed',
    organizerEmail: meeting?.organizerEmail ?? editing?.organizerEmail ?? null, attendees: meeting?.attendees ?? editing?.attendees ?? [], ...input,
    ...(input.allDay ? { start: toPlainDay(input.start), end: toPlainDay(input.end) } : {}),
    updatedAt: new Date(),
  }, editing?.item.text ?? null, localZone());
  if (meeting?.quiet) text = withGuestsTold(text);
  await putItem(calendar, editing?.item ?? null, uid, text);
  return readDavEvent(text, localZone());
}

/** Adds a file's events. Ones already in the calendar are left alone. */
export async function importIcs(calendar: Collection, file: string): Promise<number> {
  const have = new Set(calendar.items.map((i) => readOnce(events, i, () => readDavEvent(i.text, localZone()))?.uid));
  const fresh = splitIcs(file).map((text) => ({ uid: readDavEvent(text, localZone()).uid, text })).filter((e) => !have.has(e.uid));
  return (await addItems(calendar, fresh)).added;
}
export const exportIcs = (calendar: Collection): string => joinIcs(calendar.items.map((i) => i.text));

export function contactsIn(collections: Collection[]): Contact[] {
  return collections.filter((c) => c.kind === 'contacts')
    .flatMap((book) => book.items.flatMap((item) => {
      const card = readOnce(cards, item, () => readDavContact(item.text));
      return card ? [{ ...card, book, item }] : [];
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

export async function saveContact(book: Collection, editing: Contact | null, input: Omit<DavContact, 'uid'>): Promise<void> {
  const uid = editing?.uid || crypto.randomUUID();
  await putItem(book, editing?.item ?? null, uid, writeDavContact({ ...input, uid }, editing?.item.text ?? null));
}

/** Adds a file's contacts. People already in the address book are left alone. */
export async function importContacts(book: Collection, file: string): Promise<{ added: number; skipped: number }> {
  const { cards: read, unread } = readContactFile(file);
  const keys = (c: DavContact) => [`uid ${c.uid}`, c.address ? `mail ${c.address}` : `person ${c.name} ${c.phone.replace(/\D/g, '')}`.toLowerCase()];
  const have = new Set(contactsIn([book]).flatMap(keys));
  const fresh = read.filter((c) => {
    if (keys(c).some((k) => have.has(k))) return false;
    keys(c).forEach((k) => have.add(k));
    return true;
  });
  const { added, refused } = await addItems(book, fresh);
  return { added, skipped: unread + read.length - fresh.length + refused };
}

/** Reminders whose moment fell after `since`, for events not over yet. */
export function dueReminders(collections: Collection[], since: Date, now: Date): Occurrence[] {
  // Reminders can be set up to four weeks ahead.
  return occurrencesIn(collections, now, new Date(+now + 28 * DAY)).filter((o) => {
    if (o.event.reminder === null) return false;
    const at = +o.start - o.event.reminder * 60_000;
    return at > +since && at <= +now;
  });
}
