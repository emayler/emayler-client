import { formatInTimeZone } from 'date-fns-tz';
import { zonedWallClockToDate } from './timezones';

export type SchedulePresetId = 'tomorrowMorning' | 'mondayMorning';
export interface SchedulePreset {
  id: SchedulePresetId;
  at: Date;
}

const MORNING = '08:00';
const MAX_AHEAD_MS = 365 * 24 * 3600 * 1000;

/** Adds whole days to a `yyyy-MM-dd` calendar date (no timezone involved). */
function addDays(date: string, days: number): string {
  const [y, m, d] = date.split('-').map(Number);
  return new Date(Date.UTC(y, m - 1, d + days)).toISOString().slice(0, 10);
}

/** 8:00 on a calendar day in `timeZone`; 9:00 if that wall time doesn't exist (DST gap). */
function morningOn(date: string, timeZone: string): Date | null {
  return zonedWallClockToDate(date, MORNING, timeZone) ?? zonedWallClockToDate(date, '09:00', timeZone);
}

/** Send-later presets, computed in the mail timezone. Always strictly in the future. */
export function schedulePresets(now: Date, timeZone: string): SchedulePreset[] {
  const today = formatInTimeZone(now, timeZone, 'yyyy-MM-dd');
  const isoWeekday = Number(formatInTimeZone(now, timeZone, 'i')); // 1 = Monday
  const daysToMonday = ((8 - isoWeekday) % 7) || 7; // a Monday asks for next week's
  const out: SchedulePreset[] = [];
  const tomorrow = morningOn(addDays(today, 1), timeZone);
  if (tomorrow) out.push({ id: 'tomorrowMorning', at: tomorrow });
  const monday = morningOn(addDays(today, daysToMonday), timeZone);
  // Tomorrow IS Monday: one preset is enough.
  if (monday && monday.getTime() !== tomorrow?.getTime()) out.push({ id: 'mondayMorning', at: monday });
  return out.filter((preset) => preset.at.getTime() > now.getTime());
}

/** A chosen send time must be in the future and within a year (the engine's bounds). */
export function validScheduleTime(at: Date, now: Date): boolean {
  const delta = at.getTime() - now.getTime();
  return Number.isFinite(delta) && delta > 0 && delta <= MAX_AHEAD_MS;
}
