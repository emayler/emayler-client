// What the calendar page and the sidebar share.
import { atom } from 'jotai';
import { atomWithStorage } from 'jotai/utils';
import type { Collection } from '@/lib/dav/client';
import type { Occurrence } from '@/lib/dav/calendar';
import { today, type CalendarView } from './dates';

export const viewAtom = atomWithStorage<CalendarView>('emayl.calendar.view', 'week', undefined, { getOnInit: true });
export const hiddenAtom = atomWithStorage<string[]>('emayl.calendar.hidden', [], undefined, { getOnInit: true });
/** The event to show when the calendar opens, picked in the side panel. */
export const openingAtom = atom<Occurrence | null>(null);
/** The chosen day: the views show what surrounds it. */
export const dayAtom = atom(today());

const COLORS = ['#7ea0c9', '#cf9a6f', '#679d8f', '#a58bbd', '#c98686'];
/** Its own colour, or a steady one of ours. */
export const colorOf = (c: Collection): string =>
  c.color ?? COLORS[[...c.url].reduce((n, ch) => (n * 31 + ch.charCodeAt(0)) >>> 0, 0) % COLORS.length]!;

export const calendarsOf = (collections: Collection[]): Collection[] =>
  collections.filter((c) => c.kind === 'calendars').sort((a, b) => a.account.localeCompare(b.account) || a.name.localeCompare(b.name));
