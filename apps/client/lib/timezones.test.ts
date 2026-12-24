import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  getMailTimezone,
  isValidTimezone,
  setMailTimezone,
  subscribeMailTimezone,
  zonedWallClockToDate,
} from './timezones';
import { dayLabel, formatClock, formatDate, formatDateTime, formatListDate, listTime } from './utils';

afterEach(() => setMailTimezone('auto'));

describe('mail timezone store', () => {
  it('notifies subscribers only when the effective setting changes', () => {
    const listener = vi.fn();
    const stop = subscribeMailTimezone(listener);
    setMailTimezone('UTC');
    setMailTimezone('UTC');
    expect(listener).toHaveBeenCalledTimes(1);
    expect(getMailTimezone()).toBe('UTC');
    setMailTimezone('not/a-zone');
    expect(listener).toHaveBeenCalledTimes(2);
    expect(getMailTimezone()).toBe(Intl.DateTimeFormat().resolvedOptions().timeZone);
    stop();
    setMailTimezone('UTC');
    expect(listener).toHaveBeenCalledTimes(2);
  });

  it('already-formatted values change as soon as the setting does', () => {
    const at = '2024-01-05T23:30:00Z';
    // A re-render after the notification must see the new zone.
    const rendered: string[] = [];
    const stop = subscribeMailTimezone(() => rendered.push(formatDateTime(at)));
    setMailTimezone('UTC');
    setMailTimezone('Pacific/Auckland');
    stop();
    expect(rendered).toHaveLength(2);
    expect(rendered[0]).toContain('11:30');
    expect(rendered[1]).toContain('12:30');
    expect(rendered[0]).not.toBe(rendered[1]);
  });

  it('formats retry times, Date inputs and cached list dates in the chosen zone', () => {
    const at = new Date('2020-03-10T23:30:00Z');
    setMailTimezone('UTC');
    expect(formatClock(at)).toBe('11:30 PM');
    expect(formatDate(at)).toContain('11:30 PM');
    const old = '2020-03-10T23:30:00Z';
    const utc = formatListDate(old);
    setMailTimezone('Pacific/Kiritimati');
    expect(formatClock(at)).toBe('1:30 PM');
    expect(formatDate(at)).toContain('01:30 PM');
    // Cached list dates are keyed by timezone: still correct after the switch.
    expect(formatListDate(old)).toBe(formatDate(old));
    expect(utc).toBe('03/10/20');
    expect(formatListDate(old)).toBe('03/11/20');
  });
});

describe('timezone validity and wall-clock conversion', () => {
  it('accepts identifiers the formatter accepts, aliases included', () => {
    for (const zone of ['UTC', 'Asia/Kolkata', 'Europe/Kyiv', 'Etc/UTC', 'America/Argentina/Buenos_Aires']) {
      expect(isValidTimezone(zone)).toBe(true);
    }
    for (const zone of ['', 'not/a-zone', 'auto']) expect(isValidTimezone(zone)).toBe(false);
    setMailTimezone('Asia/Kolkata');
    expect(getMailTimezone()).toBe('Asia/Kolkata');
  });

  it('reads a wall-clock time in the given zone and rejects DST-gap and bad input', () => {
    expect(zonedWallClockToDate('2026-12-20', '09:00', 'America/New_York')?.toISOString()).toBe(
      '2026-12-20T14:00:00.000Z',
    );
    expect(zonedWallClockToDate('2026-03-08', '02:30', 'America/New_York')).toBeNull();
    expect(zonedWallClockToDate('2026-03-08', '03:30', 'America/New_York')?.toISOString()).toBe(
      '2026-03-08T07:30:00.000Z',
    );
    expect(zonedWallClockToDate('', '09:00', 'UTC')).toBeNull();
    expect(zonedWallClockToDate('2026-12-20', '09:00', 'bogus')?.toISOString()).toBe(
      '2026-12-20T09:00:00.000Z',
    );
  });
});

it('heads the list by day and shortens times as mail gets older', () => {
  const ago = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString();
  expect(dayLabel(ago(0), 'en')).toBe('Today');
  expect(dayLabel(ago(1), 'en')).toBe('Yesterday');
  expect(dayLabel(ago(1), 'de')).toBe('Gestern');
  expect(dayLabel(ago(4), 'en')).toMatch(/day$/);
  expect(dayLabel('2020-03-11T12:00:00Z', 'en')).toBe('March 11, 2020');
  expect(dayLabel('nope', 'en')).toBe('');
  expect(listTime(ago(1), 'en')).toMatch(/\d:\d\d/);
  expect(listTime(ago(4), 'en')).toMatch(/^[A-Z][a-z]{2}$/);
  expect(listTime('2020-03-11T12:00:00Z', 'en')).toBe('3/11/20');
});
