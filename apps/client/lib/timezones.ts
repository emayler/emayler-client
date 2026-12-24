import { formatInTimeZone, fromZonedTime } from 'date-fns-tz';
import { useSyncExternalStore } from 'react';

let preference = 'auto';
const listeners = new Set<() => void>();

export function setMailTimezone(value?: string) {
  const next = value && isValidTimezone(value) ? value : 'auto';
  if (next === preference) return;
  preference = next;
  listeners.forEach((listener) => listener());
}
export const getMailTimezone = () => preference === 'auto' ? getBrowserTimezone() : preference;

export const subscribeMailTimezone = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

/**
 * The effective mail timezone, re-rendering the caller whenever the setting
 * changes. Components that show dates call this so visible times update
 * without a reload (the formatters read the same value).
 */
export const useMailTimezone = () =>
  useSyncExternalStore(subscribeMailTimezone, getMailTimezone, getMailTimezone);

export const getBrowserTimezone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;

/** Any identifier the engine's formatter accepts, aliases included (`Asia/Kolkata`). */
export const isValidTimezone = (timezone: string) => {
  try {
    new Intl.DateTimeFormat('en-US', { timeZone: timezone });
    return true;
  } catch {
    return false;
  }
};

/**
 * Turns a wall-clock date (`yyyy-MM-dd`) and time (`HH:mm`) in `timeZone` into
 * the instant it names. Returns null for unparseable input and for times that
 * do not exist in that zone (the spring-forward gap), which `fromZonedTime`
 * would otherwise silently move an hour earlier.
 */
export function zonedWallClockToDate(date: string, time: string, timeZone: string): Date | null {
  try {
    const zone = isValidTimezone(timeZone) ? timeZone : 'UTC';
    const wall = `${date}T${time}`;
    const instant = fromZonedTime(wall, zone);
    if (Number.isNaN(instant.getTime())) return null;
    return formatInTimeZone(instant, zone, "yyyy-MM-dd'T'HH:mm") === wall.slice(0, 16)
      ? instant
      : null;
  } catch {
    return null;
  }
}
