import { useQueryClient } from '@tanstack/react-query';
import { useState, type ReactNode } from 'react';
import { filesProblem } from './actions';
import { Crumbs, driveName, FolderList, placeOf, type Place } from './folder-list';
import '@/components/calendar/calendar.css';
import { field, primaryButton } from '@/components/settings/settings-ui';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { connectFiles, FilesError, type Drive, type Entry, type Folder } from '@/lib/files';
import { m } from '@/paraglide/messages';

export function ConnectDialog({ onClose, onDone }: { onClose: () => void; onDone: (drive: string) => void }) {
  const queries = useQueryClient();
  const [address, setAddress] = useState('');
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [problem, setProblem] = useState('');
  const [busy, setBusy] = useState(false);
  const connect = async () => {
    setBusy(true);
    setProblem('');
    try {
      const id = await connectFiles(address, username.trim(), password);
      await queries.invalidateQueries({ queryKey: ['files'] });
      onDone(`webdav:${id}`);
      onClose();
    } catch (error) {
      const code = error instanceof FilesError ? error.code : '';
      setProblem(code === 'bad_address' ? m['common.calendar.badServer']() : code === 'auth' || code === 'offline' ? filesProblem(error) : m['common.files.noServer']());
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent>
        <DialogTitle>{m['common.calendar.connectTitle']()}</DialogTitle>
        <DialogDescription className="mt-2">{m['common.files.connectHelp']()}</DialogDescription>
        <form className="mt-5 space-y-3" noValidate onSubmit={(e) => { e.preventDefault(); void connect(); }}>
          <label className="block space-y-1.5 text-sm font-medium"><span>{m['pages.settings.connections.imap.host']()}</span>
            <Input autoFocus className={field} value={address} placeholder="cloud.example.com" autoCapitalize="none" spellCheck={false} onChange={(e) => setAddress(e.target.value)} /></label>
          <label className="block space-y-1.5 text-sm font-medium"><span>{m['pages.settings.connections.imap.username']()}</span>
            <Input className={field} value={username} autoCapitalize="none" spellCheck={false} onChange={(e) => setUsername(e.target.value)} /></label>
          <label className="block space-y-1.5 text-sm font-medium"><span>{m['pages.settings.connections.imap.password']()}</span>
            <Input className={field} type="password" value={password} onChange={(e) => setPassword(e.target.value)} /></label>
          {problem && <p role="alert" className="text-danger-accent text-sm">{problem}</p>}
          <div className="flex justify-end pt-2"><Button type="submit" className={primaryButton} disabled={busy || !address.trim() || !password}>{busy ? m['pages.settings.ui.checking']() : m['pages.settings.connections.imap.connect']()}</Button></div>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** A name for a new folder, or a new name for something. */
export function NameDialog({ title, action, initial = '', onClose, onSave }: { title: string; action: string; initial?: string; onClose: () => void; onSave: (name: string) => Promise<void> }) {
  const [name, setName] = useState(initial);
  const [problem, setProblem] = useState('');
  const [busy, setBusy] = useState(false);
  const save = async () => {
    if (name.trim() === initial) return onClose();
    setBusy(true);
    setProblem('');
    try {
      await onSave(name);
      onClose();
    } catch (error) {
      setProblem(filesProblem(error));
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent aria-describedby={undefined} className="max-w-[400px]">
        <DialogTitle>{title}</DialogTitle>
        <form className="mt-4 space-y-3" noValidate onSubmit={(e) => { e.preventDefault(); void save(); }}>
          <Input autoFocus className={field} value={name} aria-label={title} maxLength={120} onChange={(e) => setName(e.target.value)}
            // The ending stays unless someone means to change it.
            onFocus={(e) => e.target.setSelectionRange(0, initial.lastIndexOf('.') > 0 ? initial.lastIndexOf('.') : initial.length)} />
          {problem && <p role="alert" className="text-danger-accent text-sm">{problem}</p>}
          <div className="flex justify-end pt-2"><Button type="submit" aria-label={action} disabled={busy || !name.trim()}>{action}</Button></div>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Finds a file, or with `folders` a place to put one. */
export function PickDialog({ title, drives, folders, hide, actions, onClose }: {
  title: string;
  drives: Drive[];
  folders?: boolean;
  /** Something being moved cannot go into itself. */
  hide?: string;
  actions: (drive: Drive, entry: Entry | null, folder: Folder) => ReactNode;
  onClose: () => void;
}) {
  const [key, setKey] = useState(drives[0]!.key);
  const [place, setPlace] = useState<Place>([]);
  const [entry, setEntry] = useState<Entry | null>(null);
  const drive = drives.find((d) => d.key === key) ?? drives[0]!;
  const go = (to: Place) => { setPlace(to); setEntry(null); };
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent aria-describedby={undefined} className="cal flex h-[min(560px,80vh)] max-w-[520px] flex-col">
        <DialogTitle className="truncate pr-8">{title}</DialogTitle>
        {drives.length > 1 && (
          <select className="cal-search mt-4 w-full! shrink-0" aria-label={m['common.files.title']()} value={drive.key} onChange={(e) => { setKey(e.target.value); go([]); }}>
            {drives.map((d) => <option key={d.key} value={d.key}>{d.kind === 'dryve' ? `Dryve, ${d.name}` : driveName(d)}</option>)}
          </select>
        )}
        <div className="-mx-2 mt-3 flex shrink-0"><Crumbs drive={drive} place={place} onGo={go} /></div>
        <div className="-mx-2 mt-1 min-h-0 flex-1 overflow-y-auto">
          <FolderList drive={drive} place={place} only={folders ? 'folders' : undefined} hide={hide} chosen={entry?.id ?? ''}
            onFolder={(e) => go([...place, { id: e.id, name: e.name }])} onFile={setEntry} />
        </div>
        <div className="flex shrink-0 justify-end gap-2 pt-4">{actions(drive, entry, placeOf(place))}</div>
      </DialogContent>
    </Dialog>
  );
}
