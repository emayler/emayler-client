// Repeats, time zones and iCalendar text. Copied from the Emayler server
// (packages/core/src/calendar.ts), so both sides read an event the same way.

export type RsvpStatus = 'needs_action' | 'accepted' | 'declined' | 'tentative';

export type EventStatus = 'confirmed' | 'cancelled' | 'tentative';

export type RecurrenceFreq = 'DAILY' | 'WEEKLY' | 'MONTHLY' | 'YEARLY';

export interface RecurrenceRule {
  freq: RecurrenceFreq;
  interval?: number;
  count?: number;
  until?: string;
  // Weekday codes; MONTHLY and YEARLY may carry an ordinal (2TU, -1FR).
  byDay?: string[];
  byMonthDay?: number[];
  byMonth?: number[];
  bySetPos?: number[];
  weekStart?: string;
}

export interface Occurrence {
  startUtc: Date;
  endUtc: Date;
}

export const CALENDAR_LIMITS = {
  maxTitleLength: 500,
  maxDescriptionLength: 20_000,
  maxLocationLength: 500,
  maxAttendeesPerEvent: 100,
  maxRecurrenceInterval: 99,
  maxRecurrenceCount: 5_000,
  maxOccurrencesPerExpansion: 500,
} as const;

const BYDAY_RE = /^(?:[+-]?[1-5])?(?:MO|TU|WE|TH|FR|SA|SU)$/;

const WEEKDAYS = ['MO', 'TU', 'WE', 'TH', 'FR', 'SA', 'SU'] as const;

// JS getUTCDay() -> iCalendar weekday (week starts Monday).
const JS_DAY_TO_ICAL = ['SU', 'MO', 'TU', 'WE', 'TH', 'FR', 'SA'] as const;

export class CalendarError extends Error {
  constructor(readonly code: string, message: string) {
    super(message);
    this.name = 'CalendarError';
  }
}

export function isValidTimeZone(tz: string): boolean {
  try {
    new Intl.DateTimeFormat('en-US', { timeZone: tz });
    return true;
  } catch {
    return false;
  }
}

function validateRecurrenceRule(rule: RecurrenceRule): string[] {
  const problems: string[] = [];
  if (!['DAILY', 'WEEKLY', 'MONTHLY', 'YEARLY'].includes(rule.freq)) {
    problems.push('Recurrence frequency must be DAILY, WEEKLY, MONTHLY or YEARLY.');
    return problems;
  }
  const interval = rule.interval ?? 1;
  if (!Number.isInteger(interval) || interval < 1 || interval > CALENDAR_LIMITS.maxRecurrenceInterval) {
    problems.push(`Recurrence interval must be 1-${CALENDAR_LIMITS.maxRecurrenceInterval}.`);
  }
  if (rule.count !== undefined && (!Number.isInteger(rule.count) || rule.count < 1 || rule.count > CALENDAR_LIMITS.maxRecurrenceCount)) {
    problems.push(`Recurrence count must be 1-${CALENDAR_LIMITS.maxRecurrenceCount}.`);
  }
  if (rule.until !== undefined && Number.isNaN(new Date(rule.until).getTime())) {
    problems.push('Recurrence UNTIL must be a valid timestamp.');
  }
  if (rule.count !== undefined && rule.until !== undefined) {
    problems.push('Recurrence takes COUNT or UNTIL, not both.');
  }
  const bad = (detail: string) => problems.push(detail);
  if (rule.byDay !== undefined) {
    const days = rule.byDay.map((d) => d.toUpperCase());
    const ordinals = rule.freq === 'MONTHLY' || (rule.freq === 'YEARLY' && !!rule.byMonth?.length);
    if (rule.freq === 'YEARLY' && !rule.byMonth?.length) bad('BYDAY with YEARLY recurrence needs BYMONTH.');
    if (days.length === 0 || days.length > 35 || new Set(days).size !== days.length || days.some((d) => !BYDAY_RE.test(d))) {
      bad('BYDAY must be distinct weekday codes (MO TU WE TH FR SA SU).');
    } else if (!ordinals && days.some((d) => d.length > 2)) {
      bad('A numbered weekday such as 2TU needs MONTHLY recurrence.');
    }
  }
  const within = (values: number[] | undefined, max: number, negative: boolean) =>
    !values || (values.length > 0 && values.length <= 62 && values.every((n) => Number.isInteger(n) && n !== 0 && Math.abs(n) <= max && (negative || n > 0)));
  if (!within(rule.byMonthDay, 31, true) || (rule.byMonthDay && (rule.freq === 'WEEKLY' || rule.freq === 'DAILY'))) bad('BYMONTHDAY must be 1 to 31 with MONTHLY or YEARLY recurrence.');
  if (!within(rule.byMonth, 12, false) || (rule.byMonth && rule.freq === 'WEEKLY')) bad('BYMONTH must be 1 to 12.');
  if (!within(rule.bySetPos, 366, true) || (rule.bySetPos && (rule.freq === 'WEEKLY' || rule.freq === 'DAILY'))) bad('BYSETPOS needs MONTHLY or YEARLY recurrence.');
  if (rule.weekStart !== undefined && !(WEEKDAYS as readonly string[]).includes(rule.weekStart)) bad('WKST must be a weekday code.');
  return problems;
}

// Offset of an IANA zone from UTC at an instant, in ms. Same two-pass trick
// the inbox .ics reader uses: one pass can land on the wrong side of a DST
// change, the second pass corrects it.
const formatters = new Map<string, Intl.DateTimeFormat>();
function zoneFormatter(timeZone: string): Intl.DateTimeFormat {
  let found = formatters.get(timeZone);
  if (!found) {
    found = new Intl.DateTimeFormat('en-US', {
      timeZone, hourCycle: 'h23', year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit',
    });
    formatters.set(timeZone, found);
  }
  return found;
}

function zoneOffsetMs(utcMs: number, timeZone: string): number {
  const parts = zoneFormatter(timeZone).formatToParts(new Date(utcMs));
  const n = (t: string) => Number(parts.find((p) => p.type === t)?.value);
  return Date.UTC(n('year'), n('month') - 1, n('day'), n('hour'), n('minute'), n('second')) - utcMs;
}

// Wall-clock components -> UTC instant in the given zone. Two passes so a
// wall time near a DST transition resolves to the intended side.
export function zonedTimeToUtc(
  fields: { year: number; month: number; day: number; hour: number; minute: number; second?: number },
  timeZone: string,
): Date {
  const s = fields.second ?? 0;
  const guess = Date.UTC(fields.year, fields.month - 1, fields.day, fields.hour, fields.minute, s);
  const first = guess - zoneOffsetMs(guess, timeZone);
  return new Date(guess - zoneOffsetMs(first, timeZone));
}

// UTC instant -> wall-clock components in the given zone.
function utcToZonedFields(date: Date, timeZone: string): { year: number; month: number; day: number; hour: number; minute: number; second: number } {
  const parts = zoneFormatter(timeZone).formatToParts(date);
  const n = (t: string) => Number(parts.find((p) => p.type === t)?.value);
  return { year: n('year'), month: n('month'), day: n('day'), hour: n('hour'), minute: n('minute'), second: n('second') };
}

function daysInMonth(year: number, month: number): number {
  return new Date(Date.UTC(year, month, 0)).getUTCDate();
}

export interface ExpandableEvent {
  startUtc: Date;
  endUtc: Date;
  allDay: boolean;
  timeZone: string;
  rrule?: RecurrenceRule | null;
  exdates?: string[];
}

// Occurrence starts within [from, to), capped. Excluded dates (exact UTC
// instant match) are dropped. A non-recurring event yields itself when it
// overlaps the range.
export function expandOccurrences(event: ExpandableEvent, from: Date, to: Date): Occurrence[] {
  const out: Occurrence[] = [];
  const excluded = new Set((event.exdates ?? []).map((e) => new Date(e).getTime()));
  const durationMs = event.endUtc.getTime() - event.startUtc.getTime();
  const push = (start: Date) => {
    if (out.length >= CALENDAR_LIMITS.maxOccurrencesPerExpansion) return;
    if (start.getTime() < from.getTime() || start.getTime() >= to.getTime()) return;
    if (excluded.has(start.getTime())) return;
    out.push({ startUtc: start, endUtc: new Date(start.getTime() + durationMs) });
  };

  if (!event.rrule) {
    if (event.startUtc.getTime() < to.getTime() && event.endUtc.getTime() > from.getTime()) {
      if (!excluded.has(event.startUtc.getTime())) {
        out.push({ startUtc: event.startUtc, endUtc: event.endUtc });
      }
    }
    return out;
  }

  // Everything recurs on wall-clock days in the event's own zone, so a 09:00
  // weekly standup stays 09:00 local across a DST change. All-day events are
  // plain dates: no zone, no DST.
  const rule = event.rrule;
  const until = rule.until ? new Date(rule.until).getTime() : Infinity;
  const maxCount = rule.count ?? Infinity;
  const base = event.allDay
    ? { year: event.startUtc.getUTCFullYear(), month: event.startUtc.getUTCMonth() + 1, day: event.startUtc.getUTCDate(), hour: 0, minute: 0, second: 0 }
    : utcToZonedFields(event.startUtc, event.timeZone);
  const slackMs = 2 * DAY_MS;
  let produced = 0;
  for (const day of recurrenceDays(rule, base, from.getTime() - slackMs, to.getTime() + slackMs)) {
    if (produced >= maxCount || out.length >= CALENDAR_LIMITS.maxOccurrencesPerExpansion) break;
    produced++;
    // Days well before the range only count towards COUNT; converting each of
    // them would make an old daily event slow for nothing.
    if (day < from.getTime() - slackMs) continue;
    const d = new Date(day);
    const start = event.allDay
      ? d
      : zonedTimeToUtc({ year: d.getUTCFullYear(), month: d.getUTCMonth() + 1, day: d.getUTCDate(), hour: base.hour, minute: base.minute, second: base.second }, event.timeZone);
    if (start.getTime() > until) break;
    push(start);
  }
  return out;
}

const DAY_MS = 86_400_000;

// The wall-calendar days of a rule, ascending from the base day, as UTC
// midnights. A day a month does not have (Feb 30) is skipped, never shifted.
function* recurrenceDays(rule: RecurrenceRule, base: { year: number; month: number; day: number }, fromMs: number, limitMs: number): Generator<number> {
  const interval = Math.max(1, rule.interval ?? 1);
  const first = Date.UTC(base.year, base.month - 1, base.day);
  const code = (ms: number) => JS_DAY_TO_ICAL[new Date(ms).getUTCDay()]!;
  // Without a COUNT nothing before the range matters, so a daily event from
  // 1990 starts near today instead of walking there.
  const skip = (stepMs: number, startMs: number) =>
    (rule.count === undefined && fromMs > startMs ? Math.floor((fromMs - startMs) / stepMs / interval) * interval : 0);
  const byDay = rule.byDay?.length ? rule.byDay.map((d) => d.toUpperCase()) : null;
  const inMonth = (ms: number) => !rule.byMonth?.length || rule.byMonth.includes(new Date(ms).getUTCMonth() + 1);

  if (rule.freq === 'DAILY') {
    for (let day = first + skip(DAY_MS, first) * DAY_MS; day <= limitMs; day += interval * DAY_MS) {
      if (inMonth(day) && (!byDay || byDay.includes(code(day)))) yield day;
    }
    return;
  }
  if (rule.freq === 'WEEKLY') {
    const weekStart = (WEEKDAYS as readonly string[]).indexOf(rule.weekStart ?? 'MO');
    const startIndex = (WEEKDAYS as readonly string[]).indexOf(code(first));
    const offsets = (byDay ?? [code(first)])
      .map((d) => ((WEEKDAYS as readonly string[]).indexOf(d) - weekStart + 7) % 7).sort((a, b) => a - b);
    const firstWeek = first - ((startIndex - weekStart + 7) % 7) * DAY_MS;
    for (let week = firstWeek + skip(7 * DAY_MS, firstWeek) * 7 * DAY_MS; week <= limitMs; week += interval * 7 * DAY_MS) {
      for (const o of offsets) if (week + o * DAY_MS >= first) yield week + o * DAY_MS;
    }
    return;
  }

  const monthDays = (y: number, m: number): number[] => {
    const last = daysInMonth(y, m);
    const at = (d: number) => Date.UTC(y, m - 1, d);
    let days = Array.from({ length: last }, (_, i) => i + 1);
    if (rule.byMonthDay?.length) days = days.filter((d) => rule.byMonthDay!.includes(d) || rule.byMonthDay!.includes(d - last - 1));
    if (byDay) {
      days = days.filter((d) => {
        const c = code(at(d));
        const nth = Math.ceil(d / 7);
        const fromEnd = -Math.ceil((last - d + 1) / 7);
        return byDay.some((b) => b === c || (b.endsWith(c) && b.length > 2 && [nth, fromEnd].includes(Number(b.slice(0, -2)))));
      });
    }
    if (!rule.byMonthDay?.length && !byDay) days = days.filter((d) => d === base.day);
    return days.map(at);
  };
  const pick = (days: number[]) => (rule.bySetPos?.length
    ? days.filter((_, i) => rule.bySetPos!.includes(i + 1) || rule.bySetPos!.includes(i - days.length))
    : days);
  const period = rule.freq === 'YEARLY' ? 366 * DAY_MS : 31 * DAY_MS;
  for (let n = skip(period, first); ; n += interval) {
    const y = rule.freq === 'YEARLY' ? base.year + n : base.year + Math.floor((base.month - 1 + n) / 12);
    const m = rule.freq === 'YEARLY' ? base.month : ((base.month - 1 + n) % 12) + 1;
    if (Date.UTC(y, rule.freq === 'YEARLY' ? 0 : m - 1, 1) > limitMs || y > 9999) return;
    const months = rule.freq === 'YEARLY' ? [...(rule.byMonth?.length ? rule.byMonth : [m])].sort((a, b) => a - b)
      : inMonth(Date.UTC(y, m - 1, 1)) ? [m] : [];
    for (const day of pick(months.flatMap((x) => monthDays(y, x)))) if (day >= first) yield day;
  }
}

// One instance of a repeating event that was moved, renamed or removed on
// its own (an iCalendar RECURRENCE-ID).
export interface OccurrenceOverride {
  recurrenceId: string;
  cancelled?: boolean;
  start?: string;
  end?: string;
  title?: string;
  location?: string;
}

// Occurrences with single-day changes applied. A moved instance counts by
// its new time, so one moved into the range from outside still shows.
export function applyOverrides(occurrences: Occurrence[], overrides: OccurrenceOverride[] | null | undefined, from: Date, to: Date): (Occurrence & { title?: string; location?: string })[] {
  if (!overrides?.length) return occurrences;
  const changed = new Set(overrides.map((o) => new Date(o.recurrenceId).getTime()));
  const kept: (Occurrence & { title?: string; location?: string })[] = occurrences.filter((o) => !changed.has(o.startUtc.getTime()));
  for (const o of overrides) {
    if (o.cancelled || !o.start || !o.end) continue;
    const startUtc = new Date(o.start);
    const endUtc = new Date(o.end);
    if (startUtc < to && endUtc > from) kept.push({ startUtc, endUtc, ...(o.title !== undefined ? { title: o.title } : {}), ...(o.location !== undefined ? { location: o.location } : {}) });
  }
  return kept.sort((a, b) => a.startUtc.getTime() - b.startUtc.getTime());
}

// The stored form of a rule. UNTIL is an ISO timestamp here; iCalendar text
// uses rruleToIcs.
export function rruleToString(rule: RecurrenceRule, until = rule.until): string {
  let s = `FREQ=${rule.freq}`;
  if ((rule.interval ?? 1) !== 1) s += `;INTERVAL=${rule.interval}`;
  if (rule.count !== undefined) s += `;COUNT=${rule.count}`;
  if (until !== undefined) s += `;UNTIL=${until}`;
  if (rule.byMonth?.length) s += `;BYMONTH=${rule.byMonth.join(',')}`;
  if (rule.byMonthDay?.length) s += `;BYMONTHDAY=${rule.byMonthDay.join(',')}`;
  if (rule.byDay?.length) s += `;BYDAY=${rule.byDay.map((d) => d.toUpperCase()).join(',')}`;
  if (rule.bySetPos?.length) s += `;BYSETPOS=${rule.bySetPos.join(',')}`;
  if (rule.weekStart && rule.weekStart !== 'MO') s += `;WKST=${rule.weekStart}`;
  return s;
}

export function rruleToIcs(rule: RecurrenceRule, allDay = false): string {
  return rruleToString(rule, rule.until === undefined ? undefined : formatIcsDate(new Date(rule.until), allDay));
}

export function rruleFromString(raw: string | null): RecurrenceRule | null {
  if (!raw) return null;
  const parts = Object.fromEntries(raw.split(';').map((kv) => {
    const i = kv.indexOf('=');
    return [kv.slice(0, i).toUpperCase(), kv.slice(i + 1)];
  }));
  const freq = (parts.FREQ ?? '').toUpperCase();
  if (!['DAILY', 'WEEKLY', 'MONTHLY', 'YEARLY'].includes(freq)) return null;
  const rule: RecurrenceRule = { freq: freq as RecurrenceFreq };
  if (parts.INTERVAL) rule.interval = Number(parts.INTERVAL);
  if (parts.COUNT) rule.count = Number(parts.COUNT);
  if (parts.UNTIL) rule.until = parts.UNTIL;
  if (parts.BYDAY) rule.byDay = parts.BYDAY.split(',');
  if (parts.BYMONTHDAY) rule.byMonthDay = parts.BYMONTHDAY.split(',').map(Number);
  if (parts.BYMONTH) rule.byMonth = parts.BYMONTH.split(',').map(Number);
  if (parts.BYSETPOS) rule.bySetPos = parts.BYSETPOS.split(',').map(Number);
  if (parts.WKST) rule.weekStart = parts.WKST;
  return rule;
}

export function escapeIcsText(value: string): string {
  return value.replace(/\\/g, '\\\\').replace(/\n/g, '\\n').replace(/;/g, '\\;').replace(/,/g, '\\,');
}

// A CN parameter value holding a colon, a semicolon or a quote cannot ride
// unquoted: the colon would end the parameter and start the property value
// early, moving the address, and the semicolon would start a new parameter.
// Quote it (a quote inside becomes an apostrophe, since a quoted parameter
// value has no escape for it). Other values keep the text-escaping the
// existing readers expect.
export function cnParam(value: string): string {
  return /[":;]/.test(value)
    ? `;CN="${value.replace(/"/g, "'")}"`
    : `;CN=${escapeIcsText(value)}`;
}

// Fold at 75 octets per RFC 5545, on code-point boundaries: folding by
// UTF-16 code units can split a surrogate pair, and a lone surrogate does
// not survive UTF-8 encoding, so an emoji at the boundary would be lost.
// Continuation lines carry one leading space, leaving 74 octets of payload.
export function foldLine(line: string): string {
  const encoder = new TextEncoder();
  if (encoder.encode(line).length <= 75) return line;
  const chunks: string[] = [];
  let current = '';
  let currentBytes = 0;
  let budget = 75;
  for (const ch of line) {
    const bytes = encoder.encode(ch).length;
    if (currentBytes + bytes > budget) {
      chunks.push(current);
      current = '';
      currentBytes = 0;
      budget = 74;
    }
    current += ch;
    currentBytes += bytes;
  }
  if (current) chunks.push(current);
  return chunks.join('\r\n ');
}

export function formatIcsDate(date: Date, allDay: boolean): string {
  const p = (n: number, l = 2) => String(n).padStart(l, '0');
  const ymd = `${p(date.getUTCFullYear(), 4)}${p(date.getUTCMonth() + 1)}${p(date.getUTCDate())}`;
  if (allDay) return ymd;
  return `${ymd}T${p(date.getUTCHours())}${p(date.getUTCMinutes())}${p(date.getUTCSeconds())}Z`;
}

export const unescapeIcs = (v: string) => v.replace(/\\([\\;,nN])/g, (_, c: string) => (c === 'n' || c === 'N' ? '\n' : c));

// Split a property parameter string (`;K=V;K2="v;still quoted"`) on the
// semicolons that separate parameters. A semicolon inside a quoted value
// belongs to that value, so splitting naively would hand a quoted display
// name's text to whichever parameter a later regex happens to match (a CN
// holding `;PARTSTAT=ACCEPTED` must not be read as the RSVP status).
function paramSegments(params: string): string[] {
  const out: string[] = [];
  let current = '';
  let inQuote = false;
  for (const ch of params) {
    if (ch === '"') inQuote = !inQuote;
    if (ch === ';' && !inQuote) {
      out.push(current);
      current = '';
    } else {
      current += ch;
    }
  }
  out.push(current);
  return out;
}

// One named parameter's raw value: the inside of the quotes for a quoted
// value, the bare token otherwise. Callers that historically text-unescaped
// a bare value (CN) do so themselves; quoted values are never escaped.
export function readParam(params: string, key: string): { value: string; quoted: boolean } | null {
  for (const segment of paramSegments(params)) {
    const eq = segment.indexOf('=');
    if (eq < 0 || segment.slice(0, eq).trim().toUpperCase() !== key) continue;
    const raw = segment.slice(eq + 1).trim();
    return raw.length >= 2 && raw.startsWith('"') && raw.endsWith('"')
      ? { value: raw.slice(1, -1), quoted: true }
      : { value: raw, quoted: false };
  }
  return null;
}

// Windows display names Outlook emits instead of IANA ids. Partial by design:
// anything unlisted is NOT guessed, it falls through to the UTC fallback with
// a warning (callers must surface evWarnings) rather than silently landing on
// the wrong hour.
const WINDOWS_TO_IANA: Record<string, string> = {
  'eastern standard time': 'America/New_York',
  'central standard time': 'America/Chicago',
  'mountain standard time': 'America/Denver',
  'pacific standard time': 'America/Los_Angeles',
  'alaskan standard time': 'America/Anchorage',
  'hawaiian standard time': 'Pacific/Honolulu',
  'atlantic standard time': 'America/Halifax',
  'newfoundland standard time': 'America/St_Johns',
  'gmt standard time': 'Europe/London',
  'w. europe standard time': 'Europe/Berlin',
  'central europe standard time': 'Europe/Budapest',
  'e. europe standard time': 'Europe/Chisinau',
  'russian standard time': 'Europe/Moscow',
  'arab standard time': 'Asia/Riyadh',
  'india standard time': 'Asia/Kolkata',
  'china standard time': 'Asia/Shanghai',
  'tokyo standard time': 'Asia/Tokyo',
  'aus eastern standard time': 'Australia/Sydney',
  'aus central standard time': 'Australia/Adelaide',
  'new zealand standard time': 'Pacific/Auckland',
  'utc': 'UTC',
};

export function resolveIcsTimeZone(raw: string): { iana: string | null; mapped: boolean } {
  const name = raw.trim();
  if (!name) return { iana: null, mapped: false };
  if (isValidTimeZone(name)) return { iana: name, mapped: false };
  const mapped = WINDOWS_TO_IANA[name.toLowerCase()];
  if (mapped && isValidTimeZone(mapped)) return { iana: mapped, mapped: true };
  return { iana: null, mapped: false };
}

export function parseIcsDate(value: string, params: string): { date: Date; allDay: boolean } | null {
  const m = value.match(/^(\d{4})(\d{2})(\d{2})(?:T(\d{2})(\d{2})(\d{2})?(Z)?)?$/);
  if (!m) return null;
  const [, ys, mos, ds, hs, mis, ss, z] = m;
  const y = Number(ys);
  const mo = Number(mos);
  const d = Number(ds);
  if (y > 9999 || mo < 1 || mo > 12 || d < 1 || d > 31) return null;
  if (hs === undefined) return { date: new Date(Date.UTC(y, mo - 1, d)), allDay: true };
  const h = Number(hs);
  const mi = Number(mis);
  const s = Number(ss ?? 0);
  if (h > 23 || mi > 59 || s > 60) return null;
  if (z) return { date: new Date(Date.UTC(y, mo - 1, d, h, mi, s)), allDay: false };
  const tz = readParam(params, 'TZID')?.value;
  if (tz) {
    const resolved = resolveIcsTimeZone(tz);
    if (resolved.iana) {
      const guess = Date.UTC(y, mo - 1, d, h, mi, s);
      const first = guess - zoneOffsetMs(guess, resolved.iana);
      return { date: new Date(guess - zoneOffsetMs(first, resolved.iana)), allDay: false };
    }
  }
  // Unknown TZID (a Windows display name outside the map) or no zone: read as
  // UTC rather than guessing the reader's locale. The caller attaches a
  // warning so the importer shows the hour may need checking.
  return { date: new Date(Date.UTC(y, mo - 1, d, h, mi, s)), allDay: false, };
}

export function parseRruleSubset(value: string): { rule: RecurrenceRule | null; unsupported: string | null } {
  const parts = Object.fromEntries(value.split(';').map((kv) => {
    const i = kv.indexOf('=');
    return [kv.slice(0, i).toUpperCase(), kv.slice(i + 1)];
  }));
  const freq = (parts.FREQ ?? '').toUpperCase();
  if (!['DAILY', 'WEEKLY', 'MONTHLY', 'YEARLY'].includes(freq)) {
    return { rule: null, unsupported: `RRULE FREQ=${parts.FREQ ?? '(missing)'}` };
  }
  for (const k of Object.keys(parts)) {
    if (!['FREQ', 'INTERVAL', 'COUNT', 'UNTIL', 'BYDAY', 'BYMONTHDAY', 'BYMONTH', 'BYSETPOS', 'WKST'].includes(k)) {
      return { rule: null, unsupported: `RRULE ${k}` };
    }
  }
  const { UNTIL, ...rest } = parts;
  const rule = rruleFromString(Object.entries(rest).map(([k, v]) => `${k}=${String(v).toUpperCase()}`).join(';'))!;
  if (UNTIL !== undefined) {
    const parsed = parseIcsDate(UNTIL.trim(), '');
    if (!parsed) return { rule: null, unsupported: 'RRULE UNTIL (unparseable date)' };
    // A date-only UNTIL includes that whole day.
    rule.until = new Date(parsed.date.getTime() + (parsed.allDay ? DAY_MS - 1000 : 0)).toISOString();
  }
  const problem = validateRecurrenceRule(rule)[0];
  if (problem) return { rule: null, unsupported: `RRULE (${problem})` };
  return { rule, unsupported: null };
}
