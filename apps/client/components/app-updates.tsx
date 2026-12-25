import { m } from '@/paraglide/messages';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useEffect, useState } from 'react';

const preference = 'emayl.autoCheckUpdates';
const enabled = () => localStorage.getItem(preference) !== 'off';
const check = (install: string | null = null) =>
  invoke<string | null>('release_update', { install });
const supported = () => isTauri() && navigator.platform.startsWith('Mac');

export function BackgroundUpdates() {
  useEffect(() => {
    if (!supported() || getCurrentWindow().label !== 'main') return;
    const run = async () => {
      // No network checks for a hidden window; the hourly timer re-runs
      // once the window is visible again.
      if (document.visibilityState === 'hidden') return;
      if (!enabled() || !navigator.onLine) return;
      const last = Number(localStorage.getItem('emayl.lastCheck'));
      if (Date.now() - last < 86400000 && last <= Date.now()) return;
      try {
        const version = await check();
        localStorage.setItem('emayl.lastCheck', String(Date.now()));
        if (version && enabled()) {
          const { toast } = await import('sonner');
          toast.info(m['common.toasts.versionAvailable']({ version }), {
            description: m['common.toasts.versionAvailableDescription'](),
            duration: 12000,
          });
        }
      } catch { /* Manual checks surface network and release errors. */ }
    };
    const first = window.setTimeout(run, 15000);
    const timer = window.setInterval(run, 3600000);
    return () => { clearTimeout(first); clearInterval(timer); };
  }, []);
  return null;
}

export function AppUpdates() {
  const [automatic, setAutomatic] = useState(true);
  const [current, setCurrent] = useState('');
  const [available, setAvailable] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState('');
  const [installed, setInstalled] = useState(false);
  useEffect(() => {
    if (!supported()) return;
    setAutomatic(enabled());
    void getVersion().then(setCurrent);
  }, []);
  if (!current) return null;
  async function run() {
    setBusy(true);
    setMessage(
      available
        ? m['common.toasts.updateDownloading']()
        : m['common.toasts.updateChecking'](),
    );
    try {
      const next = await check(available);
      if (available && next) {
        setInstalled(true);
        setMessage(m['common.toasts.updateInstalled']());
      } else {
        setAvailable(next);
        setMessage(
          next
            ? m['common.toasts.updateAvailable']({ version: next })
            : m['common.toasts.updateUpToDate'](),
        );
      }
    } catch (error) {
      setAvailable(null);
      setMessage(String(error));
    } finally { setBusy(false); }
  }
  return (
    <section data-setting="updates" className="space-y-3 rounded-xl bg-muted/40 p-4 text-sm" aria-label={m['common.toasts.updates']()}>
      <div className="flex items-center justify-between gap-3">
        <div><h3 className="font-medium">{m['common.toasts.updates']()}</h3><p className="text-muted-foreground">OpenMayl {current}</p></div>
        {!installed && <button type="button" disabled={busy} onClick={run}
          className="rounded-md bg-muted px-3 py-2 font-medium hover:bg-muted-foreground/15 disabled:opacity-50">
          {available
            ? m['common.toasts.installUpdate']()
            : m['common.toasts.checkForUpdates']()}
        </button>}
      </div>
      <label className="flex items-center gap-2">
        <input type="checkbox" checked={automatic} onChange={(event) => {
          const on = event.target.checked;
          localStorage.setItem(preference, on ? 'on' : 'off');
          setAutomatic(on);
        }} />
        {m['common.toasts.autoCheckGithub']()}
      </label>
      {message && <p role="status" className="text-muted-foreground">{message}</p>}
    </section>
  );
}
