// Date helpers for the calendar: plain Date and Intl, in the app's language.
import { rruleFromString } from '@/lib/dav/ics';
import { getLocale } from '@/paraglide/runtime';
import { m } from '@/paraglide/messages';

export type CalendarView = 'day' | 'week' | 'month' | 'schedule';

/** The app's language, with the Mac's own region when it is the same one. */
export function dateLocale(): string {
  const app = getLocale().replace('_', '-');
  return navigator.language.split('-')[0] === app.split('-')[0] ? navigator.language : app;
}
const formats = new Map<string, Intl.DateTimeFormat>();
export function format(d: Date, options: Intl.DateTimeFormatOptions): string {
  const key = dateLocale() + JSON.stringify(options);
  let f = formats.get(key);
  if (!f) formats.set(key, (f = new Intl.DateTimeFormat(dateLocale(), options)));
  return f.format(d);
}

/** 0 is Sunday. */
export function weekStart(): number {
  try {
    const l = new Intl.Locale(dateLocale()) as Intl.Locale & { getWeekInfo?: () => { firstDay: number }; weekInfo?: { firstDay: number } };
    return (l.getWeekInfo?.() ?? l.weekInfo)!.firstDay % 7;
  } catch {
    return 1;
  }
}

export const startOfDay = (d: Date): Date => new Date(d.getFullYear(), d.getMonth(), d.getDate());
export const today = (): Date => startOfDay(new Date());
export function addDays(d: Date, n: number): Date {
  const x = new Date(d);
  x.setDate(x.getDate() + n);
  return x;
}
export const sameDay = (a: Date, b: Date): boolean => +startOfDay(a) === +startOfDay(b);
export const weekOf = (d: Date): Date => addDays(startOfDay(d), -((d.getDay() - weekStart() + 7) % 7));

const pad = (n: number) => String(n).padStart(2, '0');
export const toInputDate = (d: Date): string => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
export const toInputTime = (d: Date): string => `${pad(d.getHours())}:${pad(d.getMinutes())}`;
export function fromInput(date: string, time = '00:00'): Date | null {
  const d = new Date(`${date}T${time}`);
  return Number.isNaN(+d) ? null : d;
}

export const fmtTime = (d: Date): string => format(d, { hour: 'numeric', minute: '2-digit' });
export const fmtLongDate = (d: Date): string => format(d, { weekday: 'long', month: 'long', day: 'numeric' });
export const fmtMonth = (d: Date): string => format(d, { month: 'long', year: 'numeric' });
export const fmtWeekday = (d: Date, weekday: 'short' | 'narrow'): string => format(d, { weekday });
export function fmtRange(from: Date, to: Date, options: Intl.DateTimeFormatOptions): string {
  return new Intl.DateTimeFormat(dateLocale(), options).formatRange(from, to);
}
export const fmtTimes = (from: Date, to: Date): string => sameDay(from, to)
  ? fmtRange(from, to, { hour: 'numeric', minute: '2-digit' })
  : fmtRange(from, to, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
/** Day and time of an event in words. All-day ends are kept as the day after. */
export function formatWhen({ start, end, allDay }: { start: Date; end: Date; allDay: boolean }): string {
  if (allDay) {
    const plain = (d: Date) => new Date(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate());
    const [first, last] = [plain(start), addDays(plain(end), -1)];
    return sameDay(first, last) ? fmtLongDate(first) : fmtRange(first, last, { weekday: 'short', month: 'long', day: 'numeric' });
  }
  return sameDay(start, end) ? `${fmtLongDate(start)}, ${fmtTimes(start, end)}` : fmtTimes(start, end);
}
export const fmtWeek = (from: Date): string => fmtRange(from, addDays(from, 6), { day: 'numeric', month: 'long', year: 'numeric' });

/** "15 minutes", "1 hour", "2 days". */
/** "45 minutes", "1 hour 45 minutes", "3 days". */
export function fmtSpan(minutes: number): string {
  const parts = ([['day', Math.floor(minutes / 1440)], ['hour', Math.floor(minutes / 60) % 24], ['minute', minutes % 60]] as const)
    .filter(([, n]) => n > 0)
    .map(([unit, n]) => new Intl.NumberFormat(dateLocale(), { style: 'unit', unit, unitDisplay: 'long' }).format(n));
  return new Intl.ListFormat(dateLocale(), { type: 'unit', style: 'narrow' }).format(parts);
}

export function stepBy(d: Date, view: CalendarView, by: 1 | -1): Date {
  if (view === 'day') return addDays(d, by);
  if (view !== 'month') return addDays(d, by * 7);
  const last = new Date(d.getFullYear(), d.getMonth() + by + 1, 0).getDate();
  return new Date(d.getFullYear(), d.getMonth() + by, Math.min(d.getDate(), last));
}

/** The days a view shows. */
export function daysOf(view: CalendarView, d: Date): Date[] {
  const run = (from: Date, n: number) => Array.from({ length: n }, (_, i) => addDays(from, i));
  if (view === 'day') return [startOfDay(d)];
  if (view !== 'month') return run(weekOf(d), 7);
  const from = weekOf(new Date(d.getFullYear(), d.getMonth(), 1));
  const last = new Date(d.getFullYear(), d.getMonth() + 1, 0);
  return run(from, Math.ceil(Math.round((+last - +from) / 86_400_000 + 1) / 7) * 7);
}

const FREQ = { DAILY: () => m['common.calendar.daily'](), WEEKLY: () => m['common.calendar.weekly'](), MONTHLY: () => m['common.calendar.monthly'](), YEARLY: () => m['common.calendar.yearly']() };
const DAYS = ['SU', 'MO', 'TU', 'WE', 'TH', 'FR', 'SA'];

/** A repeat rule in words. Rules this app does not offer read as "Custom". */
export function fmtRepeat(rrule: string | null): string {
  const rule = rrule ? rruleFromString(rrule) : null;
  if (!rrule || !rule) return '';
  const part = (name: string) => new RegExp(`(?:^|[;:])${name}=([^;]+)`).exec(rrule)?.[1] ?? '';
  const plain = !/(BYSETPOS|BYMONTHDAY|BYMONTH|BYYEARDAY|BYWEEKNO)=/.test(rrule) && (part('INTERVAL') || '1') === '1';
  const days = part('BYDAY').split(',').filter(Boolean);
  const named = days.every((d) => DAYS.includes(d));
  let text = plain && named ? FREQ[part('FREQ') as keyof typeof FREQ]?.() ?? m['common.calendar.custom']() : m['common.calendar.custom']();
  // 4 January 2026 is a Sunday.
  if (plain && named && days.length) text += ` · ${days.map((d) => fmtWeekday(new Date(2026, 0, 4 + DAYS.indexOf(d)), 'short')).join(', ')}`;
  const until = /^(\d{4})(\d{2})(\d{2})/.exec(part('UNTIL'));
  if (until) text += ` · ${m['common.calendar.until']({ date: format(new Date(+until[1]!, +until[2]! - 1, +until[3]!), { dateStyle: 'medium' }) })}`;
  if (part('COUNT')) text += ` · ×${part('COUNT')}`;
  return text;
}
