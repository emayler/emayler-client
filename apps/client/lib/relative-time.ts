/**
 * "just now" / "5 minutes ago" / "2 hours ago" / "3 days ago" for a past
 * instant. Wording beyond "just now" comes from Intl, so it follows the
 * given locale; the exact time belongs in a tooltip.
 */
export function formatAgo(then: number, now: number, locale: string, justNow: string): string {
  const seconds = Math.max(0, Math.round((now - then) / 1000));
  if (seconds < 45) return justNow;
  let rtf: Intl.RelativeTimeFormat;
  try {
    rtf = new Intl.RelativeTimeFormat(locale, { numeric: 'auto' });
  } catch {
    rtf = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });
  }
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return rtf.format(-minutes, 'minute');
  const hours = Math.round(minutes / 60);
  if (hours < 24) return rtf.format(-hours, 'hour');
  return rtf.format(-Math.round(hours / 24), 'day');
}
