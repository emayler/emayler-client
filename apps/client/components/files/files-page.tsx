import { useQueryClient } from '@tanstack/react-query';
import { ChevronDown, Ellipsis, FolderClosed, Plus } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import { attempt, copyLink, download, filesProblem, upload } from './actions';
import { ConnectDialog, NameDialog, PickDialog } from './dialogs';
import { Crumbs, driveName, FolderList, placeOf, type Place } from './folder-list';
import { ConfirmDelete } from '@/components/calendar/confirm-delete';
import '@/components/calendar/calendar.css';
import { useEmayler } from '@/components/connection/use-emayler';
import { ZenNavigation } from '@/components/mail/zen-navigation';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu';
import { TitlebarDragRegion } from '@/components/ui/titlebar-drag-region';
import { useTrafficLightInset } from '@/hooks/use-traffic-light-inset';
import { disconnectFiles, makeFolder, moveEntry, openEntry, refreshDrive, removeEntry, renameEntry, restoreEntry, SHARED, typeOf, useDrives, type Drive, type Entry } from '@/lib/files';
import { cn } from '@/lib/utils';
import { m } from '@/paraglide/messages';

type Ask = { kind: 'connect' | 'folder' } | { kind: 'rename' | 'move' | 'delete'; entry: Entry } | { kind: 'disconnect'; drive: Drive };

export function FilesPage() {
  const queries = useQueryClient();
  const { data: drives, isPending } = useDrives();
  const emayler = useEmayler();
  const [key, setKey] = useState('');
  const [place, setPlace] = useState<Place>([]);
  const [find, setFind] = useState('');
  const [ask, setAsk] = useState<Ask | null>(null);
  const [picture, setPicture] = useState<{ name: string; url: string } | null>(null);
  const [over, setOver] = useState(false);
  const file = useRef<HTMLInputElement>(null);
  const inset = useTrafficLightInset();
  const drive = drives?.find((d) => d.key === key) ?? drives?.[0];
  const canAdd = !!drive && !drive.approve && placeOf(place) !== SHARED;
  const done = () => setAsk(null);

  useEffect(() => () => { if (picture) URL.revokeObjectURL(picture.url); }, [picture]);

  const go = (to: Place) => { setPlace(to); setFind(''); };
  const open = (to: string) => { setKey(to); go([]); };
  const send = async (files: File[]) => {
    if (!drive || !canAdd) return;
    const folder = placeOf(place);
    for (const f of files) await upload(queries, drive, folder, f);
  };
  const show = async (entry: Entry) => {
    // Pictures open here. The app never opens other files itself, so those are saved.
    if (!drive) return;
    if (!typeOf(entry.name).startsWith('image/') || entry.bytes > 30 * 1024 * 1024) return download(drive, entry);
    await attempt(async () => setPicture({ name: entry.name, url: URL.createObjectURL(await openEntry(drive, entry)) }));
  };
  const change = async (run: () => Promise<unknown>) => {
    const ok = await attempt(run);
    if (drive) void refreshDrive(queries, drive);
    return ok;
  };
  const trash = async (d: Drive, entry: Entry) => {
    if (await change(() => removeEntry(d, entry))) {
      toast.success(m['common.files.trashed'](), { description: entry.name, action: { label: m['common.toasts.undo'](), onClick: () => void change(() => restoreEntry(d, entry)) } });
    }
  };

  return (
    <div className="cal cal-page relative"
      onDragOver={(e) => { if (canAdd && e.dataTransfer.types.includes('Files')) { e.preventDefault(); setOver(true); } }}
      onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(false); }}
      onDrop={(e) => { e.preventDefault(); setOver(false); void send(Array.from(e.dataTransfer.items).flatMap((i) => (i.webkitGetAsEntry()?.isFile ? i.getAsFile() ?? [] : []))); }}>
      <input ref={file} type="file" multiple className="hidden" onChange={(e) => {
        const chosen = Array.from(e.target.files ?? []);
        e.target.value = '';
        void send(chosen);
      }} />
      <TitlebarDragRegion className={cn('shrink-0', inset ? 'h-9' : 'h-3')} />
      <header className="flex h-11 shrink-0 items-center gap-2 px-6 max-md:px-4">
        <ZenNavigation />
        <h1 className="text-2xl font-semibold tracking-[-0.03em] max-md:sr-only">{m['common.files.title']()}</h1>
        <TitlebarDragRegion className="min-w-2 flex-1 self-stretch" />
        {drive && (
          <>
            {drives!.length > 1 && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild><button type="button" className="cal-today inline-flex min-w-0 max-w-56 items-center gap-1.5"><span className="truncate">{driveName(drive)}</span><ChevronDown size={16} className="shrink-0" /></button></DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  {drives!.map((d) => (
                    <DropdownMenuItem key={d.key} onSelect={() => open(d.key)}>
                      <span className="min-w-0"><span className="block truncate font-medium">{driveName(d)}</span>{d.kind === 'dryve' && <span className="text-muted-foreground block truncate text-sm">{d.name}</span>}</span>
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuContent>
              </DropdownMenu>
            )}
            <DropdownMenu>
              <DropdownMenuTrigger asChild><button type="button" className="cal-icon" aria-label={m['common.app.more']()}><Ellipsis size={20} strokeWidth={1.8} /></button></DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                <DropdownMenuItem onSelect={() => setAsk({ kind: 'connect' })}>{m['common.calendar.connectTitle']()}</DropdownMenuItem>
                {drive.kind === 'webdav' && <DropdownMenuItem onSelect={() => setAsk({ kind: 'disconnect', drive })}>{m['common.files.disconnect']({ name: drive.name })}</DropdownMenuItem>}
              </DropdownMenuContent>
            </DropdownMenu>
            {canAdd && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild><Button size="sm" className="h-10 max-md:w-10 max-md:px-0" aria-label={m['common.files.new']()}><Plus strokeWidth={2} /><span className="max-md:hidden">{m['common.files.new']()}</span></Button></DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem onSelect={() => file.current?.click()}>{m['common.files.upload']()}</DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => setAsk({ kind: 'folder' })}>{m['common.files.newFolder']()}</DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </>
        )}
      </header>

      {!drive && !isPending && (
        <div className="cal-empty">
          <FolderClosed size={30} strokeWidth={1.5} aria-hidden="true" />
          <h2 className="text-xl font-semibold tracking-[-0.02em]">{m['common.files.emptyTitle']()}</h2>
          <p>{m['common.files.emptyBody']()}</p>
          <Button onClick={() => setAsk({ kind: 'connect' })}>{m['common.calendar.connectTitle']()}</Button>
        </div>
      )}
      {drive?.approve && (
        <div className="cal-empty">
          <FolderClosed size={30} strokeWidth={1.5} aria-hidden="true" />
          <h2 className="text-xl font-semibold tracking-[-0.02em]">Dryve</h2>
          <p>{m['common.files.approveNote']()}<br />{drive.name}</p>
          <Button disabled={emayler.waiting} onClick={() => void emayler.connect(drive.name).then(() => queries.invalidateQueries({ queryKey: ['files'] }))}>{m['common.calendar.approve']()}</Button>
          {emayler.problem && <p role="alert" className="text-danger-accent! mt-2 text-sm">{emayler.problem}</p>}
        </div>
      )}
      {drive && !drive.approve && (
        <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-8 max-md:px-1">
          <div className="mx-auto max-w-[720px]">
            <div className="px-3 pt-3"><input type="search" className="cal-search w-full!" value={find} placeholder={m['common.files.search']()} aria-label={m['common.files.search']()} onChange={(e) => setFind(e.target.value)} /></div>
            <div className="flex py-2"><Crumbs drive={drive} place={place} onGo={go} /></div>
            <FolderList drive={drive} place={place} find={find.trim()} onFolder={(e) => go([...(find ? [] : place), { id: e.id, name: e.name }])} onFile={(e) => void show(e)}
              tools={(e) => e.id !== SHARED && (
                <DropdownMenu>
                  <DropdownMenuTrigger asChild><button type="button" className="cal-icon" aria-label={`${m['common.app.more']()}: ${e.name}`}><Ellipsis size={18} strokeWidth={1.8} /></button></DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    {!e.folder && <DropdownMenuItem onSelect={() => void download(drive, e)}>{m['common.files.download']()}</DropdownMenuItem>}
                    {!e.folder && e.mine && drive.links && <DropdownMenuItem onSelect={() => void copyLink(drive, e)}>{m['common.files.copyLink']()}</DropdownMenuItem>}
                    {e.mine && (
                      <>
                        <DropdownMenuItem onSelect={() => setAsk({ kind: 'rename', entry: e })}>{m['common.files.rename']()}</DropdownMenuItem>
                        <DropdownMenuItem onSelect={() => setAsk({ kind: 'move', entry: e })}>{m['common.files.move']()}</DropdownMenuItem>
                        {drive.kind === 'dryve'
                          ? <DropdownMenuItem onSelect={() => void trash(drive, e)}>{m['common.mail.moveToBin']()}</DropdownMenuItem>
                          : <DropdownMenuItem onSelect={() => setAsk({ kind: 'delete', entry: e })}>{m['common.actions.confirmDelete']()}</DropdownMenuItem>}
                      </>
                    )}
                  </DropdownMenuContent>
                </DropdownMenu>
              )} />
          </div>
        </div>
      )}
      {over && <div className="bg-background/85 pointer-events-none absolute inset-0 z-10 flex items-center justify-center text-xl font-semibold tracking-[-0.02em]">{m['common.files.drop']()}</div>}

      {ask?.kind === 'connect' && <ConnectDialog onClose={done} onDone={open} />}
      {ask?.kind === 'disconnect' && (
        <ConfirmDelete title={m['common.files.disconnect']({ name: ask.drive.name })} body={m['common.files.disconnectBody']()} action={m['common.calendar.disconnect']()} onClose={done}
          onConfirm={() => void attempt(async () => { await disconnectFiles(ask.drive); go([]); await queries.invalidateQueries({ queryKey: ['files', 'drives'] }); })} />
      )}
      {drive && ask?.kind === 'folder' && <NameDialog title={m['common.files.newFolder']()} action={m['common.actions.save']()} onClose={done} onSave={async (name) => { await makeFolder(drive, placeOf(place), name); await refreshDrive(queries, drive); }} />}
      {drive && ask?.kind === 'rename' && <NameDialog title={m['common.files.rename']()} action={m['common.actions.save']()} initial={ask.entry.name} onClose={done} onSave={async (name) => { await renameEntry(drive, ask.entry, name); await refreshDrive(queries, drive); }} />}
      {drive && ask?.kind === 'delete' && <ConfirmDelete title={m['common.files.deleteTitle']({ name: ask.entry.name })} body={m['common.files.deleteBody']()} onClose={done} onConfirm={() => void change(() => removeEntry(drive, ask.entry))} />}
      {drive && ask?.kind === 'move' && (
        <PickDialog title={m['common.files.moveTitle']({ name: ask.entry.name })} drives={[drive]} folders hide={ask.entry.id} onClose={done}
          actions={(d, _, folder) => <Button onClick={() => { done(); void change(() => moveEntry(d, ask.entry, folder)); }}>{m['common.files.moveHere']()}</Button>} />
      )}
      {picture && (
        <Dialog open onOpenChange={(o) => !o && setPicture(null)}>
          <DialogContent aria-describedby={undefined} className="flex w-auto max-w-[min(90vw,1100px)] flex-col gap-4 p-4">
            <DialogTitle className="truncate pr-6 text-[15px]">{picture.name}</DialogTitle>
            <img src={picture.url} alt={picture.name} className="max-h-[78vh] min-h-0 rounded-xl object-contain" onError={() => { setPicture(null); toast.error(filesProblem(null)); }} />
          </DialogContent>
        </Dialog>
      )}
    </div>
  );
}
