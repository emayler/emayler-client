import { AlignLeft, Clock, MapPin, Trash2, Users, X } from 'lucide-react';
import { useMemo, useState } from 'react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { Switch } from '@/components/ui/switch';
import type { Collection } from '@/lib/dav/client';
import { localZone, saveEvent, type CalendarEvent, toLocalDay } from '@/lib/dav/calendar';
import { m } from '@/paraglide/messages';
import { addDays, fmtRepeat, fromInput, toInputDate, toInputTime } from './dates';
import { RecipientField } from '@/components/create/recipient-field';
import { guestsOf, mailsGuests, tellGuests } from '@/lib/dav/invites';
import type { DavAttendee } from '@/lib/dav/resource';
import { useMine } from './answer';
import { reminderText } from './event-detail';
import { saveProblem } from './save-problem';
import { colorOf } from './state';

const HOUR = 3_600_000;
const FREQS = [
  ['DAILY', () => m['common.calendar.daily']()], ['WEEKLY', () => m['common.calendar.weekly']()],
  ['MONTHLY', () => m['common.calendar.monthly']()], ['YEARLY', () => m['common.calendar.yearly']()],
] as const;

// Editing any day of a repeating event edits all of them, so the form starts
// from the event's own times and not from the day that was clicked.
export function EventForm({ calendars, calendar: first, start: preset, editing, onClose, onSaved, onDelete }: {
  calendars: Collection[];
  calendar: Collection;
  start: Date;
  editing: CalendarEvent | null;
  onClose: () => void;
  onSaved: (calendar: Collection) => void;
  onDelete: () => void;
}) {
  const from = editing ? (editing.allDay ? toLocalDay(editing.start) : editing.start) : preset;
  // Ends of all-day events are kept as the day after; the field shows the last day.
  const to = editing ? (editing.allDay ? addDays(toLocalDay(editing.end), -1) : editing.end) : new Date(+preset + HOUR);
  const [url, setUrl] = useState(first.url);
  const calendar = calendars.find((c) => c.url === url) ?? first;
  const [title, setTitle] = useState(editing?.title ?? '');
  const [allDay, setAllDay] = useState(editing?.allDay ?? false);
  const [startDate, setStartDate] = useState(toInputDate(from));
  const [startTime, setStartTime] = useState(editing?.allDay ? '10:00' : toInputTime(from));
  const [endDate, setEndDate] = useState(toInputDate(to));
  const [endTime, setEndTime] = useState(editing?.allDay ? '11:00' : toInputTime(to));
  const [location, setLocation] = useState(editing?.location ?? '');
  const [description, setDescription] = useState(editing?.description ?? '');
  const [reminder, setReminder] = useState<number | null>(editing ? editing.reminder : 15);
  const [zone, setZone] = useState(editing?.timeZone ?? localZone());
  // The form offers "every so often, so many times". Any other rule, often
  // from a phone, is shown as it is and kept unless a new one is picked.
  const simple = /^(?:RRULE:)?FREQ=([A-Z]+)(?:;COUNT=(\d+))?$/.exec(editing?.rrule ?? '');
  const [repeat, setRepeat] = useState(!editing?.rrule ? 'NEVER' : simple?.[2] ? simple[1]! : 'KEEP');
  const [times, setTimes] = useState(simple?.[2] ?? '4');
  const [more, setMore] = useState(!!editing?.rrule || (!!editing && editing.reminder !== null));
  const [problem, setProblem] = useState<{ at: 'title' | 'when' | 'times' | 'save'; text: string } | null>(null);
  const [saving, setSaving] = useState(false);
  const zones = useMemo(() => [...new Set([zone, localZone(), 'UTC', ...Intl.supportedValuesOf('timeZone')])], []); // eslint-disable-line react-hooks/exhaustive-deps
  const reminders = [...new Set([0, 15, 60, 1440, ...(editing?.reminder ? [editing.reminder] : [])])].sort((a, b) => a - b);
  const known = editing ? guestsOf(editing) : [];
  const [guests, setGuests] = useState(known.map((g) => g.email));
  const mine = useMine(calendar.account);
  // Only the organizer decides who is invited.
  const invites = !!mine.main && (!editing?.organizerEmail || mine.all.has(editing.organizerEmail));

  // Moving the start keeps the length.
  const moveStart = (date: string, time: string) => {
    const old = fromInput(startDate, startTime);
    const end = fromInput(endDate, endTime);
    const next = fromInput(date, time);
    setStartDate(date);
    setStartTime(time);
    if (!old || !end || !next) return;
    const moved = new Date(+next + Math.max(+end - +old, 0));
    setEndDate(toInputDate(moved));
    setEndTime(toInputTime(moved));
  };

  const save = async () => {
    if (saving) return;
    if (!title.trim()) return setProblem({ at: 'title', text: m['common.calendar.titleNeeded']() });
    const start = fromInput(startDate, allDay ? '00:00' : startTime);
    const last = fromInput(endDate, allDay ? '00:00' : endTime);
    if (!start || !last) return setProblem({ at: 'when', text: m['common.calendar.whenNeeded']() });
    const end = allDay ? addDays(last, 1) : last;
    if (end <= start) return setProblem({ at: 'when', text: m['common.calendar.endAfterStart']() });
    const count = Number(times);
    if (repeat !== 'NEVER' && repeat !== 'KEEP' && !(Number.isInteger(count) && count >= 1 && count <= 500)) {
      setMore(true);
      return setProblem({ at: 'times', text: m['common.calendar.timesNeeded']() });
    }
    setProblem(null);
    setSaving(true);
    try {
      const moved = !editing || +start !== +from || +end !== +(editing.allDay ? addDays(to, 1) : to) || allDay !== editing.allDay;
      const people = guests.map((email): DavAttendee => {
        const address = (/<([^>]+)>\s*$/.exec(email)?.[1] ?? email).trim().toLowerCase();
        const had = known.find((g) => g.email === address);
        const name = /^(.+?)\s*</.exec(email)?.[1]?.replace(/"/g, '').trim();
        // A new time asks everyone again.
        return { email: address, displayName: had?.displayName ?? name ?? '', rsvp: had && !moved ? had.rsvp : 'needs_action', isOrganizer: false };
      }).filter((g) => !mine.all.has(g.email));
      const organizerEmail = editing?.organizerEmail ?? mine.main;
      const meeting = invites && (people.length > 0 || known.length > 0)
        ? { organizerEmail, attendees: [...(editing?.attendees.filter((a) => a.isOrganizer) ?? []), ...people], quiet: mailsGuests(calendar.account) }
        : undefined;
      const saved = await saveEvent(calendar, editing, {
        title: title.trim(), description: description.trim(), location: location.trim(), start, end, allDay, timeZone: zone, reminder,
        rrule: repeat === 'NEVER' ? null : repeat === 'KEEP' ? editing!.rrule : `FREQ=${repeat};COUNT=${count}`,
      }, meeting);
      if (meeting) await tellGuests(calendar.account, editing, { ...saved, organizerEmail }, organizerEmail).catch(() => toast.error(m['common.calendar.guestsNotTold']()));
      toast.success(m['common.calendar.eventSaved']());
      onSaved(calendar);
    } catch (error) {
      setProblem({ at: 'save', text: saveProblem(error) });
      setSaving(false);
    }
  };
  const says = (at: NonNullable<typeof problem>['at']) => (problem?.at === at ? <p className="cal-problem" role="alert">{problem.text}</p> : null);
  const wrong = (at: NonNullable<typeof problem>['at']) => problem?.at === at || undefined;
  const label = editing ? m['common.calendar.editEvent']() : m['common.calendar.newEvent']();

  return (
    <Dialog open onOpenChange={(open) => !open && !saving && onClose()}>
      <DialogContent aria-describedby={undefined} className="cal cal-dialog" onInteractOutside={(e) => e.preventDefault()}>
        <DialogTitle className="sr-only">{label}</DialogTitle>
        <form noValidate onSubmit={(e) => { e.preventDefault(); void save(); }}>
          <div className="cal-dialog-head">
            <input autoFocus className="cal-title-input" type="text" value={title} placeholder={m['common.calendar.addTitle']()} aria-label={m['common.calendar.addTitle']()}
              aria-invalid={wrong('title')} onChange={(e) => { setTitle(e.target.value); if (wrong('title')) setProblem(null); }} />
            <span className="cal-dialog-tools">
              {editing && <button type="button" className="cal-icon" aria-label={m['common.calendar.deleteEvent']()} disabled={saving} onClick={onDelete}><Trash2 size={18} strokeWidth={1.8} /></button>}
              <button type="button" className="cal-icon" aria-label={m['common.actions.close']()} disabled={saving} onClick={onClose}><X size={20} strokeWidth={1.8} /></button>
            </span>
          </div>
          {says('title')}
          <div className="cal-row">
            <span className="cal-swatch" style={{ background: colorOf(calendar) }} aria-hidden="true" />
            {!editing && calendars.length > 1 ? (
              <select className="cal-in" aria-label={m['common.calendar.calendar']()} value={url} onChange={(e) => setUrl(e.target.value)}>
                {calendars.map((c) => <option key={c.url} value={c.url}>{c.name}</option>)}
              </select>
            ) : <p className="cal-fixed">{calendar.name}</p>}
          </div>
          <div className="cal-row">
            <Clock size={18} strokeWidth={1.8} aria-hidden="true" />
            <div>
              <div className="cal-when">
                <input className="cal-in" type="date" aria-label={m['common.calendar.startDate']()} value={startDate} aria-invalid={wrong('when')} onChange={(e) => moveStart(e.target.value, startTime)} />
                {!allDay && <input className="cal-in" type="time" aria-label={m['common.calendar.startTime']()} value={startTime} aria-invalid={wrong('when')} onChange={(e) => moveStart(startDate, e.target.value)} />}
              </div>
              <div className="cal-when">
                <input className="cal-in" type="date" aria-label={m['common.calendar.endDate']()} value={endDate} min={startDate || undefined} aria-invalid={wrong('when')} onChange={(e) => setEndDate(e.target.value)} />
                {!allDay && <input className="cal-in" type="time" aria-label={m['common.calendar.endTime']()} value={endTime} aria-invalid={wrong('when')} onChange={(e) => setEndTime(e.target.value)} />}
              </div>
              {says('when')}
              <label className="cal-option"><span>{m['common.calendar.allDay']()}</span><Switch checked={allDay} onCheckedChange={setAllDay} /></label>
            </div>
          </div>
          {invites ? (
            <div className="cal-row">
              <Users size={18} strokeWidth={1.8} aria-hidden="true" />
              <div>
                <div className="cal-in cal-guests">
                  <RecipientField bare id="guests" label={m['common.calendar.addGuests']()} value={guests} onChange={setGuests} labelFor={(email) => known.find((g) => g.email === email)?.displayName || email} />
                </div>
                {(guests.length > 0 || known.length > 0) && <p className="is-dim cal-fixed">{m['common.calendar.guestsTold']()}</p>}
              </div>
            </div>
          ) : known.length > 0 && (
            <div className="cal-row">
              <Users size={18} strokeWidth={1.8} aria-hidden="true" />
              <div className="cal-fixed">
                <p>{known.map((g) => g.displayName || g.email).join(', ')}</p>
                <p className="is-dim">{m['common.calendar.guestsNote']()}</p>
              </div>
            </div>
          )}
          <div className="cal-row">
            <MapPin size={18} strokeWidth={1.8} aria-hidden="true" />
            <input className="cal-in" type="text" value={location} placeholder={m['common.calendar.addPlace']()} aria-label={m['common.calendar.addPlace']()} onChange={(e) => setLocation(e.target.value)} />
          </div>
          <div className="cal-row">
            <AlignLeft size={18} strokeWidth={1.8} aria-hidden="true" />
            <textarea className="cal-in" value={description} rows={2} maxLength={20000} placeholder={m['common.calendar.addNotes']()} aria-label={m['common.calendar.addNotes']()} onChange={(e) => setDescription(e.target.value)} />
          </div>
          <div className="cal-options">
            {more ? (
              <>
                <label className="cal-option"><span>{m['common.calendar.reminder']()}</span>
                  <select className="cal-in" value={reminder ?? 'none'} onChange={(e) => setReminder(e.target.value === 'none' ? null : Number(e.target.value))}>
                    <option value="none">{m['pages.settings.ui.levelNone']()}</option>
                    {reminders.map((n) => <option key={n} value={n}>{reminderText(n)}</option>)}
                  </select>
                </label>
                <label className="cal-option"><span>{m['common.calendar.repeats']()}</span>
                  <select className="cal-in" value={repeat} onChange={(e) => setRepeat(e.target.value)}>
                    {editing?.rrule && !simple?.[2] && <option value="KEEP">{fmtRepeat(editing.rrule)}</option>}
                    <option value="NEVER">{m['common.calendar.never']()}</option>
                    {FREQS.map(([id, name]) => <option key={id} value={id}>{name()}</option>)}
                  </select>
                </label>
                {repeat !== 'NEVER' && repeat !== 'KEEP' && (
                  <label className="cal-option"><span>{m['common.calendar.times']()}</span>
                    <input className="cal-in" type="number" min={1} max={500} value={times} aria-invalid={wrong('times')} onChange={(e) => setTimes(e.target.value)} />
                  </label>
                )}
                {says('times')}
                {!allDay && (
                  <label className="cal-option"><span>{m['pages.settings.general.timezone']()}</span>
                    <select className="cal-in" value={zone} onChange={(e) => setZone(e.target.value)}>
                      {zones.map((z) => <option key={z} value={z}>{z.replace(/_/g, ' ')}</option>)}
                    </select>
                  </label>
                )}
              </>
            ) : <button type="button" className="cal-link" onClick={() => setMore(true)}>{m['common.calendar.moreOptions']()}</button>}
          </div>
          {says('save')}
          <div className="cal-actions"><Button type="submit" disabled={saving}>{saving ? m['common.actions.saving']() : m['common.actions.save']()}</Button></div>
        </form>
      </DialogContent>
    </Dialog>
  );
}
