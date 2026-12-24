import { useAtom } from 'jotai';
import { CalendarDays, ChevronLeft, ChevronRight, Ellipsis, Plus, Search, X } from 'lucide-react';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Link } from 'react-router';
import { toast } from 'sonner';
import { ZenNavigation } from '@/components/mail/zen-navigation';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogFooter, DialogTitle } from '@/components/ui/dialog';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu';
import { TitlebarDragRegion } from '@/components/ui/titlebar-drag-region';
import { useTrafficLightInset } from '@/hooks/use-traffic-light-inset';
import { exportIcs, importIcs, occurrencesIn, type CalendarEvent, type Occurrence } from '@/lib/dav/calendar';
import type { Collection } from '@/lib/dav/client';
import { CalendarError } from '@/lib/dav/ics';
import { removeItem, useDav } from '@/lib/dav/store';
import { saveBlob } from '@/lib/save-blob';
import { cn } from '@/lib/utils';
import { m } from '@/paraglide/messages';
import { ConfirmDelete } from './confirm-delete';
import { addDays, daysOf, fmtLongDate, fmtMonth, fmtRange, fmtSpan, fmtTime, fmtTimes, fmtWeek, fmtWeekday, format, sameDay, startOfDay, stepBy, today, toInputDate, type CalendarView } from './dates';
import { cancelFor, guestsOf } from '@/lib/dav/invites';
import { useMine } from './answer';
import { EventDetail } from './event-detail';
import { EventForm } from './event-form';
import { saveProblem } from './save-problem';
import { calendarsOf, colorOf, dayAtom, hiddenAtom, openingAtom, viewAtom } from './state';
import './calendar.css';

const HOUR_PX = 68;
const VIEWS = {
  day: () => m['common.calendar.day'](), week: () => m['common.calendar.week'](),
  month: () => m['common.calendar.month'](), schedule: () => m['common.calendar.schedule'](),
};

const keyOf = (o: Occurrence) => `${o.event.item.url} ${+o.start}`;
const nameOf = (o: Occurrence) => o.title || m['common.calendar.untitled']();
const on = (o: Occurrence, day: Date) => o.start < addDays(day, 1) && o.end > day;
const tint = (o: Occurrence) => ({ '--cal-color': colorOf(o.event.calendar) }) as React.CSSProperties;

/** Events that overlap share the width of the day. */
function sideBySide(rows: Occurrence[]): { o: Occurrence; at: number; of: number }[] {
  const out: { o: Occurrence; at: number; of: number }[] = [];
  let group: Occurrence[] = [];
  let until = -Infinity;
  const flush = () => {
    group.forEach((o, at) => out.push({ o, at, of: group.length }));
    group = [];
    until = -Infinity;
  };
  for (const o of rows) {
    if (+o.start >= until) flush();
    group.push(o);
    until = Math.max(until, +o.end);
  }
  flush();
  return out;
}

export function CalendarPage() {
  const { ready, syncing, collections, servers, problems } = useDav();
  const calendars = useMemo(() => calendarsOf(collections), [collections]);
  const [hidden, setHidden] = useAtom(hiddenAtom);
  const [view, setView] = useAtom(viewAtom);
  const [day, setDay] = useAtom(dayAtom);
  const [now, setNow] = useState(() => new Date());
  const [opening, setOpening] = useAtom(openingAtom);
  const [open, setOpen] = useState<Occurrence | null>(opening);
  useEffect(() => setOpening(null), [setOpening]);
  const [form, setForm] = useState<{ start: Date; editing: CalendarEvent | null } | null>(null);
  const [deleting, setDeleting] = useState<CalendarEvent | null>(null);
  const [file, setFile] = useState<'import' | 'export' | null>(null);
  const [query, setQuery] = useState<string | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const swipe = useRef<{ x: number; y: number } | null>(null);
  const inset = useTrafficLightInset();

  useEffect(() => {
    const t = setInterval(() => setNow(new Date()), 60_000);
    return () => clearInterval(t);
  }, []);

  const visible = useMemo(() => calendars.filter((c) => !hidden.includes(c.url)), [calendars, hidden]);
  const writable = calendars.filter((c) => !c.readOnly);
  const days = daysOf(view, day);
  const first = days[0]!;
  const after = addDays(days.at(-1)!, 1);
  const events = useMemo(() => occurrencesIn(visible, first, after), [visible, +first, +after]); // eslint-disable-line react-hooks/exhaustive-deps
  const found = useMemo(() => {
    const q = query?.trim().toLowerCase();
    if (!q) return null;
    // Two years around today is every plan a person looks for by name.
    return occurrencesIn(visible, addDays(today(), -365), addDays(today(), 365))
      .filter((o) => o.title.toLowerCase().includes(q) || o.location.toLowerCase().includes(q)).slice(0, 200);
  }, [visible, query]);
  const eventsOn = (d: Date, allDay?: boolean) => events.filter((o) => on(o, d) && (allDay === undefined || o.event.allDay === allDay));

  const step = (by: 1 | -1) => setDay(stepBy(day, view, by));
  const newEvent = (start?: Date) => {
    if (writable.length === 0) return;
    // The next full hour on the chosen day, or ten in the morning on another one.
    setForm({ editing: null, start: start ?? (sameDay(day, now) && now.getHours() < 23 ? new Date(day.getFullYear(), day.getMonth(), day.getDate(), now.getHours() + 1) : new Date(day.getFullYear(), day.getMonth(), day.getDate(), 10)) });
  };

  // d, w, m and a change the view, t is today, arrows step.
  const busy = !!(open || form || deleting || file);
  useEffect(() => {
    const press = (e: KeyboardEvent) => {
      const at = e.target as HTMLElement | null;
      if (busy || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey || at?.closest('input, textarea, select, [contenteditable="true"], [role="menu"], [role="dialog"]')) return;
      const views: Record<string, CalendarView> = { d: 'day', w: 'week', m: 'month', a: 'schedule' };
      if (views[e.key]) setView(views[e.key]!);
      else if (e.key === 't') setDay(today());
      else if (e.key === 'ArrowLeft') step(-1);
      else if (e.key === 'ArrowRight') step(1);
      else return;
      e.preventDefault();
    };
    window.addEventListener('keydown', press);
    return () => window.removeEventListener('keydown', press);
  });

  // A fresh grid opens at the first event of the day, with an hour above it.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || el.dataset.placed) return;
    const next = eventsOn(day, false)[0]?.start;
    const at = next && sameDay(next, day) ? next : days.some((d) => sameDay(d, now)) ? now : null;
    el.scrollTop = Math.max(0, (at ? at.getHours() - 1 : 8) * HOUR_PX - 12);
    // Until the first calendars arrive there is nothing to aim at.
    if (ready && (calendars.length > 0 || !syncing)) el.dataset.placed = '1';
  });

  const mine = useMine(deleting?.calendar.account ?? '');
  // Guests hear about it only from the organizer.
  const guestsToTell = (event: CalendarEvent) => {
    return event.organizerEmail && mine.all.has(event.organizerEmail) ? guestsOf(event).map((g) => g.email) : [];
  };
  const remove = async (event: CalendarEvent) => {
    try {
      await removeItem(event.calendar, event.item);
      const guests = guestsToTell(event);
      if (guests.length) {
        await cancelFor(event.calendar.account, { ...event, sequence: event.sequence + 1 }, guests, event.attendees, event.organizerEmail!)
          .catch(() => toast.error(m['common.calendar.guestsNotTold']()));
      }
      toast.success(m['common.calendar.eventDeleted']());
    } catch (error) {
      toast.error(saveProblem(error));
    }
  };

  const title = view === 'month' ? fmtMonth(day) : view === 'day' ? fmtLongDate(day) : fmtWeek(first);
  const shortTitle = view === 'month' ? format(day, { month: 'short', year: 'numeric' }) : view === 'day' ? format(day, { weekday: 'short', month: 'short', day: 'numeric' }) : fmtRange(first, days.at(-1)!, { month: 'short', day: 'numeric' });
  const nowShown = days.some((d) => sameDay(d, now)) && (view !== 'month' || day.getMonth() === now.getMonth());
  const columns = { gridTemplateColumns: `var(--cal-times) repeat(${days.length}, minmax(0, 1fr))` };
  const switcher = (views: readonly CalendarView[]) => (
    <div className="cal-seg" role="group" aria-label={m['common.calendar.view']()}>
      {views.map((v) => <button key={v} type="button" aria-pressed={view === v} onClick={() => setView(v)}>{VIEWS[v]()}</button>)}
    </div>
  );
  const arrows = (
    <span className="cal-arrows">
      <button type="button" className="cal-icon" aria-label={m['common.calendar.previous']()} onClick={() => step(-1)}><ChevronLeft size={20} strokeWidth={1.8} /></button>
      <button type="button" className="cal-icon" aria-label={m['common.calendar.next']()} onClick={() => step(1)}><ChevronRight size={20} strokeWidth={1.8} /></button>
    </span>
  );
  const chip = (o: Occurrence, d: Date, className: string) => (
    <button key={keyOf(o)} type="button" className={`${className} cal-tint`} style={tint(o)} aria-label={`${nameOf(o)}, ${fmtLongDate(d)}`} onClick={() => setOpen(o)}>{nameOf(o)}</button>
  );
  const row = (o: Occurrence, dated = false) => (
    <button key={keyOf(o)} type="button" className="cal-line" style={tint(o)} onClick={() => setOpen(o)}>
      <span className="cal-line-time">{o.event.allDay ? m['common.calendar.allDay']() : fmtTime(o.start)}</span>
      <span className="cal-line-bar" aria-hidden="true" />
      <span className="cal-line-text">
        <span className="cal-line-title">{nameOf(o)}</span>
        <span className="cal-line-more">
          {[dated && format(o.start, { dateStyle: 'medium' }), !o.event.allDay && fmtSpan(Math.round((+o.end - +o.start) / 60_000)), o.location].filter(Boolean).join(' · ')}
        </span>
      </span>
    </button>
  );
  const search = query !== null && (
    <input autoFocus type="search" className="cal-search" value={query} placeholder={m['common.calendar.searchEvents']()} aria-label={m['common.calendar.searchEvents']()}
      onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => e.key === 'Escape' && setQuery(null)} />
  );
  const searchButton = (
    <button type="button" className="cal-icon" aria-label={m['common.calendar.searchEvents']()} aria-expanded={query !== null} onClick={() => setQuery(query === null ? '' : null)}>
      {query === null ? <Search size={19} strokeWidth={1.8} /> : <X size={20} strokeWidth={1.8} />}
    </button>
  );
  const results = found && (found.length ? found.map((o) => row(o, true)) : <p className="cal-none">{m['pages.settings.ui.noResults']()}</p>);

  if (ready && calendars.length === 0 && !(syncing && servers.length > 0)) {
    return (
      <div className="cal cal-page">
        <TitlebarDragRegion className={cn('shrink-0', inset ? 'h-9' : 'h-2')} />
        <div className="px-4"><ZenNavigation /></div>
        <div className="cal-empty">
          <CalendarDays size={30} strokeWidth={1.5} aria-hidden="true" />
          <h1>{m['common.calendar.emptyTitle']()}</h1>
          <p>{Object.values(problems).includes('soon') ? m['common.calendar.soon']() : m['common.calendar.emptyBody']()}</p>
          <Button asChild><Link to="/settings/calendars?from=/calendar">{m['common.calendar.setUp']()}</Link></Button>
        </div>
      </div>
    );
  }

  return (
    <div className="cal cal-page">
      <section className="cal-wide" aria-label={m['common.calendar.calendar']()}>
        <header className="cal-head">
          <h1 aria-label={title}><span className="cal-title-long">{title}</span><span className="cal-title-short">{shortTitle}</span></h1>
          {arrows}
          <TitlebarDragRegion className="min-w-2 flex-1 self-stretch" />
          {/* The way back, so it shows only once today is out of sight. */}
          {!nowShown && <button type="button" className="cal-today" onClick={() => setDay(today())}>{m['common.calendar.today']()}</button>}
          {search}
          {searchButton}
          {switcher(['day', 'week', 'month', 'schedule'])}
          <DropdownMenu>
            <DropdownMenuTrigger asChild><button type="button" className="cal-icon" aria-label={m['common.app.more']()}><Ellipsis size={20} strokeWidth={1.8} /></button></DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              {writable.length > 0 && <DropdownMenuItem onSelect={() => setFile('import')}>{m['common.calendar.import']()}</DropdownMenuItem>}
              <DropdownMenuItem onSelect={() => setFile('export')}>{m['common.calendar.export']()}</DropdownMenuItem>
              <DropdownMenuItem asChild><Link to="/settings/calendars?from=/calendar">{m['common.calendar.setUp']()}</Link></DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          {writable.length > 0 && <Button className="cal-new" aria-label={m['common.calendar.newEvent']()} onClick={() => newEvent()}><Plus strokeWidth={2} /><span>{m['common.calendar.newEvent']()}</span></Button>}
        </header>

        {results ? <div className="cal-list-view">{results}</div> : view === 'month' ? (
          <div key="month" className="cal-month">
            <div className="cal-month-names" aria-hidden="true">{days.slice(0, 7).map((d) => <span key={+d}>{fmtWeekday(d, 'short')}</span>)}</div>
            <div className="cal-month-grid" style={{ gridTemplateRows: `repeat(${days.length / 7}, minmax(0, 1fr))` }}>
              {days.map((d) => {
                const rows = eventsOn(d);
                const go = () => { setDay(d); setView('day'); };
                return (
                  <div key={+d} className={cn('cal-month-day', d.getMonth() !== day.getMonth() && 'is-out')}>
                    <button type="button" className="cal-month-date" aria-label={fmtLongDate(d)} aria-current={sameDay(d, now) ? 'date' : undefined} onClick={go}>{d.getDate()}</button>
                    {rows.slice(0, 2).map((o) => chip(o, d, 'cal-chip'))}
                    {rows.length > 2 && <button type="button" className="cal-month-more" aria-label={`${fmtLongDate(d)}, +${rows.length - 2}`} onClick={go}>+{rows.length - 2}</button>}
                  </div>
                );
              })}
            </div>
          </div>
        ) : view === 'schedule' ? (
          <div key="schedule" className="cal-list-view">
            {events.length === 0 && <p className="cal-none">{m['common.calendar.noEvents']()}</p>}
            {days.map((d) => {
              const rows = eventsOn(d);
              return rows.length ? <div key={+d} className="cal-group"><h2>{fmtLongDate(d)}</h2>{rows.map((o) => row(o))}</div> : null;
            })}
          </div>
        ) : (
          <>
            {days.length > 1 && (
              <div className="cal-days" style={columns}>
                <span aria-hidden="true" />
                {days.map((d) => (
                  <button key={+d} type="button" aria-label={fmtLongDate(d)} aria-current={sameDay(d, now) ? 'date' : undefined} onClick={() => { setDay(d); setView('day'); }}>
                    <span className="cal-dow">{fmtWeekday(d, 'short')}</span><span className="cal-num">{d.getDate()}</span>
                  </button>
                ))}
              </div>
            )}
            {days.some((d) => eventsOn(d, true).length > 0) && (
              <div className="cal-allday" style={columns}>
                <span>{m['common.calendar.allDay']()}</span>
                {days.map((d) => <div key={+d}>{eventsOn(d, true).map((o) => chip(o, d, 'cal-chip'))}</div>)}
              </div>
            )}
            <div key={view} className="cal-scroll" ref={scroller}>
              <div className="cal-grid" style={columns}>
                <div className="cal-hours" aria-hidden="true">
                  {Array.from({ length: 23 }, (_, i) => <span key={i} style={{ top: (i + 1) * HOUR_PX }}>{format(new Date(2026, 0, 5, i + 1), { hour: 'numeric' })}</span>)}
                </div>
                {days.map((d) => (
                  <div key={+d} className="cal-col" role="group" aria-label={fmtLongDate(d)}
                    onClick={(e) => {
                      if (e.target !== e.currentTarget) return;
                      const minutes = Math.floor(((e.clientY - e.currentTarget.getBoundingClientRect().top) / HOUR_PX) * 4) * 15;
                      setDay(d);
                      newEvent(new Date(d.getFullYear(), d.getMonth(), d.getDate(), 0, Math.max(0, Math.min(1425, minutes))));
                    }}>
                    {sameDay(d, now) && <span className="cal-now" style={{ top: ((now.getHours() * 60 + now.getMinutes()) / 60) * HOUR_PX }} aria-hidden="true" />}
                    {sideBySide(eventsOn(d, false)).map(({ o, at, of }) => {
                      // An event that began yesterday starts this day at midnight.
                      const minutes = (t: Date) => (t.getHours() * 60 + t.getMinutes()) / 60;
                      const top = o.start < startOfDay(d) ? 0 : minutes(o.start);
                      const bottom = o.end >= addDays(d, 1) ? 24 : minutes(o.end);
                      return (
                        <button key={keyOf(o)} type="button" className="cal-ev cal-tint"
                          style={{ ...tint(o), top: top * HOUR_PX, height: Math.max(bottom - top, 0.5) * HOUR_PX - 4, left: `calc(${(at * 100) / of}% + 3px)`, width: `calc(${100 / of}% - 6px)` }}
                          aria-label={`${nameOf(o)}, ${fmtLongDate(d)}, ${fmtTimes(o.start, o.end)}${o.location ? `, ${o.location}` : ''}`} onClick={() => setOpen(o)}>
                          <span className="cal-ev-title">{nameOf(o)}</span>
                          {bottom - top >= 0.7 && <span className="cal-ev-time">{fmtTime(o.start)}</span>}
                          {bottom - top >= 1.6 && o.location && <span className="cal-ev-place">{o.location}</span>}
                        </button>
                      );
                    })}
                  </div>
                ))}
              </div>
            </div>
          </>
        )}
      </section>

      <section className="cal-narrow" aria-label={m['common.calendar.calendar']()}
        onPointerDown={(e) => { swipe.current = { x: e.clientX, y: e.clientY }; }}
        onPointerUp={(e) => {
          const from = swipe.current;
          swipe.current = null;
          const dx = from ? e.clientX - from.x : 0;
          if (from && Math.abs(dx) > 64 && Math.abs(dx) > Math.abs(e.clientY - from.y) * 1.6) step(dx < 0 ? 1 : -1);
        }}>
        <TitlebarDragRegion className={cn('-mx-4 shrink-0', inset ? 'h-9' : 'h-2')} />
        <div className="flex h-[43px] shrink-0 items-center gap-1">
          <ZenNavigation />
          <TitlebarDragRegion className="min-w-2 flex-1 self-stretch" />
          {searchButton}
          {writable.length > 0 && <Button size="icon" className="size-9" aria-label={m['common.calendar.newEvent']()} onClick={() => newEvent()}><Plus strokeWidth={2} /></Button>}
        </div>
        {search}
        {results ?? (
          <>
            <div className="cal-narrow-head"><h1>{fmtMonth(day)}</h1>{!sameDay(day, now) && <button type="button" className="cal-today" onClick={() => setDay(today())}>{m['common.calendar.today']()}</button>}{arrows}</div>
            {switcher(['day', 'week', 'month'])}
            {view !== 'day' && (
              <div className="cal-strip" role="group" aria-label={title}>
                {daysOf(view, day).slice(0, 7).map((d) => <span key={+d} aria-hidden="true">{fmtWeekday(d, 'narrow')}</span>)}
                {daysOf(view, day).map((d) => (
                  <button key={+d} type="button" className={cn(sameDay(d, day) && 'is-chosen', view === 'month' && d.getMonth() !== day.getMonth() && 'is-out')}
                    aria-label={fmtLongDate(d)} aria-pressed={sameDay(d, day)} aria-current={sameDay(d, now) ? 'date' : undefined} onClick={() => setDay(d)}>
                    {d.getDate()}{eventsOn(d).length > 0 && <i aria-hidden="true" />}
                  </button>
                ))}
              </div>
            )}
            <h2>{fmtLongDate(day)}</h2>
            {eventsOn(day).length ? eventsOn(day).map((o) => row(o)) : <p className="cal-none">{m['common.calendar.noEvents']()}</p>}
          </>
        )}
      </section>

      {open && !form && !deleting && <EventDetail occurrence={open} onClose={() => setOpen(null)} onEdit={() => setForm({ editing: open.event, start: open.start })} onDelete={() => { setDeleting(open.event); setOpen(null); }} />}
      {form && (
        <EventForm calendars={writable} calendar={form.editing?.calendar ?? writable.find((c) => !hidden.includes(c.url)) ?? writable[0]!} start={form.start} editing={form.editing}
          onClose={() => { setForm(null); setOpen(null); }}
          onDelete={() => { setDeleting(form.editing); setForm(null); setOpen(null); }}
          onSaved={(calendar) => {
            // Saved into a hidden calendar, the event would seem lost.
            setHidden(hidden.filter((u) => u !== calendar.url));
            setForm(null);
            setOpen(null);
          }} />
      )}
      {deleting && (
        <ConfirmDelete title={m['common.calendar.deleteTitle']()} body={[deleting.rrule ? m['common.calendar.deleteSeries']({ title: deleting.title }) : `${deleting.title || m['common.calendar.untitled']()}${guestsToTell(deleting).length ? '.' : ''}`, guestsToTell(deleting).length ? m['common.calendar.guestsCancelled']() : ''].filter(Boolean).join(' ')}
          onClose={() => setDeleting(null)} onConfirm={() => void remove(deleting)} />
      )}
      {file && <FileDialog kind={file} calendars={file === 'import' ? writable : calendars} onClose={() => setFile(null)} />}
    </div>
  );
}

function FileDialog({ kind, calendars, onClose }: { kind: 'import' | 'export'; calendars: Collection[]; onClose: () => void }) {
  const [url, setUrl] = useState(calendars[0]?.url ?? '');
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const calendar = calendars.find((c) => c.url === url);
  const bringIn = async (file: File) => {
    if (!calendar) return;
    setBusy(true);
    try {
      const count = await importIcs(calendar, await file.text());
      toast.success(m['common.calendar.imported']({ count }));
      onClose();
    } catch (error) {
      toast.error(error instanceof CalendarError ? m['common.calendar.badFile']() : saveProblem(error));
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent aria-describedby={undefined} className="cal max-w-[400px]">
        <DialogTitle>{kind === 'import' ? m['common.calendar.import']() : m['common.calendar.export']()}</DialogTitle>
        <div className="mt-4" role="radiogroup" aria-label={m['common.calendar.calendar']()}>
          {calendars.map((c) => (
            <label key={c.url} className="cal-pick">
              <input type="radio" name="calendar" checked={c.url === url} onChange={() => setUrl(c.url)} />
              <span className="cal-swatch" style={{ background: colorOf(c) }} aria-hidden="true" />{c.name}
            </label>
          ))}
        </div>
        <DialogFooter className="mt-6">
          <Button variant="secondary" disabled={busy} onClick={onClose}>{m['common.actions.cancel']()}</Button>
          {kind === 'import'
            ? <Button disabled={busy || !calendar} onClick={() => input.current?.click()}>{busy ? m['common.actions.loading']() : m['common.calendar.chooseFile']()}</Button>
            : <Button disabled={!calendar} onClick={() => { saveBlob(new Blob([exportIcs(calendar!)], { type: 'text/calendar' }), `${calendar!.name}.ics`); onClose(); }}>{m['common.calendar.exportNow']()}</Button>}
        </DialogFooter>
        <input ref={input} type="file" accept=".ics,text/calendar" hidden onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ''; if (f) void bringIn(f); }} />
      </DialogContent>
    </Dialog>
  );
}

/** The month and the calendars, in the app's sidebar. */
export function CalendarSidebar() {
  const { collections } = useDav();
  const calendars = useMemo(() => calendarsOf(collections), [collections]);
  const [hidden, setHidden] = useAtom(hiddenAtom);
  const [day, setDay] = useAtom(dayAtom);
  const days = daysOf('month', day);
  const busy = useMemo(() => {
    const out = new Set<string>();
    for (const o of occurrencesIn(calendars.filter((c) => !hidden.includes(c.url)), days[0]!, addDays(days.at(-1)!, 1))) {
      for (let d = o.start < days[0]! ? days[0]! : startOfDay(o.start); d < o.end && d <= days.at(-1)!; d = addDays(d, 1)) out.add(toInputDate(d));
    }
    return out;
  }, [calendars, hidden, +days[0]!]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div className="cal cal-side">
      <div className="cal-side-head">
        <span>{fmtMonth(day)}</span>
        <button type="button" className="cal-icon" aria-label={m['common.calendar.previous']()} onClick={() => setDay(stepBy(day, 'month', -1))}><ChevronLeft size={17} strokeWidth={1.8} /></button>
        <button type="button" className="cal-icon" aria-label={m['common.calendar.next']()} onClick={() => setDay(stepBy(day, 'month', 1))}><ChevronRight size={17} strokeWidth={1.8} /></button>
      </div>
      <div className="cal-side-grid">
        {days.slice(0, 7).map((d) => <span key={+d} aria-hidden="true">{fmtWeekday(d, 'narrow')}</span>)}
        {days.map((d) => (
          <button key={+d} type="button" className={cn(d.getMonth() !== day.getMonth() && 'is-out', sameDay(d, day) && 'is-chosen')} aria-label={fmtLongDate(d)} aria-pressed={sameDay(d, day)}
            aria-current={sameDay(d, today()) ? 'date' : undefined} onClick={() => setDay(d)}>
            {d.getDate()}{busy.has(toInputDate(d)) && <i aria-hidden="true" />}
          </button>
        ))}
      </div>
      {calendars.length > 1 && (
        <div className="cal-side-list">
          {calendars.map((c) => {
            const off = hidden.includes(c.url);
            return (
              <button key={c.url} type="button" aria-pressed={!off} className={off ? 'is-off' : undefined} onClick={() => setHidden(off ? hidden.filter((u) => u !== c.url) : [...hidden, c.url])}>
                <span className="cal-swatch" style={{ background: colorOf(c) }} aria-hidden="true" /><span className="truncate">{c.name}</span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
