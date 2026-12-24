import { beforeEach, describe, expect, it, vi } from 'vitest';
import { contactsIn, dueReminders, exportIcs, importIcs, occurrencesIn, saveContact, saveEvent } from './calendar';
import { readDavEvent } from './resource';
import { davState, resetDav, syncDav } from './store';

const kept = new Map<string, unknown>();
vi.mock('idb-keyval', () => ({ get: async (k: string) => kept.get(k), set: async (k: string, v: unknown) => void kept.set(k, v) }));

// Node has no XML reader; this one covers what the sync code asks of it.
class El {
  children: El[] = [];
  text = '';
  constructor(readonly ns: string, readonly name: string, readonly attrs: Record<string, string>) {}
  get textContent(): string { return this.text + this.children.map((c) => c.textContent).join(''); }
  getAttribute(n: string) { return this.attrs[n] ?? null; }
  getElementsByTagNameNS(ns: string, name: string): El[] {
    return this.children.flatMap((c) => [...(c.ns === ns && c.name === name ? [c] : []), ...c.getElementsByTagNameNS(ns, name)]);
  }
}
class Parser {
  parseFromString(xml: string) {
    const root = new El('', '', {});
    const spaces: Record<string, string> = {};
    const stack = [root];
    const plain = (s: string) => s.replace(/&#(\d+);/g, (_, n) => String.fromCharCode(Number(n))).replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&amp;/g, '&');
    for (const [, close, tag, attrs, self, text] of xml.replace(/<\?.*?\?>/, '').matchAll(/<(\/?)([\w:-]+)([^>]*?)(\/?)>|([^<]+)/g)) {
      if (text !== undefined) { stack.at(-1)!.text += plain(text); continue; }
      if (close) { stack.pop(); continue; }
      const found = Object.fromEntries([...attrs!.matchAll(/([\w:-]+)="([^"]*)"/g)].map((a) => [a[1]!, a[2]!]));
      for (const [k, v] of Object.entries(found)) if (k.startsWith('xmlns:')) spaces[k.slice(6)] = v;
      const [prefix, name] = tag!.split(':') as [string, string];
      const el = new El(spaces[prefix] ?? '', name, found);
      stack.at(-1)!.children.push(el);
      if (!self) stack.push(el);
    }
    return root;
  }
}
vi.stubGlobal('DOMParser', Parser);

const month = () => [new Date(Date.now() - 20 * 86_400_000), new Date(Date.now() + 20 * 86_400_000)] as const;
const titles = () => new Set(occurrencesIn(davState().collections, ...month()).map((o) => o.title));
const calendar = (name: string) => davState().collections.find((c) => c.name === name)!;
const input = { title: 'Lunch', description: '', location: '', allDay: false, timeZone: 'America/Vancouver', rrule: null, reminder: null };

describe('calendar and contacts sync', () => {
  beforeEach(async () => { resetDav(); await syncDav(); });

  it('finds the calendars and contacts of an account', () => {
    expect(davState().problems).toEqual({});
    expect(davState().collections.map((c) => [c.name, c.color, c.readOnly])).toEqual(expect.arrayContaining([
      ['Studio', '#7EA0C9', false], ['Holidays', '#679D8F', true], ['Contacts', null, false]]));
    expect(titles()).toContain('Winter break');
    expect(contactsIn(davState().collections).map((c) => c.name)).toEqual(['Noor Haddad', 'Sofia Marin', 'Theo Lang']);
  });

  it('saves, changes and keeps what it does not show', async () => {
    const start = new Date(Date.now() + 3_600_000);
    await saveEvent(calendar('Studio'), null, { ...input, start, end: new Date(+start + 3_600_000), reminder: 60 });
    await syncDav();
    const saved = occurrencesIn(davState().collections, ...month()).find((o) => o.title === 'Lunch')!;
    expect(saved.event.reminder).toBe(60);
    const cover = occurrencesIn(davState().collections, ...month()).find((o) => o.title === 'Cover review')!.event;
    await saveEvent(cover.calendar, cover, { ...input, title: 'Covers', description: cover.description, location: cover.location, start: cover.start, end: cover.end, timeZone: cover.timeZone });
    await syncDav();
    const text = davState().collections.flatMap((c) => c.items).find((i) => i.url === cover.item.url)!.text;
    expect(text).toContain('SUMMARY:Covers');
    expect(text).toContain('ATTENDEE;CN=Theo Lang;PARTSTAT=TENTATIVE:mailto:theo@atelier.example');
  });

  it('refuses to overwrite what changed elsewhere, then shows the newer one', async () => {
    const e = occurrencesIn(davState().collections, ...month()).find((o) => o.title === 'Dentist')!.event;
    const same = { ...input, start: e.start, end: e.end, timeZone: e.timeZone };
    await saveEvent(e.calendar, e, { ...same, title: 'Dentist, moved' });
    await expect(saveEvent(e.calendar, e, { ...same, title: 'Old copy' })).rejects.toMatchObject({ code: 'gone' });
    await syncDav();
    expect(titles()).toContain('Dentist, moved');
    expect(titles()).not.toContain('Old copy');
  });

  it('keeps an all-day event on its day', async () => {
    const start = new Date(new Date().getFullYear(), new Date().getMonth(), new Date().getDate());
    const end = new Date(start.getFullYear(), start.getMonth(), start.getDate() + 1);
    await saveEvent(calendar('Personal'), null, { ...input, title: 'Day off', allDay: true, start, end });
    const found = occurrencesIn(davState().collections, ...month()).find((o) => o.title === 'Day off')!;
    expect([found.start, found.end]).toEqual([start, end]);
    const p = (n: number) => String(n).padStart(2, '0');
    expect(found.event.item.text).toContain(`DTSTART;VALUE=DATE:${start.getFullYear()}${p(start.getMonth() + 1)}${p(start.getDate())}`);
  });

  it('exports a calendar and reads it back once', async () => {
    const file = exportIcs(calendar('Studio'));
    expect(await importIcs(calendar('Studio'), file)).toBe(0);
    expect(await importIcs(calendar('Personal'), file)).toBeGreaterThan(2);
  });

  it('saves a contact without an email address', async () => {
    await saveContact(calendar('Contacts'), null, { name: 'Ana', address: null, organization: '', phone: '555', notes: '', birthday: null });
    await syncDav();
    expect(contactsIn(davState().collections).find((c) => c.name === 'Ana')).toMatchObject({ phone: '555', address: null });
  });

  it('reminds once, on time, and not for events that are over', () => {
    const event = (uid: string, start: number, alarm: string) => ({
      url: uid, etag: '1', text: ['BEGIN:VCALENDAR', 'BEGIN:VEVENT', `UID:${uid}`, `SUMMARY:${uid}`, `DTSTART:${new Date(start).toISOString().replace(/[-:]|\.\d+/g, '')}`, 'DURATION:PT30M',
        'BEGIN:VALARM', 'ACTION:DISPLAY', `TRIGGER:${alarm}`, 'END:VALARM', 'END:VEVENT', 'END:VCALENDAR'].join('\r\n'),
    });
    const now = Date.UTC(2026, 11, 28, 12);
    const book = { url: 'u', account: 'a', kind: 'calendars' as const, name: 'n', color: null, readOnly: false, tag: '', items: [
      event('soon', now + 900_000, '-PT15M'), event('later', now + 1_800_000, '-PT15M'), event('starts', now, 'PT0S'), event('over', now - 7_200_000, '-PT15M'), event('tomorrow', now + 86_400_000, '-P1D')] };
    const due = (from: number, to: number) => dueReminders([book], new Date(from), new Date(to)).map((o) => o.title).sort();
    expect(due(now - 30_000, now)).toEqual(['soon', 'starts', 'tomorrow']);
    expect(due(now, now + 30_000)).toEqual([]);
    expect(due(now - 86_400_000, now)).toEqual(['soon', 'starts', 'tomorrow']);
    expect(readDavEvent(book.items[1]!.text, 'UTC').reminder).toBe(15);
  });
});
