import { describe, expect, it } from 'vitest';
import { schedulePresets, validScheduleTime } from './schedule-send';

const iso = (d: Date) => d.toISOString();

describe('schedulePresets', () => {
  it('uses 8:00 in the mail timezone, not the machine timezone', () => {
    // Wed 2026-12-16 15:00 UTC = 08:00 in Denver (MST, -7).
    const now = new Date('2026-12-16T15:00:00Z');
    const [tomorrow, monday] = schedulePresets(now, 'America/Denver');
    expect(tomorrow.id).toBe('tomorrowMorning');
    expect(iso(tomorrow.at)).toBe('2026-12-17T15:00:00.000Z'); // Thu 08:00 MST
    expect(monday.id).toBe('mondayMorning');
    expect(iso(monday.at)).toBe('2026-12-21T15:00:00.000Z'); // Mon 08:00 MST
    const [tokyo] = schedulePresets(now, 'Asia/Tokyo');
    expect(iso(tokyo.at)).toBe('2026-12-17T23:00:00.000Z'); // already Thu 00:00 in Tokyo: tomorrow is Fri 08:00 JST
  });

  it('uses the zone calendar day near midnight', () => {
    // 2026-12-17 03:00 UTC is still Wed 20:00 in Denver: tomorrow is Thursday there.
    const [tomorrow] = schedulePresets(new Date('2026-12-17T03:00:00Z'), 'America/Denver');
    expect(iso(tomorrow.at)).toBe('2026-12-17T15:00:00.000Z');
  });

  it('on a Monday, Monday morning means next week', () => {
    const presets = schedulePresets(new Date('2026-12-21T20:00:00Z'), 'UTC'); // Monday
    expect(presets.map((p) => iso(p.at))).toEqual([
      '2026-12-22T08:00:00.000Z',
      '2026-12-28T08:00:00.000Z',
    ]);
  });

  it('on a Sunday, tomorrow is Monday: one preset', () => {
    const presets = schedulePresets(new Date('2026-12-20T20:00:00Z'), 'UTC'); // Sunday
    expect(presets.map((p) => p.id)).toEqual(['tomorrowMorning']);
    expect(iso(presets[0].at)).toBe('2026-12-21T08:00:00.000Z');
  });

  it('follows DST: 8:00 after spring-forward is a different UTC hour', () => {
    // Sat 2027-03-13 12:00 UTC in Denver (MST); Sunday 03-14 8:00 is MDT (-6).
    const [tomorrow] = schedulePresets(new Date('2027-03-13T19:00:00Z'), 'America/Denver');
    expect(iso(tomorrow.at)).toBe('2027-03-14T14:00:00.000Z');
  });

  it('every preset is in the future', () => {
    const now = new Date('2026-12-19T23:59:59Z');
    for (const p of schedulePresets(now, 'Pacific/Kiritimati')) expect(p.at.getTime()).toBeGreaterThan(now.getTime());
  });
});

describe('validScheduleTime', () => {
  const now = new Date('2026-12-19T12:00:00Z');
  it('rejects the past and now', () => {
    expect(validScheduleTime(new Date('2026-12-19T11:59:59Z'), now)).toBe(false);
    expect(validScheduleTime(now, now)).toBe(false);
  });
  it('accepts a future time within a year, rejects further', () => {
    expect(validScheduleTime(new Date('2026-12-19T12:00:01Z'), now)).toBe(true);
    expect(validScheduleTime(new Date('2027-12-19T12:00:00Z'), now)).toBe(true);
    expect(validScheduleTime(new Date('2028-01-19T12:00:00Z'), now)).toBe(false);
    expect(validScheduleTime(new Date('invalid'), now)).toBe(false);
  });
});
