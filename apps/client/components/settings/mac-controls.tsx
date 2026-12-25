import { invoke } from '@tauri-apps/api/core';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useSettings } from '@/hooks/use-settings';
import { useTRPC } from '@/providers/query-provider';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';
import { decideLockKey } from '@/lib/screen-lock-keys';
import { InstantSetting } from './instant-setting';
import { SettingsGroup, rowClass, rowTitle, rowDescription, selectTrigger, subtleButton } from './settings-ui';

const key = 'emayl.screenLock';
const mac = (action:string, sound=false) => invoke<boolean>('mac_control',{action,sound}).catch(() => false);
// False only when the native shell says its bridge is compiled out; a browser
// or an old shell without the probe counts as available (nothing to lock there).
const bridgeAvailable = () => invoke<boolean>('mac_control',{action:'available'}).catch(() => true);
// Locks this window now, and every other open window through the shell.
const lock = () => { window.dispatchEvent(new Event('emayl-lock')); void invoke('lock_all_windows',{includeSelf:false}).catch(() => undefined); };
// After enabling: lock the other windows, leave the settings window usable.
const lockOthers = () => { void invoke('lock_all_windows',{includeSelf:false}).catch(() => undefined); };
// Lets the native side hide notification details while the lock is on.
const syncLock = (enabled:boolean) => { void invoke('set_screen_lock',{enabled}).catch(() => undefined); };
const SCREEN_POLL_MS = 3000;
// A gap this long between two ticks means the Mac slept in between.
const SLEEP_GAP_MS = 30000;

export function ScreenLock() {
  const dialog = useRef<HTMLDialogElement>(null);
  const [locked,set] = useState(() => typeof window !== 'undefined' && localStorage.getItem(key)==='1');
  const [busy,pending] = useState(false);
  const [failed,error] = useState(false);
  useEffect(() => {
    // Without the native bridge nothing can unlock the screen, so never lock.
    let bridge = true;
    void bridgeAvailable().then(ok => {
      bridge = ok;
      if(!ok && localStorage.getItem(key)==='1') { localStorage.setItem(key,'0'); syncLock(false); }
    });
    const show = () => { if(bridge && localStorage.getItem(key)==='1') set(true); };
    const keyboard = (e:KeyboardEvent) => {
      const decision = decideLockKey({locked,enabled:localStorage.getItem(key)==='1',metaKey:e.metaKey,ctrlKey:e.ctrlKey,shiftKey:e.shiftKey,code:e.code});
      if(decision.preventDefault) e.preventDefault();
      if(decision.swallow) e.stopImmediatePropagation();
      if(decision.lockNow) show();
    };
    let timer:number | undefined;
    const background = () => { clearTimeout(timer); timer = window.setTimeout(show, 60000); };
    const foreground = () => clearTimeout(timer);
    // Lock when the Mac's screen locks or after it slept, not just on blur.
    let last = Date.now();
    const watch = window.setInterval(() => {
      const now = Date.now(), slept = now - last > SLEEP_GAP_MS;
      last = now;
      if(localStorage.getItem(key)!=='1' || locked) return;
      if(slept) show();
      else void mac('screenLocked').then(on => { if(on) show(); });
    },SCREEN_POLL_MS);
    // Native menu "Lock OpenMayl" (⇧⌘L) reaches every window.
    let unlistenMenu: (() => void) | undefined, gone = false;
    Promise.all([import('@tauri-apps/api/event'),import('@tauri-apps/api/window')]).then(([{listen},{getCurrentWindow}]) => listen<{except?:string}|null>('menu:lock-emayl',e => { if(e.payload?.except && e.payload.except===getCurrentWindow().label) return; show(); })).then(un => { if(gone) un(); else unlistenMenu = un; }).catch(() => undefined);
    window.addEventListener('emayl-lock',show);
    window.addEventListener('keydown',keyboard,true);
    window.addEventListener('blur',background);
    window.addEventListener('focus',foreground);
    return () => {
      foreground();
      gone = true; unlistenMenu?.();
      window.clearInterval(watch);
      window.removeEventListener('emayl-lock',show);
      window.removeEventListener('keydown',keyboard,true);
      window.removeEventListener('blur',background);
      window.removeEventListener('focus',foreground);
    };
  },[locked]);
  // Layout effect: a locked window never paints its mail before the lock.
  useLayoutEffect(() => {
    if(locked) { if(!dialog.current?.open) dialog.current?.showModal(); }
    else dialog.current?.close();
  },[locked]);
  useEffect(() => { syncLock(localStorage.getItem(key)==='1'); },[]);
  return <dialog ref={dialog} onCancel={e=>e.preventDefault()} aria-label={m['pages.settings.ui.lockedLabel']()}
    className="m-auto rounded-2xl bg-background p-8 text-center text-foreground backdrop:bg-background">
    <h2 className="mb-4 text-lg font-medium">{m['pages.settings.ui.lockedLabel']()}</h2>
    <Button disabled={busy} onClick={async()=>{
      pending(true);
      const ok = await mac('authenticate');
      pending(false); error(!ok);
      if(ok) set(false);
    }}>{busy ? m['pages.settings.ui.checking']() : m['pages.settings.ui.unlock']()}</Button>
    {failed && <p role="alert" className="mt-3 text-sm">{m['pages.settings.ui.unlockFailed']()}</p>}
  </dialog>;
}

export function LockSettings(){
  const [on,set] = useState(()=>typeof window !== 'undefined' && localStorage.getItem(key)==='1');
  const [busy,pending] = useState(false);
  const [failed,error] = useState(false);
  const bridge = useQuery({queryKey:['mac-bridge'],queryFn:bridgeAvailable,staleTime:Infinity});
  // No native bridge: a lock could never be opened again, so don't offer it.
  if(bridge.data===false) return null;
  return <SettingsGroup><div className={rowClass} data-setting="lock">
    <div className="flex-1"><p className={rowTitle}>{m['pages.settings.ui.lockTitle']()}</p>
      <p className={rowDescription}>{m['pages.settings.ui.lockDescription']()}</p>
      {failed && <p role="alert">{m['pages.settings.ui.lockFailed']()}</p>}
    </div>
    {on && <Button type="button" className={subtleButton} onClick={lock}>{m['pages.settings.ui.lockNow']()}</Button>}
    <Switch aria-label={m['pages.settings.ui.lockTitle']()} disabled={busy} checked={on} onCheckedChange={async value=>{
      pending(true);
      const ok = await mac('authenticate');
      if(ok){ localStorage.setItem(key,value?'1':'0'); syncLock(value); set(value); if(value) lockOthers(); }
      error(!ok); pending(false);
    }}/>
  </div></SettingsGroup>;
}

export function DesktopAlerts(){
  const {data,refetch} = useSettings();
  const trpc = useTRPC();
  const save = useMutation(trpc.settings.save.mutationOptions());
  const permission = useQuery({queryKey:['mac-alerts'],queryFn:()=>mac('status'),refetchOnWindowFocus:'always'});
  const [status,set] = useState('');
  const [busy,pending] = useState(false);
  const bridge = useQuery({queryKey:['mac-bridge'],queryFn:bridgeAvailable,staleTime:Infinity});
  const enabled = !!data?.settings.desktopAlerts;
  // No native bridge: alerts cannot be posted, so hide the controls.
  if(bridge.data===false) return null;
  return <div className="mt-5 space-y-3">
    <SettingsGroup><div className={rowClass} data-setting="macAlerts">
      <div className="flex-1"><p className={rowTitle}>{m['pages.settings.ui.macTitle']()}</p>
        <p className={rowDescription}>{m['pages.settings.ui.macDescription']()}</p>
        <p role="status" className="mt-1 text-xs">{status || (enabled && permission.data===false ? m['pages.settings.ui.macAllow']() : '')}</p>
      </div>
      {enabled && <Button type="button" className={subtleButton} onClick={async()=>set(await mac('test', data?.settings.alertSound) ? m['pages.settings.ui.macTestOk']() : m['pages.settings.ui.macTestFail']())}>{m['pages.settings.ui.macTest']()}</Button>}
      <Switch aria-label={m['pages.settings.ui.macTitle']()} checked={enabled} disabled={busy || !data} onCheckedChange={async value=>{
        pending(true); set('');
        try {
          if(value && !await mac('request')) { set(m['pages.settings.ui.macAllow']()); return; }
          await save.mutateAsync({desktopAlerts:value});
          await Promise.all([refetch(),permission.refetch()]);
        } catch { set(m['pages.settings.ui.macUpdateFail']()); } finally { pending(false); }
      }}/>
    </div></SettingsGroup>
    {enabled && <>
      <PreviewSetting/>
      <InstantSetting anchor="alertSound" name="alertSound" title={m['pages.settings.ui.soundTitle']()} description={m['pages.settings.ui.soundDescription']()}/>
      <InstantSetting anchor="nightQuiet" name="nightQuiet" title={m['pages.settings.ui.quietTitle']()} description={m['pages.settings.ui.quietDescription']()}/>
    </>}
  </div>;
}

function PreviewSetting(){
  const {data,refetch} = useSettings();
  const trpc = useTRPC();
  const save = useMutation(trpc.settings.save.mutationOptions());
  const value = data?.settings.notificationPreview ?? 'hidden';
  return <SettingsGroup><div className={rowClass} data-setting="notificationPreview">
    <div className="flex-1"><p className={rowTitle}>{m['pages.settings.ui.previewTitle']()}</p>
      <p className={rowDescription}>{m['pages.settings.ui.previewDescription']()}</p></div>
    <Select value={value} disabled={!data || save.isPending}
      onValueChange={next => save.mutate({notificationPreview:next as 'hidden'|'sender'|'details'},{
        onSuccess:() => void refetch(), onError:() => toast.error(m['common.settings.failedToSave']()),
      })}>
      <SelectTrigger className={selectTrigger} aria-label={m['pages.settings.ui.previewTitle']()}><SelectValue/></SelectTrigger>
      <SelectContent>
        <SelectItem value="hidden" className="text-[13px]">{m['pages.settings.ui.previewHidden']()}</SelectItem>
        <SelectItem value="sender" className="text-[13px]">{m['pages.settings.ui.previewSender']()}</SelectItem>
        <SelectItem value="details" className="text-[13px]">{m['pages.settings.ui.previewDetails']()}</SelectItem>
      </SelectContent>
    </Select>
  </div></SettingsGroup>;
}

export function Diagnostics(){
  const cache=useQueryClient();
  const [result,set]=useState('');
  const report=useMutation({mutationFn:()=>invoke<string>('export_diagnostics')});
  return <SettingsGroup>
    <div className={rowClass} data-setting="diagnostics">
      <div className="flex-1"><p className={rowTitle}>{m['pages.settings.ui.diagnostics']()}</p>
        <p className={rowDescription}>{m['pages.settings.ui.diagnosticsDescription']()}</p>
        <p role="status" className="break-all text-xs">{report.data || (report.isError && m['pages.settings.ui.reportFailed']())}</p>
      </div>
      <Button className={subtleButton} disabled={report.isPending} onClick={()=>report.mutate()}>{m['pages.settings.ui.saveReport']()}</Button>
    </div>
    <div className={rowClass} data-setting="tempViews">
      <div className="flex-1"><p className={rowTitle}>{m['pages.settings.ui.tempViews']()}</p>
        <p className={rowDescription}>{m['pages.settings.ui.tempViewsDescription']()}</p>
        <p role="status" className="text-xs">{result}</p>
      </div>
      <Button className={subtleButton} onClick={()=>{
        const views=cache.getQueryCache().findAll({type:'inactive',fetchStatus:'idle',predicate:q=>Array.isArray(q.queryKey[0]) && q.queryKey[0][0]==='mail' && q.getObserversCount()===0});
        views.forEach(q=>cache.getQueryCache().remove(q));
        set(views.length ? m['pages.settings.ui.viewsCleared']() : m['pages.settings.ui.noViews']());
      }}>{m['pages.settings.ui.clearViews']()}</Button>
    </div>
  </SettingsGroup>;
}
