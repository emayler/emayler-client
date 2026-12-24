import { useEffect } from 'react';
import { fmtTimes, format, sameDay } from '@/components/calendar/dates';
import { dueReminders } from '@/lib/dav/calendar';
import { call, davState, syncDav } from '@/lib/dav/store';
import { m } from '@/paraglide/messages';

const EVERY = 5 * 60_000;

/** Keeps calendars and contacts up to date and shows event reminders. */
export function DavSync() {
  useEffect(() => {
    let last = Date.now();
    void syncDav();
    const again = () => {
      last = Date.now();
      void syncDav();
    };
    const back = () => { if (Date.now() - last > 60_000) again(); };
    const timer = setInterval(again, EVERY);
    window.addEventListener('focus', back);

    let checked = new Date();
    const remind = setInterval(() => {
      const now = new Date();
      for (const o of dueReminders(davState().collections, checked, now)) {
        const when = o.event.allDay ? m['common.calendar.allDay']() : fmtTimes(o.start, o.end);
        const day = sameDay(o.start, now) ? '' : `${format(o.start, { weekday: 'long', month: 'long', day: 'numeric' })}, `;
        void call('event_alert', {
          title: o.title || m['common.calendar.untitled'](), body: [day + when, o.location].filter(Boolean).join(' · '), hidden: m['common.calendar.reminder'](),
        }).catch(() => undefined);
      }
      checked = now;
    }, 30_000);
    return () => {
      clearInterval(timer);
      clearInterval(remind);
      window.removeEventListener('focus', back);
    };
  }, []);
  return null;
}
