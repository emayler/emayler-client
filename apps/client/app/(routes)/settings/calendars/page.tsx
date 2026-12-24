import { useState } from 'react';
import { toast } from 'sonner';
import { useEmayler } from '@/components/connection/use-emayler';
import { SettingsCard } from '@/components/settings/settings-card';
import { field, primaryButton, SettingsGroup, SettingsRow, subtleButton } from '@/components/settings/settings-ui';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { DavError } from '@/lib/dav/client';
import { connectServer, davState, disconnectServer, syncDav, useDav, type Problem, type Server } from '@/lib/dav/store';
import { m } from '@/paraglide/messages';

export default function CalendarsPage() {
  const { servers, problems, syncing } = useDav();
  const emayler = useEmayler();
  const [adding, setAdding] = useState<Server | null>(null);
  const status = (s: Server, problem: Problem | undefined) => {
    if (!s.calendars && !s.contacts) return m['common.calendar.notConnected']();
    if (problem === 'auth') return s.emayler ? m['common.calendar.approveNote']() : m['common.calendar.refused']();
    if (problem === 'soon') return m['common.calendar.soon']();
    if (problem) return m['common.calendar.serverDown']();
    return syncing ? m['pages.settings.ui.syncing']() : m['common.calendar.upToDate']();
  };
  // A sync can end within a blink, so it says how it went.
  const syncNow = async () => {
    await syncDav();
    const found = Object.values(davState().problems);
    if (found.length === 0) toast.success(m['common.calendar.upToDate']());
    else if (found.every((p) => p === 'soon')) toast.info(m['common.calendar.soon']());
    else toast.error(found.includes('auth') ? m['common.calendar.refused']() : m['common.calendar.serverDown']());
  };
  return (
    <SettingsCard
      title={m['common.calendar.syncTitle']()}
      description={m['common.calendar.syncDescription']()}
      action={<Button variant="secondary" size="sm" disabled={syncing} onClick={() => void syncNow()}>{syncing ? m['pages.settings.ui.syncing']() : m['pages.settings.ui.syncNow']()}</Button>}
    >
      <SettingsGroup>
        {servers.map((s) => {
          const problem = problems[`${s.account} calendars`] ?? problems[`${s.account} contacts`];
          return (
            <SettingsRow key={s.account} title={s.email} description={status(s, problem)}>
              {s.emayler && problem === 'auth' && (
                <Button className={primaryButton} disabled={emayler.waiting} onClick={() => void emayler.connect(s.email).then(() => syncDav())}>{m['common.calendar.approve']()}</Button>
              )}
              {s.custom && <Button className={subtleButton} onClick={() => void disconnectServer(s.account)}>{m['common.calendar.disconnect']()}</Button>}
              {((!s.calendars && !s.contacts) || (!s.emayler && problem === 'auth')) && (
                <Button className={subtleButton} onClick={() => setAdding(s)}>{m['pages.settings.connections.imap.connect']()}</Button>
              )}
            </SettingsRow>
          );
        })}
      </SettingsGroup>
      {emayler.problem && <p role="alert" className="text-danger-accent text-sm">{emayler.problem}</p>}
      {adding && <ServerDialog server={adding} onClose={() => setAdding(null)} />}
    </SettingsCard>
  );
}

function ServerDialog({ server, onClose }: { server: Server; onClose: () => void }) {
  const [address, setAddress] = useState(server.custom ? (server.calendars ?? '') : '');
  const [username, setUsername] = useState(server.email);
  const [password, setPassword] = useState('');
  const [problem, setProblem] = useState('');
  const [busy, setBusy] = useState(false);
  const connect = async () => {
    const typed = address.trim();
    const url = typed.includes('://') ? typed : `https://${typed}`;
    if (!typed || !URL.canParse(url) || !url.startsWith('https://')) return setProblem(m['common.calendar.badServer']());
    setBusy(true);
    setProblem('');
    try {
      await connectServer(server, { server: url, username: username.trim(), password });
      onClose();
    } catch (error) {
      setProblem(error instanceof DavError && error.code === 'auth' ? m['common.calendar.refused']() : m['common.calendar.noServer']());
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent>
        <DialogTitle>{m['common.calendar.connectTitle']()}</DialogTitle>
        <DialogDescription className="mt-2">{m['common.calendar.connectHelp']()}</DialogDescription>
        <form className="mt-5 space-y-3" noValidate onSubmit={(e) => { e.preventDefault(); void connect(); }}>
          <label className="block space-y-1.5 text-sm font-medium"><span>{m['pages.settings.connections.imap.host']()}</span>
            <Input autoFocus className={field} value={address} placeholder="dav.example.com" autoCapitalize="none" spellCheck={false} onChange={(e) => setAddress(e.target.value)} /></label>
          <label className="block space-y-1.5 text-sm font-medium"><span>{m['pages.settings.connections.imap.username']()}</span>
            <Input className={field} value={username} autoCapitalize="none" spellCheck={false} onChange={(e) => setUsername(e.target.value)} /></label>
          <label className="block space-y-1.5 text-sm font-medium"><span>{m['pages.settings.connections.imap.password']()}</span>
            <Input className={field} type="password" value={password} onChange={(e) => setPassword(e.target.value)} /></label>
          {problem && <p role="alert" className="text-danger-accent text-sm">{problem}</p>}
          <div className="flex justify-end pt-2"><Button type="submit" className={primaryButton} disabled={busy || !password}>{busy ? m['pages.settings.ui.checking']() : m['pages.settings.connections.imap.connect']()}</Button></div>
        </form>
      </DialogContent>
    </Dialog>
  );
}
