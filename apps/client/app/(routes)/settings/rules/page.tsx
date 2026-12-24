import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { toast } from 'sonner';
import { ConfirmDelete } from '@/components/calendar/confirm-delete';
import { addDays, format, fromInput, toInputDate, today } from '@/components/calendar/dates';
import { useEmayler } from '@/components/connection/use-emayler';
import { SettingsCard } from '@/components/settings/settings-card';
import { field, primaryButton, SettingsEmpty, SettingsGroup, SettingsRow, subtleButton } from '@/components/settings/settings-ui';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import {
  addFilter, blockedBy, deleteFilter, filtersOf, saveVacation, settingsKey, settingsProblem, useMailSettings, vacationOf, type Filter, type Vacation,
} from '@/lib/mail-settings';
import { m } from '@/paraglide/messages';

const label = 'grid gap-1.5 text-sm font-medium';

export default function RulesPage() {
  const { accounts, offered } = useMailSettings();
  const [picked, setPicked] = useState('');
  const account = accounts?.find((a) => a.account === picked) ?? accounts?.[0];
  return (
    <SettingsCard
      title={m['pages.settings.rules.title']()}
      description={m['pages.settings.rules.description']()}
      action={account && accounts && accounts.length > 1 && (
        <select className={`${field} h-10 w-auto max-w-60`} aria-label={m['pages.settings.rules.mailbox']()} value={account.account} onChange={(e) => setPicked(e.target.value)}>
          {accounts.map((a) => <option key={a.account} value={a.account}>{a.email}</option>)}
        </select>
      )}
    >
      {!accounts ? null : !account ? <SettingsEmpty>{m['pages.settings.rules.onlyEmayler']()}</SettingsEmpty>
        : offered === false ? (
          <SettingsGroup>
            <SettingsRow title={m['pages.settings.rules.onWeb']()}>
              <Button asChild className={subtleButton}><a href="https://app.emayler.com/settings/filters" target="_blank" rel="noreferrer">{m['pages.settings.rules.openWeb']()}</a></Button>
            </SettingsRow>
          </SettingsGroup>
        ) : offered && <Rules key={account.account} account={account.account} email={account.email} />}
    </SettingsCard>
  );
}

function Rules({ account, email }: { account: string; email: string }) {
  const queries = useQueryClient();
  const emayler = useEmayler();
  const filters = useQuery({ queryKey: settingsKey(account, 'filters'), queryFn: () => filtersOf(account), retry: false });
  const vacation = useQuery({ queryKey: settingsKey(account, 'vacation'), queryFn: () => vacationOf(account), retry: false, staleTime: 0 });
  const [opened] = useState(Date.now);
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<Filter | null>(null);
  const error = filters.error ?? vacation.error;
  if (error) {
    const approve = (error as unknown) === 'approve';
    return (
      <SettingsGroup>
        <SettingsRow title={email} description={approve ? m['pages.settings.rules.approveNote']() : m['common.calendar.serverDown']()}>
          {approve
            ? <Button className={primaryButton} disabled={emayler.waiting} onClick={() => void emayler.connect(email).then(() => queries.resetQueries({ queryKey: ['mail-settings', account] }))}>{m['common.calendar.approve']()}</Button>
            : <Button className={subtleButton} onClick={() => void queries.resetQueries({ queryKey: ['mail-settings', account] })}>{m['common.actions.retry']()}</Button>}
        </SettingsRow>
        {emayler.problem && <p role="alert" className="text-danger-accent px-4 pb-3 text-sm">{emayler.problem}</p>}
      </SettingsGroup>
    );
  }
  // The form starts from the reply as it is now: a remembered copy could be saved over a newer one.
  if (!filters.data || vacation.data === undefined || vacation.dataUpdatedAt < opened) return null;
  const blocked = filters.data.filter((f) => blockedBy(f));
  const rules = filters.data.filter((f) => !blockedBy(f));
  const remove = async (f: Filter) => {
    try {
      await deleteFilter(account, f.id);
      await filters.refetch();
    } catch (e) {
      toast.error(settingsProblem(e));
    }
  };
  return (
    <div className="space-y-8">
      <VacationForm account={account} saved={vacation.data} onSaved={(v) => queries.setQueryData(settingsKey(account, 'vacation'), v)} />
      <section className="space-y-3">
        <div className="flex items-center justify-between gap-3">
          <h2 className="text-base font-semibold">{m['pages.settings.rules.filters']()}</h2>
          <Button className={subtleButton} onClick={() => setAdding(true)}>{m['pages.settings.rules.newFilter']()}</Button>
        </div>
        {rules.length ? (
          <SettingsGroup>
            {rules.map((f) => (
              <SettingsRow key={f.id} title={f.name} description={[...(f.enabled ? [] : [m['pages.settings.rules.off']()]), ...conditionsOf(f), actionOf(f)].join(' · ')}>
                <Button className={subtleButton} onClick={() => setRemoving(f)}>{m['common.actions.confirmDelete']()}</Button>
              </SettingsRow>
            ))}
          </SettingsGroup>
        ) : <SettingsEmpty>{m['pages.settings.rules.noFilters']()}</SettingsEmpty>}
      </section>
      {blocked.length > 0 && (
        <section className="space-y-3">
          <div>
            <h2 className="text-base font-semibold">{m['pages.settings.rules.blocked']()}</h2>
            <p className="text-muted-foreground text-sm">{m['pages.settings.rules.blockedNote']()}</p>
          </div>
          <SettingsGroup>
            {blocked.map((f) => (
              <SettingsRow key={f.id} title={blockedBy(f)}>
                <Button className={subtleButton} onClick={() => void remove(f)}>{m['pages.settings.rules.unblock']()}</Button>
              </SettingsRow>
            ))}
          </SettingsGroup>
        </section>
      )}
      {adding && <FilterDialog account={account} onClose={() => setAdding(false)} onSaved={() => { setAdding(false); void filters.refetch(); }} />}
      {removing && <ConfirmDelete title={m['pages.settings.rules.deleteFilter']()} body={removing.name} onClose={() => setRemoving(null)} onConfirm={() => void remove(removing)} />}
    </div>
  );
}

function conditionsOf({ conditions: c }: Filter): string[] {
  const from = c.from_contains ?? c.from_address;
  return [
    typeof from === 'string' ? m['pages.settings.rules.fromIs']({ text: from }) : '',
    typeof c.subject_contains === 'string' ? m['pages.settings.rules.subjectIs']({ text: c.subject_contains }) : '',
  ].filter(Boolean);
}
function actionOf(f: Filter): string {
  if (f.action === 'forward') return m['pages.settings.rules.forwardsTo']({ address: String(f.action_params.to ?? '') });
  if (f.action.startsWith('move')) return m['pages.settings.rules.movesTo']({ folder: String(f.action_params.folder ?? f.action_params.folder_name ?? '') });
  return m['pages.settings.rules.starIt']();
}

function VacationForm({ account, saved, onSaved }: { account: string; saved: Vacation | null; onSaved: (v: Vacation) => void }) {
  const [on, setOn] = useState(saved?.enabled ?? false);
  const [subject, setSubject] = useState(saved?.subject ?? '');
  const [message, setMessage] = useState(saved?.body_text ?? '');
  const [first, setFirst] = useState((saved?.start_date ?? toInputDate(today())).slice(0, 10));
  const [last, setLast] = useState((saved?.end_date ?? toInputDate(addDays(today(), 14))).slice(0, 10));
  const [problem, setProblem] = useState('');
  const [busy, setBusy] = useState(false);
  const until = saved?.enabled && saved.end_date ? fromInput(saved.end_date.slice(0, 10)) : null;
  const save = async (enabled: boolean) => {
    if (enabled && !message.trim()) return setProblem(m['pages.settings.rules.messageNeeded']());
    if (enabled && first && last && last < first) return setProblem(m['pages.settings.rules.lastAfterFirst']());
    setProblem('');
    setBusy(true);
    try {
      onSaved(await saveVacation(account, { enabled, subject: subject.trim() || null, body_text: message.trim() || null, start_date: first || null, end_date: last || null }));
      toast.success(m['pages.settings.rules.saved']());
    } catch (e) {
      setProblem(settingsProblem(e));
      if (!enabled) setOn(true);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="space-y-3">
      <h2 className="text-base font-semibold">{m['pages.settings.rules.vacation']()}</h2>
      <SettingsGroup>
        <SettingsRow title={m['pages.settings.rules.vacationOn']()} description={until && m['pages.settings.rules.until']({ date: format(until, { dateStyle: 'long' }) })}>
          <Switch aria-label={m['pages.settings.rules.vacation']()} checked={on} disabled={busy} onCheckedChange={(next) => {
            setOn(next);
            setProblem('');
            // Off needs nothing else, so it is saved at once.
            if (!next && saved?.enabled) void save(false);
          }} />
        </SettingsRow>
        {on && (
          <form className="space-y-4 px-4 pt-1 pb-4" noValidate onSubmit={(e) => { e.preventDefault(); void save(true); }}>
            <div className="grid gap-3 sm:grid-cols-2">
              <label className={label}><span>{m['pages.settings.rules.firstDay']()}</span><Input className={field} type="date" value={first} onChange={(e) => setFirst(e.target.value)} /></label>
              <label className={label}><span>{m['pages.settings.rules.lastDay']()}</span><Input className={field} type="date" min={first || undefined} value={last} onChange={(e) => setLast(e.target.value)} /></label>
            </div>
            <label className={label}><span>{m['pages.settings.rules.subject']()}</span><Input className={field} maxLength={200} value={subject} placeholder={m['pages.settings.rules.subjectHint']()} onChange={(e) => setSubject(e.target.value)} /></label>
            <label className={label}><span>{m['pages.settings.rules.message']()}</span><Textarea className="bg-background min-h-28 rounded-xl border-0 text-sm font-normal" value={message} placeholder={m['pages.settings.rules.messageHint']()} onChange={(e) => setMessage(e.target.value)} /></label>
            <div className="flex justify-end"><Button type="submit" className={primaryButton} disabled={busy}>{busy ? m['common.actions.saving']() : m['common.actions.save']()}</Button></div>
          </form>
        )}
        {problem && <p role="alert" className="text-danger-accent px-4 pb-3 text-sm">{problem}</p>}
      </SettingsGroup>
    </section>
  );
}

function FilterDialog({ account, onClose, onSaved }: { account: string; onClose: () => void; onSaved: () => void }) {
  const [from, setFrom] = useState('');
  const [subject, setSubject] = useState('');
  const [action, setAction] = useState<'move' | 'mark_flagged'>('move');
  const [folder, setFolder] = useState('');
  const [problem, setProblem] = useState('');
  const [busy, setBusy] = useState(false);
  const save = async () => {
    const conditions = { ...(from.trim() ? { from_contains: from.trim() } : {}), ...(subject.trim() ? { subject_contains: subject.trim() } : {}) };
    if (!Object.keys(conditions).length) return setProblem(m['pages.settings.rules.conditionNeeded']());
    setBusy(true);
    try {
      await addFilter(account, {
        // Webmail wants a name; what it looks for says more than a made-up one.
        name: [from.trim(), subject.trim()].filter(Boolean).join(', '),
        conditions, action, action_params: action === 'move' ? { folder: folder.trim() || 'Archive' } : {},
      });
      onSaved();
    } catch (e) {
      setProblem(settingsProblem(e));
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent aria-describedby={undefined}>
        <DialogTitle>{m['pages.settings.rules.newFilter']()}</DialogTitle>
        <p className="text-muted-foreground mt-2 text-sm">{m['pages.settings.rules.fromNowOn']()}</p>
        <form className="mt-5 space-y-3" noValidate onSubmit={(e) => { e.preventDefault(); void save(); }}>
          <label className={label}><span>{m['pages.settings.rules.fromContains']()}</span><Input autoFocus className={field} value={from} autoCapitalize="none" spellCheck={false} onChange={(e) => setFrom(e.target.value)} /></label>
          <label className={label}><span>{m['pages.settings.rules.subjectContains']()}</span><Input className={field} value={subject} onChange={(e) => setSubject(e.target.value)} /></label>
          <label className={label}><span>{m['pages.settings.rules.then']()}</span>
            <select className={`${field} h-10 w-full`} value={action} onChange={(e) => setAction(e.target.value as typeof action)}>
              <option value="move">{m['pages.settings.rules.moveIt']()}</option>
              <option value="mark_flagged">{m['pages.settings.rules.starIt']()}</option>
            </select>
          </label>
          {action === 'move' && <label className={label}><span>{m['pages.settings.rules.folder']()}</span><Input className={field} value={folder} placeholder="Archive" onChange={(e) => setFolder(e.target.value)} /></label>}
          {problem && <p role="alert" className="text-danger-accent text-sm">{problem}</p>}
          <div className="flex justify-end pt-2"><Button type="submit" className={primaryButton} disabled={busy}>{busy ? m['common.actions.saving']() : m['common.actions.save']()}</Button></div>
        </form>
      </DialogContent>
    </Dialog>
  );
}
