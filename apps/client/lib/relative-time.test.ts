import { describe, expect, it } from 'vitest';
import { formatAgo } from './relative-time';

const now = Date.UTC(2026, 0, 5, 12, 0, 0);

describe('formatAgo', () => {
  it('says just now for the first moments', () => {
    expect(formatAgo(now - 5_000, now, 'en', 'just now')).toBe('just now');
    expect(formatAgo(now + 5_000, now, 'en', 'just now')).toBe('just now');
  });
  it('steps through minutes, hours and days', () => {
    expect(formatAgo(now - 5 * 60_000, now, 'en', 'just now')).toBe('5 minutes ago');
    expect(formatAgo(now - 3 * 3_600_000, now, 'en', 'just now')).toBe('3 hours ago');
    expect(formatAgo(now - 2 * 86_400_000, now, 'en', 'just now')).toBe('2 days ago');
  });
  it('follows the locale and survives an unknown one', () => {
    expect(formatAgo(now - 5 * 60_000, now, 'de', 'gerade eben')).toBe('vor 5 Minuten');
    expect(formatAgo(now - 5 * 60_000, now, 'xx-invalid-locale-!', 'now')).toBe('5 minutes ago');
  });
});
