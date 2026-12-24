import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CalendarEvent } from './calendar';
import { answeredCopy, inviteFile, readDavEvent, readInvite, withGuestsTold, writeDavEvent } from './resource';

const sent: { to: { email: string }[]; subject: string; attachments: { type: string; base64: string }[] }[] = [];
vi.mock('@/providers/query-provider', () => ({ trpcClient: { mail: { send: { mutate: async (i: (typeof sent)[number]) => void sent.push(i) } } } }));
vi.mock('./store', () => ({ davState: () => ({ servers: [], collections: [] }), putItem: vi.fn() }));

const zone = 'Europe/Paris';
const lines = (...l: string[]) => [...l, ''].join('\r\n');
const request = lines('BEGIN:VCALENDAR', 'VERSION:2.0', 'METHOD:REQUEST', 'BEGIN:VEVENT', 'UID:u1', 'SEQUENCE:2', 'DTSTAMP:20261201T000000Z', 'SUMMARY:Lunch\\, late',
  'DTSTART;TZID=Europe/Paris:20270112T130000', 'DTEND;TZID=Europe/Paris:20270112T140000', 'ORGANIZER;CN=Ana:mailto:ana@example.com',
  'ATTENDEE;CN="Me; Myself";RSVP=TRUE;PARTSTAT=NEEDS-ACTION:mailto:Me@example.com', 'ATTENDEE;PARTSTAT=ACCEPTED:mailto:bo@example.com', 'END:VEVENT', 'END:VCALENDAR');
const flat = (ics: string) => ics.replace(/\r\n /g, '');
const decode = (i: (typeof sent)[number]) => flat(new TextDecoder().decode(Uint8Array.from(atob(i.attachments[0]!.base64), (c) => c.charCodeAt(0))));

describe('invitations', () => {
  beforeEach(() => { sent.length = 0; });

  it('reads invitations and nothing else', () => {
    expect(readInvite(request, zone)).toMatchObject({ method: 'REQUEST', event: { uid: 'u1', sequence: 2, organizerEmail: 'ana@example.com' } });
    expect(readInvite(request.replace('REQUEST', 'REPLY'), zone)).toBeNull();
    expect(readInvite(request.replace('METHOD:REQUEST\r\n', ''), zone)).toBeNull();
    expect(readInvite('not a calendar', zone)).toBeNull();
  });

  it('answers with one guest, the same event and no invitation text', () => {
    const { event } = readInvite(request, zone)!;
    const reply = flat(inviteFile('REPLY', event, [{ email: 'me@example.com', displayName: '', rsvp: 'accepted', isOrganizer: false }], request));
    expect(reply).toContain('METHOD:REPLY\r\n');
    expect(reply).toContain('UID:u1\r\n');
    expect(reply).toContain('SEQUENCE:2\r\n');
    expect(reply.match(/ATTENDEE/g)).toHaveLength(1);
    expect(reply).toContain('ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.com');
    expect(reply).toContain('DTSTART:20270112T120000Z');
  });

  it('keeps the answer in the calendar copy, and my reminder through an update', () => {
    const copy = answeredCopy(request, 'me@example.com', 'tentative', null, true);
    expect(copy).not.toContain('METHOD');
    expect(flat(copy)).toContain('SCHEDULE-AGENT=CLIENT:mailto:ana@example.com');
    const event = readDavEvent(copy, zone);
    expect(event.attendees.map((a) => [a.email, a.rsvp])).toEqual([['bo@example.com', 'accepted'], ['me@example.com', 'tentative']]);
    expect(event.attendees[1]!.displayName).toBe('Me; Myself');
    const mine = writeDavEvent({ ...event, reminder: 15, updatedAt: new Date() }, copy, zone);
    expect(readDavEvent(answeredCopy(request.replace('SEQUENCE:2', 'SEQUENCE:3'), 'me@example.com', 'accepted', mine, false), zone)).toMatchObject({ sequence: 3, reminder: 15 });
  });

  it('answers one day of a repeating event without touching the rest', () => {
    const series = request.replace('METHOD:REQUEST\r\n', '').replace('SEQUENCE:2', 'SEQUENCE:2\r\nRRULE:FREQ=WEEKLY;COUNT=4');
    const day = request.replace('SEQUENCE:2', 'SEQUENCE:2\r\nRECURRENCE-ID;TZID=Europe/Paris:20270119T130000');
    const copy = answeredCopy(day, 'me@example.com', 'declined', series, false);
    expect(copy.match(/BEGIN:VEVENT/g)).toHaveLength(2);
    expect(copy).toContain('RRULE:FREQ=WEEKLY;COUNT=4');
    expect(copy.match(/PARTSTAT=DECLINED/g)).toHaveLength(1);
    expect(inviteFile('REPLY', readInvite(day, zone)!.event, [], day)).toContain('RECURRENCE-ID;TZID=Europe/Paris:20270119T130000');
  });

  it('sends the zone with a repeating event, clock changes included', () => {
    const event = { ...readDavEvent(request, zone), rrule: 'FREQ=WEEKLY;COUNT=20' };
    const file = flat(inviteFile('REQUEST', event, event.attendees));
    expect(file).toContain('DTSTART;TZID=Europe/Paris:20270112T130000');
    // Europe moves its clocks on the last Sunday of March, at 01:00 UTC.
    expect(file).toContain('BEGIN:DAYLIGHT\r\nDTSTART:20270328T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200');
    expect(readInvite(file, 'UTC')!.event).toMatchObject({ timeZone: zone, rrule: expect.stringContaining('COUNT=20') });
  });

  it('writes to new, kept and removed guests, and only when something changed', async () => {
    const { tellGuests } = await import('./invites');
    const guest = (email: string) => ({ email, displayName: '', rsvp: 'needs_action' as const, isOrganizer: false });
    const before = { ...readDavEvent(request, zone), attendees: [guest('kept@example.com'), guest('gone@example.com')] } as CalendarEvent;
    const after = { ...before, title: 'Dinner', attendees: [guest('kept@example.com'), guest('new@example.com')] };
    await tellGuests('a', before, after, 'ana@example.com');
    expect(sent.map((s) => [s.to[0]!.email, /method=(\w+)/.exec(s.attachments[0]!.type)![1]])).toEqual([['new@example.com', 'REQUEST'], ['kept@example.com', 'REQUEST'], ['gone@example.com', 'CANCEL']]);
    expect(decode(sent[2]!)).toContain('STATUS:CANCELLED');
    expect(decode(sent[2]!)).not.toContain('kept@example.com');
    sent.length = 0;
    await tellGuests('a', before, { ...before }, 'ana@example.com');
    expect(sent).toEqual([]);
  }, 30_000); // the first import loads every translation, which can take ten seconds

  it('asks other calendar servers not to email the guests as well', () => {
    expect(flat(withGuestsTold(request)).match(/SCHEDULE-AGENT=CLIENT/g)).toHaveLength(2);
  });
});
