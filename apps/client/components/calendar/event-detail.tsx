import { AlignLeft, Clock, MapPin, Pencil, Trash2, Users, X } from 'lucide-react';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import type { Occurrence } from '@/lib/dav/calendar';
import { m } from '@/paraglide/messages';
import { addDays, fmtLongDate, fmtRange, fmtRepeat, fmtSpan, fmtTimes, sameDay } from './dates';
import { AnswerButtons } from './answer';
import { colorOf } from './state';

const RSVP = {
  accepted: () => m['common.calendar.accepted'](),
  declined: () => m['common.calendar.declined'](),
  tentative: () => m['common.calendar.maybe'](),
  needs_action: () => m['common.calendar.noReply'](),
};
export const reminderText = (minutes: number): string =>
  minutes === 0 ? m['common.calendar.atStart']() : m['common.calendar.before']({ time: fmtSpan(minutes) });

export function EventDetail({ occurrence, onClose, onEdit, onDelete }: { occurrence: Occurrence; onClose: () => void; onEdit: () => void; onDelete: () => void }) {
  const { event, start, end, title, location } = occurrence;
  const last = event.allDay ? addDays(end, -1) : end;
  const repeat = fmtRepeat(event.rrule);
  const people = event.attendees.filter((a) => a.isOrganizer || a.email);
  const mayEdit = !event.calendar.readOnly;
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent aria-describedby={undefined} className="cal cal-dialog">
        <div className="cal-dialog-head">
          <DialogTitle className="cal-dialog-title">{title || m['common.calendar.untitled']()}</DialogTitle>
          <span className="cal-dialog-tools">
            {mayEdit && (
              <>
                <button type="button" className="cal-icon" aria-label={m['common.calendar.editEvent']()} onClick={onEdit}><Pencil size={18} strokeWidth={1.8} /></button>
                <button type="button" className="cal-icon" aria-label={m['common.calendar.deleteEvent']()} onClick={onDelete}><Trash2 size={18} strokeWidth={1.8} /></button>
              </>
            )}
            <button type="button" className="cal-icon" aria-label={m['common.actions.close']()} onClick={onClose}><X size={20} strokeWidth={1.8} /></button>
          </span>
        </div>
        <div className="cal-row">
          <Clock size={18} strokeWidth={1.8} aria-hidden="true" />
          <div>
            <p>{sameDay(start, last) ? fmtLongDate(start) : fmtRange(start, last, { weekday: 'short', month: 'long', day: 'numeric' })}</p>
            {event.allDay ? <p>{m['common.calendar.allDay']()}</p> : <p>{fmtTimes(start, end)}</p>}
            {repeat && <p className="is-dim">{repeat}</p>}
            {event.reminder !== null && <p className="is-dim">{reminderText(event.reminder)}</p>}
          </div>
        </div>
        {location && (
          <div className="cal-row">
            <MapPin size={18} strokeWidth={1.8} aria-hidden="true" />
            {/^https?:\/\/\S+$/.test(location) ? <a href={location} target="_blank" rel="noreferrer">{location}</a> : <p>{location}</p>}
          </div>
        )}
        {people.length > 0 && (
          <div className="cal-row">
            <Users size={18} strokeWidth={1.8} aria-hidden="true" />
            <ul aria-label={m['common.calendar.guests']()}>
              {people.map((a) => (
                <li key={a.email} className="cal-guest">
                  <span title={a.email}>{a.displayName || a.email}</span>
                  <span className="is-dim">{a.isOrganizer ? m['common.calendar.organizer']() : RSVP[a.rsvp]()}</span>
                </li>
              ))}
            </ul>
          </div>
        )}
        {event.description && (
          <div className="cal-row">
            <AlignLeft size={18} strokeWidth={1.8} aria-hidden="true" />
            <p className="cal-notes">{event.description}</p>
          </div>
        )}
        {mayEdit && event.organizerEmail && <div className="cal-answer"><AnswerButtons account={event.calendar.account} event={event} raw={event.item.text} /></div>}
        <div className="cal-row">
          <span className="cal-swatch" style={{ background: colorOf(event.calendar) }} aria-hidden="true" />
          <p className="is-dim">{event.calendar.name}</p>
        </div>
      </DialogContent>
    </Dialog>
  );
}
