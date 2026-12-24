// Invitations travel by email, sent from here like any other mail: calendar
// servers, ours included, only keep the events.
import { formatWhen } from '@/components/calendar/dates';
import { trpcClient } from '@/providers/query-provider';
import { m } from '@/paraglide/messages';
import type { Collection, Item } from './client';
import { localZone } from './calendar';
import { answeredCopy, inviteFile, readDavEvent, type Answer, type DavAttendee, type DavEvent } from './resource';
import { davState, putItem } from './store';

export const guestsOf = (e: Pick<DavEvent, 'attendees'>): DavAttendee[] => e.attendees.filter((a) => !a.isOrganizer);
/** Servers of others may email guests themselves; ours never does. */
export const mailsGuests = (account: string): boolean => !davState().servers.find((s) => s.account === account)?.emayler;

const base64 = (text: string): string => btoa(String.fromCharCode(...new TextEncoder().encode(text)));
const escape = (v: string): string => v.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/\n/g, '<br>');

async function mail(method: 'REQUEST' | 'CANCEL' | 'REPLY', event: DavEvent, to: string[], subject: string, file: string, account: string, from: string) {
  if (!to.length) return;
  const lines = [`<strong>${escape(event.title)}</strong>`, escape(formatWhen(event)), ...[event.location, method === 'REQUEST' ? event.description : ''].filter(Boolean).map(escape)];
  await trpcClient.mail.send.mutate({
    to: to.map((email) => ({ email })),
    subject,
    message: `<p>${lines.join('<br>')}</p>`,
    accountId: account,
    fromEmail: from,
    attachments: [{ name: 'invite.ics', type: `text/calendar; charset=utf-8; method=${method}`, size: file.length, lastModified: Date.now(), base64: base64(file) }],
  });
}

/** Where the calendars of this account keep the event, if they do. */
export function findEvent(account: string, uid: string): { calendar: Collection; item: Item; event: DavEvent } | null {
  for (const calendar of davState().collections) {
    if (calendar.kind !== 'calendars' || calendar.account !== account) continue;
    for (const item of calendar.items) {
      if (!item.text.includes(uid.slice(0, 40))) continue;
      try {
        const event = readDavEvent(item.text, localZone());
        if (event.uid === uid) return { calendar, item, event };
      } catch {
        // Not readable, so not this one.
      }
    }
  }
  return null;
}

// Answers no calendar holds: a declined invitation, or an account without one.
const KEPT = 'emayl.invite-answers';
type Kept = Record<string, [sequence: number, answer: Answer]>;
const kept = (): Kept => {
  try { return JSON.parse(localStorage.getItem(KEPT) ?? '{}') as Kept; } catch { return {}; }
};
export function answerGiven(account: string, event: DavEvent, me: string): Answer | null {
  const own = findEvent(account, event.uid)?.event;
  const said = own && own.sequence >= event.sequence && own.attendees.find((a) => a.email === me)?.rsvp;
  if (said && said !== 'needs_action') return said;
  const [sequence, answer] = kept()[`${account} ${event.uid}`] ?? [];
  return answer && sequence === event.sequence ? answer : null;
}

/** The organizer has the answer, but the calendar could not be changed. */
export class CalendarNotUpdated extends Error {}

/** Tells the organizer, then puts the answer in the calendar. */
export async function answerInvite({ account, me, event, raw, answer }: { account: string; me: string; event: DavEvent; raw: string; answer: Answer }): Promise<void> {
  const person = event.attendees.find((a) => a.email === me);
  const word = { accepted: m['common.calendar.accepted'], declined: m['common.calendar.declined'], tentative: m['common.calendar.maybe'] }[answer]();
  await mail('REPLY', event, [event.organizerEmail!], `${word}: ${event.title}`,
    inviteFile('REPLY', event, [{ email: me, displayName: person?.displayName ?? '', rsvp: answer, isOrganizer: false }], raw), account, me);
  const all = Object.entries(kept()).filter(([k]) => k !== `${account} ${event.uid}`).slice(-199);
  localStorage.setItem(KEPT, JSON.stringify(Object.fromEntries([...all, [`${account} ${event.uid}`, [event.sequence, answer]]])));
  const own = findEvent(account, event.uid);
  const calendar = own?.calendar ?? davState().collections.find((c) => c.kind === 'calendars' && c.account === account && !c.readOnly);
  if (!calendar || calendar.readOnly || (!own && answer === 'declined')) return;
  try {
    await putItem(calendar, own?.item ?? null, event.uid, answeredCopy(raw, me, answer, own?.item.text ?? null, mailsGuests(account)));
  } catch {
    throw new CalendarNotUpdated();
  }
}

const told = (e: DavEvent) => JSON.stringify([e.title, e.description, e.location, +e.start, +e.end, e.allDay, e.rrule, e.exdates]);

/** After a save: guests get the invitation or the change, and those taken off a cancellation. */
export async function tellGuests(account: string, before: DavEvent | null, after: DavEvent, from: string): Promise<void> {
  const now = guestsOf(after).map((a) => a.email);
  const had = before ? guestsOf(before).map((a) => a.email) : [];
  const changed = !before || told(before) !== told(after);
  const file = inviteFile('REQUEST', after, after.attendees);
  await mail('REQUEST', after, now.filter((e) => !had.includes(e)), m['common.calendar.inviteSubject']({ title: after.title }), file, account, from);
  if (changed) await mail('REQUEST', after, now.filter((e) => had.includes(e)), m['common.calendar.updateSubject']({ title: after.title }), file, account, from);
  await cancelFor(account, after, had.filter((e) => !now.includes(e)), before?.attendees ?? [], from);
}

/** Tells these guests the event is off, for them or for everyone. */
export async function cancelFor(account: string, event: DavEvent, emails: string[], people: DavAttendee[], from: string): Promise<void> {
  await mail('CANCEL', event, emails, m['common.calendar.cancelSubject']({ title: event.title }),
    inviteFile('CANCEL', event, people.filter((a) => emails.includes(a.email))), account, from);
}
