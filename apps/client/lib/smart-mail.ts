import { toZonedTime } from 'date-fns-tz';
import { atomWithStorage } from 'jotai/utils';

export const features = {
  briefing: ['Daily briefing', 'See priorities and upcoming deadlines.'],
  inbox: ['Smart inbox', 'Group threads by who needs to reply.'],
  follow: ['Smart follow-ups', 'Prepare a draft after three days without a reply.'],
  promises: ['Commitment tracking', 'Turn promises in Sent into reminders.'],
  lists: ['Smart unsubscribe', 'Find newsletters you rarely read.'],
  style: ['Personal writing style', 'Use the style you teach OpenMayl in Smart → Writing style.'],
  proof: ['AI proofreading', 'Check your draft manually or pause for review when you press Send.'],
} as const;
export type Feature = keyof typeof features;
export const keys = Object.keys(features) as Feature[];
export type Mode = 'off' | 'manual' | 'auto';
export type ProfileScope = 'apple' | 'cloud';
export type Modes = Partial<Record<Feature, Mode>>;
export const preferences = atomWithStorage<Record<string, Modes>>(
  'emayl.smart.modes.v1',
  {},
  undefined,
  { getOnInit: true },
);
export const profiles = atomWithStorage<Record<string, string>>(
  'emayl.smart.style.v1',
  {},
  undefined,
  { getOnInit: true },
);
export const mode = (prefs: Modes, key: Feature): Mode =>
  prefs[key] === 'auto' ? 'auto' : prefs[key] === 'off' ? 'off' : 'manual';

export function featureMode(
  all: Record<string, Modes>,
  account: string,
  scope: ProfileScope,
  key: Feature,
): Mode {
  const scoped = all[scope + ':' + account];
  if (scoped?.[key] !== undefined) return mode(scoped, key);
  const legacy = mode(all[account] ?? {}, key);
  // A pre-split preference is not consent for unattended cloud requests.
  return scope === 'cloud' && legacy === 'auto' && (key === 'proof' || key === 'style')
    ? 'manual'
    : legacy;
}

export type Sample = {
  id: string;
  message: string;
  from: string;
  name?: string;
  subject: string;
  time: string;
  body: string;
  to?: string;
  recipient?: string;
  messageId?: string;
  references?: string;
  unread: boolean;
  important: boolean;
  list: boolean;
  host?: string;
};
export const day = 86400000;
export function ownText(s: string) {
  return s
    .split(/(?:^|\n)(?:>+|On .{1,300} wrote:|From: |-{2,}\s*Original Message|--\s*\n)/im)[0]
    .trim();
}
const asks =
  /\?|\b(please (?:send|confirm|advise|review|let|provide|share|respond)|let me know|could you|can you|would you|action required|awaiting your|looking forward to hearing|need your)\b/i;
const receipt =
  /\b(receipt|invoice|order confirmation|payment (?:received|successful)|purchase confirmation|billing statement)\b/i;
const automatic = /no[-_.]?reply|do[-_.]?not[-_.]?reply|mailer-daemon/i;
export function category(m: Sample, sent: boolean) {
  const text = m.subject + ' ' + ownText(m.body);
  if (sent) return m.to && !automatic.test(m.to) && asks.test(text) ? 'Waiting on' : 'FYI';
  if (receipt.test(m.subject)) return 'Receipts';
  if (!m.list && !automatic.test(m.from) && asks.test(text)) return 'Needs reply';
  return 'FYI';
}
/** Who still owes you an answer: your last word asked for one, this past month. */
export function waitingOn(rows: Sample[], own: string[], now = Date.now()) {
  const mine = new Set(own.map((a) => a.toLowerCase()));
  return rows
    .filter((r) => mine.has(r.from.toLowerCase()) && r.to && !mine.has(r.to.toLowerCase()))
    .filter((r) => now - Date.parse(r.time) < 30 * day && category(r, true) === 'Waiting on')
    .sort((a, b) => Date.parse(b.time) - Date.parse(a.time))
    .map((r) => ({ id: r.id, email: r.to!, name: r.recipient?.trim() || r.to!, subject: r.subject }));
}
export function commitment(m: Sample) {
  return ownText(m.body)
    .split(/(?<=[.!?])\s+|\n/)
    .find((line) =>
      /\b(?:i|we)(?:['’]ll| will| am going to| promise to)\s+(?:send|share|check|review|prepare|forward|finish|confirm|deliver|call|get back|follow up|update|submit|book|provide|follow through|pay|reply)\b/i.test(
        line,
      ),
    )
    ?.slice(0, 240);
}
export function deadline(text: string) {
  return text.match(
    /\b(?:due|before|by|deadline[: ]*)\s*(?:on )?(?:today|tomorrow|tonight|end of (?:day|week)|(?:next |this )?(?:mon|tues|wednes|thurs|fri|satur|sun)day|\d{4}-\d\d-\d\d|(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|jun(?:e)?|jul(?:y)?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\.? (?:0?[1-9]|[12]\d|3[01])\b|\d{1,2}[:.]\d\d\s*(?:am|pm)?)/i,
  )?.[0];
}
export function localDate(date = new Date()) {
  return [
    date.getFullYear(),
    String(date.getMonth() + 1).padStart(2, '0'),
    String(date.getDate()).padStart(2, '0'),
  ].join('-');
}
/**
 * Suggested reminder as a wall-clock `yyyy-MM-ddTHH:mm` in `timeZone` (the
 * system zone when omitted).
 */
export function reminderDate(text: string, sent: string, now = new Date(), timeZone?: string) {
  // A Date whose local fields read as the wall clock in `timeZone`, so the
  // arithmetic below works in that zone.
  const wall = (d: Date) => (timeZone ? toZonedTime(d, timeZone) : d);
  const date = wall(new Date(sent));
  now = wall(now);
  const when = (
    deadline(text) ??
    text.match(
      /\b(?:today|tomorrow|(?:next |this )?(?:mon|tues|wednes|thurs|fri|satur|sun)day)\b/i,
    )?.[0] ??
    ''
  ).toLowerCase();
  const weekday = [
    'sunday',
    'monday',
    'tuesday',
    'wednesday',
    'thursday',
    'friday',
    'saturday',
  ].findIndex((d) => when.includes(d));
  const iso = when.match(/\d{4}-\d\d-\d\d/)?.[0];
  if (iso) date.setTime(new Date(iso + 'T09:00').getTime());
  else if (weekday >= 0)
    date.setDate(
      date.getDate() + ((weekday - date.getDay() + 7) % 7 || (when.includes('next') ? 7 : 0)),
    );
  else if (when.includes('tomorrow')) date.setDate(date.getDate() + 1);
  else if (!when) date.setTime(now.getTime() + day);
  date.setHours(9, 0, 0, 0);
  if (!(date > now)) date.setTime(now.getTime() + 3600000);
  return (
    localDate(date) +
    'T' +
    String(date.getHours()).padStart(2, '0') +
    ':' +
    String(date.getMinutes()).padStart(2, '0')
  );
}
export function newsletters(samples: Sample[]) {
  const groups = new Map<string, Sample[]>();
  for (const m of samples)
    if (m.list) {
      const key = m.from.toLowerCase();
      groups.set(key, [...(groups.get(key) ?? []), m]);
    }
  return [...groups.values()]
    .map((group) => ({
      item: group.find((m) => m.host) ?? group[0],
      count: group.length,
      unread: group.filter((m) => m.unread).length,
    }))
    .filter((g) => g.count >= 2 && g.unread / g.count >= 0.6)
    .sort((a, b) => b.unread - a.unread);
}
export function learnStyle(examples: string[]) {
  const lines = examples.map(ownText).filter(Boolean);
  if (!lines.length) return '';
  const all = lines.join('\n');
  const words = all.split(/\s+/).length;
  const vocabulary = [
    'thanks',
    'thank you',
    'appreciate',
    'please',
    'happy to',
    'cheers',
    'kind regards',
    'best regards',
    'sounds good',
    'let me know',
    'great',
    'absolutely',
    'looking forward',
  ]
    .filter((w) => new RegExp('\\b' + w + '\\b', 'i').test(all))
    .slice(0, 5);
  const greeting = lines.map((l) => l.match(/^(hey|hi|hello|dear)\b/i)?.[1]).find(Boolean);
  const closing = all.match(
    /(?:^|\n)(best regards|kind regards|cheers|thanks|best|regards|sincerely)[,!]?\s*$/im,
  )?.[1];
  return [
    words / lines.length < 65 ? 'Keep it concise.' : 'Use a measured, detailed style.',
    /\b(hey|yep|gonna|awesome|thanks)\b|['’](m|re|ll|ve)\b/i.test(all)
      ? 'Conversational tone.'
      : 'Use a formal tone.',
    greeting && 'Open with “' + greeting + '”.',
    closing && 'Close with “' + closing + '”.',
    'Aim for ' +
      Math.max(
        1,
        Math.round(lines.reduce((n, t) => n + t.split(/\n\s*\n/).length, 0) / lines.length),
      ) +
      ' paragraphs.',
    vocabulary.length && 'Preferred phrases when appropriate: ' + vocabulary.join(', ') + '.',
    !all.includes('!') && 'Avoid exclamation marks.',
  ]
    .filter(Boolean)
    .join(' ');
}
export function followDraft(m: Sample, style = '') {
  const first = m.recipient?.split(/\s+/)[0];
  const greeting = style.match(/Open with “([a-z]+)”/i)?.[1] ?? 'Hi';
  const close = style.match(/Close with “([a-z ]+)”/i)?.[1] ?? 'Thanks';
  return (
    greeting +
    (first ? ' ' + first : '') +
    ',\n\nHave you had a chance to look at my last message?\n\n' +
    close +
    ','
  );
}
export function reviewDecision(
  automatic: boolean,
  running: boolean,
  draft: { body: string },
  checked: string,
) {
  if (running) return 'wait';
  if (!automatic || !draft.body.trim() || checked === JSON.stringify(draft)) return 'send';
  return 'review';
}
