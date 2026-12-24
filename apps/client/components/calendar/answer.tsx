import { CalendarDays, MapPin } from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { useMemo, useState } from 'react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { decodeBase64ToBytes } from '@/lib/attachments';
import { localZone } from '@/lib/dav/calendar';
import { answerGiven, answerInvite, CalendarNotUpdated, findEvent } from '@/lib/dav/invites';
import { readInvite, type Answer, type DavEvent, type Invite } from '@/lib/dav/resource';
import { removeItem, useDav } from '@/lib/dav/store';
import { m } from '@/paraglide/messages';
import { useTRPC } from '@/providers/query-provider';
import type { Attachment } from '@/types';
import { fmtRepeat, formatWhen } from './dates';
import { saveProblem } from './save-problem';

/** The addresses this account sends and receives as; `main` is its own. */
export function useMine(account: string): { all: Set<string>; main: string } {
  const trpc = useTRPC();
  const { data } = useQuery(trpc.mail.getEmailAliases.queryOptions({ accountId: account }, { enabled: !!account, staleTime: 60_000 }));
  return useMemo(() => {
    const rows = (data ?? []).filter((a) => a.primary || !a.expiresAt || a.expiresAt > Date.now());
    return { main: (rows.find((a) => a.primary)?.email ?? '').toLowerCase(), all: new Set(rows.map((a) => a.email.toLowerCase())) };
  }, [data]);
}

const ANSWERS: { id: Answer; label: () => string; given: () => string }[] = [
  { id: 'accepted', label: () => m['common.calendar.accept'](), given: () => m['common.calendar.accepted']() },
  { id: 'tentative', label: () => m['common.calendar.maybe'](), given: () => m['common.calendar.maybe']() },
  { id: 'declined', label: () => m['common.calendar.decline'](), given: () => m['common.calendar.declined']() },
];

/** Accept, Maybe, Decline; once answered, the answer and a way to change it. */
export function AnswerButtons({ account, event, raw }: { account: string; event: DavEvent; raw: string }) {
  useDav();
  const mine = useMine(account);
  const [changing, setChanging] = useState(false);
  const [busy, setBusy] = useState(false);
  // Invited through a list or a forward, the answer comes from the main address.
  const me = event.attendees.find((a) => mine.all.has(a.email))?.email ?? mine.main;
  if (!me || !event.organizerEmail || mine.all.has(event.organizerEmail)) return null;
  const given = answerGiven(account, event, me);
  const answer = async (id: Answer) => {
    setBusy(true);
    try {
      await answerInvite({ account, me, event, raw, answer: id });
      toast.success(m['common.calendar.answerSent']());
      setChanging(false);
    } catch (error) {
      toast.error(error instanceof CalendarNotUpdated ? m['common.calendar.answerNotKept']() : m['common.calendar.answerFailed']());
    } finally {
      setBusy(false);
    }
  };
  if (given && !changing) {
    return (
      <div className="flex items-center gap-3 text-[15px]">
        <span className="font-medium">{ANSWERS.find((a) => a.id === given)!.given()}</span>
        <Button variant="secondary" size="sm" onClick={() => setChanging(true)}>{m['common.calendar.changeAnswer']()}</Button>
      </div>
    );
  }
  return (
    <div role="group" aria-label={m['common.calendar.invitation']()} className="flex flex-wrap gap-2">
      {ANSWERS.map((a, i) => (
        <Button key={a.id} size="sm" variant={i === 0 ? 'default' : 'secondary'} disabled={busy} onClick={() => void answer(a.id)}>{a.label()}</Button>
      ))}
    </div>
  );
}

const isCalendar = (a: Pick<Attachment, 'mimeType' | 'filename'>) => /^(text\/calendar|application\/ics)/i.test(a.mimeType) || /\.ics$/i.test(a.filename);

/** The invitation in an email, and its other files. Gmail attaches the same invitation twice. */
export function splitInvite<T extends Pick<Attachment, 'mimeType' | 'filename' | 'body' | 'size'>>(attachments: T[]): { invite: Invite | null; files: T[] } {
  for (const file of attachments.filter(isCalendar)) {
    if (!file.body || file.size > 500_000) continue;
    try {
      const invite = readInvite(new TextDecoder().decode(decodeBase64ToBytes(file.body)), localZone());
      if (invite) return { invite, files: attachments.filter((a) => !isCalendar(a)) };
    } catch {
      // Not a calendar file after all: it stays a file.
    }
  }
  return { invite: null, files: attachments };
}

export function InvitationCard({ account, invite }: { account: string; invite: Invite }) {
  useDav();
  const { event, method, raw } = invite;
  const own = findEvent(account, event.uid);
  const organizer = event.attendees.find((a) => a.isOrganizer)?.displayName || event.organizerEmail;
  const repeat = fmtRepeat(event.rrule);
  const remove = () => own && removeItem(own.calendar, own.item)
    .then(() => toast.success(m['common.calendar.eventDeleted']()), (error: unknown) => toast.error(saveProblem(error)));
  // One cancelled day of a repeating event leaves the others in place.
  const oneDay = /^RECURRENCE-ID/im.test(raw);
  return (
    <section aria-label={m['common.calendar.invitation']()} className="bg-muted mb-6 max-w-[520px] space-y-3 rounded-2xl p-5 text-[15px]">
      <div>
        <h3 className="text-lg font-semibold tracking-tight break-words">{event.title || m['common.calendar.untitled']()}</h3>
        {organizer && <p className="text-muted-foreground break-words">{organizer}</p>}
      </div>
      <p className="flex gap-3">
        <CalendarDays className="text-muted-foreground mt-0.5 size-[18px] shrink-0" strokeWidth={1.8} aria-hidden="true" />
        <span>{formatWhen(event)}{repeat && <span className="text-muted-foreground block">{repeat}</span>}</span>
      </p>
      {event.location && (
        <p className="flex gap-3">
          <MapPin className="text-muted-foreground mt-0.5 size-[18px] shrink-0" strokeWidth={1.8} aria-hidden="true" />
          <span className="min-w-0 break-words">{event.location}</span>
        </p>
      )}
      <div className="pt-1">
        {method === 'CANCEL' ? (
          <div className="flex flex-wrap items-center gap-3">
            <span>{m['common.calendar.inviteCancelled']()}</span>
            {own && !oneDay && !own.calendar.readOnly && <Button variant="secondary" size="sm" onClick={() => void remove()}>{m['common.calendar.removeEvent']()}</Button>}
          </div>
        ) : own && own.event.sequence > event.sequence ? (
          <p>{m['common.calendar.inviteUpdated']()}</p>
        ) : (
          <AnswerButtons account={account} event={event} raw={raw} />
        )}
      </div>
    </section>
  );
}
