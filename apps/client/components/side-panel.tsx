import { useQuery } from '@tanstack/react-query';
import { useAtom, useAtomValue, useSetAtom } from 'jotai';
import { atomWithStorage } from 'jotai/utils';
import { PanelRight } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { Link, useLocation } from 'react-router';
import { addDays, dateLocale, fmtTime, fmtTimes, format, startOfDay } from '@/components/calendar/dates';
import { calendarsOf, colorOf, dayAtom, hiddenAtom, openingAtom } from '@/components/calendar/state';
import { avatarFallbackClass } from '@/components/mail/mail-row-content';
import { BimiAvatar } from '@/components/ui/bimi-avatar';
import { useEmailAliases } from '@/hooks/use-email-aliases';
import { useMediaQuery } from '@/hooks/use-media-query';
import { useSmartMail } from '@/hooks/use-smart-mail';
import { occurrencesIn, type Occurrence } from '@/lib/dav/calendar';
import { useDav } from '@/lib/dav/store';
import { localAI } from '@/lib/local-ai';
import { waitingOn, type Sample } from '@/lib/smart-mail';
import { m } from '@/paraglide/messages';
import './side-panel.css';

const openAtom = atomWithStorage('emayl.panel', false, undefined, { getOnInit: true });
const nameOf = (o: Occurrence) => o.title || m['common.calendar.untitled']();
const keyOf = (o: Occurrence) => `${o.event.item.url} ${+o.start}`;
/** "Today" and "Tomorrow" in the app's language. */
const dayName = (n: number) => {
  const word = new Intl.RelativeTimeFormat(dateLocale(), { numeric: 'auto' }).format(n, 'day');
  return word.charAt(0).toLocaleUpperCase(dateLocale()) + word.slice(1);
};

function Waiting() {
  const { get, account, email } = useSmartMail();
  const { data: aliases } = useEmailAliases();
  const { pathname } = useLocation();
  const [all, setAll] = useState(false);
  const mine = [email, ...(aliases ?? []).map((a) => a.email)];
  // Names and subjects only: what is kept between starts never holds the text.
  const { data: rows = [] } = useQuery({
    queryKey: ['panel-waiting', account, mine.join()],
    queryFn: async () => waitingOn(await localAI<Sample[]>({ action: 'recentMail', account }), mine),
    enabled: !!account && get('follow') !== 'off',
    refetchInterval: 5 * 60_000,
    retry: false,
  });
  if (rows.length === 0) return null;
  return (
    <section className="sp-waiting" aria-label={m['common.smart.waitingOn']()}>
      <h2 className="sp-day">{m['common.smart.waitingOn']()}</h2>
      <div className="sp-threads">
        {(all ? rows : rows.slice(0, 3)).map((r) => (
          <Link key={r.id} to={`${pathname}?threadId=${encodeURIComponent(r.id)}`} className="sp-thread">
            <BimiAvatar email={r.email} name={r.name} className="size-8 rounded-full" fallbackClassName={avatarFallbackClass(r.email)} />
            <span className="sp-title">{r.name}</span>
            <span className="sp-time">{r.subject || m['common.composer.noSubject']()}</span>
          </Link>
        ))}
      </div>
      {rows.length > 3 && (
        <button type="button" className="sp-more" aria-expanded={all} onClick={() => setAll(!all)}>
          {all ? m['common.smart.showLess']() : m['common.smart.showAll']()}
        </button>
      )}
    </section>
  );
}

/**
 * Beside your mail, as on the web. Closed: today's date and what is still to
 * come. Open: today and tomorrow, and the emails you are waiting on.
 */
export function SidePanel() {
  const [saved, setSaved] = useAtom(openAtom);
  // No room beside the email in a small window: it opens over it, until you
  // touch anything else.
  const over = useMediaQuery('(max-width: 1199px)');
  const [peek, setPeek] = useState(false);
  const open = over ? peek : saved;
  const setOpen = over ? setPeek : setSaved;
  // Once opened it stays, so closing fades it out with the rest.
  const [opened, setOpened] = useState(open);
  if (open && !opened) setOpened(true);
  const box = useRef<HTMLElement>(null);
  const { ready, collections } = useDav();
  const hidden = useAtomValue(hiddenAtom);
  const setDay = useSetAtom(dayAtom);
  const setOpening = useSetAtom(openingAtom);
  const [now, setNow] = useState(() => new Date());

  useEffect(() => {
    const timer = setInterval(() => setNow(new Date()), 60_000);
    return () => clearInterval(timer);
  }, []);
  useEffect(() => {
    if (!over || !peek) return;
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent ? e.key === 'Escape' : !box.current?.contains(e.target as Node)) setPeek(false);
    };
    document.addEventListener('pointerdown', close);
    document.addEventListener('keydown', close);
    return () => {
      document.removeEventListener('pointerdown', close);
      document.removeEventListener('keydown', close);
    };
  }, [over, peek]);

  const first = +startOfDay(now);
  const calendars = useMemo(() => calendarsOf(collections), [collections]);
  const days = useMemo(() => {
    const seen = calendars.filter((c) => !hidden.includes(c.url));
    return [0, 1].map((n) => {
      const day = addDays(new Date(first), n);
      const rows = occurrencesIn(seen, day, addDays(day, 1));
      return { n, day, rows: rows.sort((a, b) => Number(b.event.allDay) - Number(a.event.allDay)) };
    });
  }, [calendars, hidden, first]);
  const left = days[0]!.rows.filter((o) => o.end > now);
  const label = m['common.sidebar.sidePanel']();

  return (
    <aside ref={box} className="sp-slot" data-open={open || undefined} aria-label={label} data-tauri-drag-region="">
      <button type="button" className="sp-toggle" aria-label={label} title={label} aria-expanded={open} onClick={() => setOpen(!open)}>
        <PanelRight size={18} strokeWidth={1.8} />
      </button>
      <button type="button" className="sp-glance" inert={open} aria-label={`${label}. ${format(now, { weekday: 'long', month: 'long', day: 'numeric' })}`} onClick={() => setOpen(true)}>
        <span className="sp-date">
          {format(now, { weekday: 'short' })}
          <strong>{now.getDate()}</strong>
        </span>
        {left.map((o) => (
          <span key={keyOf(o)} className="sp-mark" title={`${nameOf(o)}, ${o.event.allDay ? m['common.calendar.allDay']() : fmtTimes(o.start, o.end)}`}>
            {o.event.allDay ? null : fmtTime(o.start).replace(/\s?[AP]M$/i, '')}
            <span className="sp-bar" style={{ background: colorOf(o.event.calendar) }} />
          </span>
        ))}
      </button>
      <div className="sp" inert={!open} data-tauri-drag-region="">
        <div className="sp-days">
          {days.map(({ n, day, rows }) => (
            <section key={n} aria-label={dayName(n)}>
              <h2 className="sp-day">{dayName(n)}<span>{format(day, { weekday: 'short', month: 'short', day: 'numeric' })}</span></h2>
              {rows.map((o) => (
                <Link key={keyOf(o)} to="/calendar" className="sp-event" data-past={o.end < now || undefined} onClick={() => { setDay(day); setOpening(o); }}>
                  <span className="sp-bar" style={{ background: colorOf(o.event.calendar) }} aria-hidden />
                  <span className="sp-title">{nameOf(o)}</span>
                  <span className="sp-time">{o.event.allDay ? m['common.calendar.allDay']() : fmtTimes(o.start, o.end)}</span>
                </Link>
              ))}
              {ready && calendars.length > 0 && rows.length === 0 && <p className="sp-none">{m['common.calendar.noEvents']()}</p>}
            </section>
          ))}
          {ready && calendars.length === 0 && (
            <p className="sp-none">{m['common.calendar.emptyTitle']()}. <Link to="/settings/calendars?from=/mail" className="sp-link">{m['common.calendar.setUp']()}</Link></p>
          )}
        </div>
        {opened && <Waiting />}
      </div>
    </aside>
  );
}
