import { invoke, isTauri } from '@tauri-apps/api/core';
import { m } from '@/paraglide/messages';
import { useEffect, useState, type ReactNode } from 'react';
import { Stage, stageTitle } from '@/components/scene/stage';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';

type VaultStatus = [protectedByPassword: boolean, locked: boolean];

export function VaultGate({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<'checking' | 'error' | 'locked' | 'ready'>('checking');
  const [problem, setProblem] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!isTauri()) return setStatus('ready');
    void invoke<VaultStatus>('vault_status')
      .then(([, locked]) => setStatus(locked ? 'locked' : 'ready'))
      .catch(() => setStatus('error'));
  }, []);
  if (status === 'ready') return children;
  if (status === 'checking') return null;
  return (
    <Stage>
      <form
        className="space-y-5"
        onSubmit={async (event) => {
          event.preventDefault();
          if (busy) return;
          const form = event.currentTarget;
          const password = new FormData(form).get('password');
          form.reset();
          setBusy(true);
          try {
            await invoke('vault_unlock', { password });
            setStatus('ready');
          } catch {
            setProblem(m['pages.settings.vault.unlockFailed']());
          } finally {
            setBusy(false);
          }
        }}
      >
        <h1 className={stageTitle}>{m['pages.settings.vault.unlockTitle']()}</h1>
        {status === 'error' ? (
          <>
            <p>{m['pages.settings.vault.openFailed']()}</p>
            <Button type="button" onClick={() => location.reload()}>
              {m['pages.settings.vault.tryAgain']()}
            </Button>
          </>
        ) : (
          <>
            <label className="block">
              {m['pages.settings.vault.primaryPassword']()}
              <Input
                className="mt-2"
                type="password"
                autoFocus
                name="password"
                autoComplete="current-password"
                required
              />
            </label>
            {problem && <p role="alert" className="text-destructive text-[15px] font-medium">{problem}</p>}
            <Button type="submit" className="h-12 w-full text-[15px] font-semibold" disabled={busy}>
              {busy ? m['pages.settings.vault.unlocking']() : m['pages.settings.vault.unlock']()}
            </Button>
          </>
        )}
      </form>
    </Stage>
  );
}

export function VaultSettings() {
  const [enabled, setEnabled] = useState<boolean>();
  const [mode, setMode] = useState<'edit' | 'remove'>();
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState('');
  useEffect(() => {
    if (isTauri())
      void invoke<VaultStatus>('vault_status')
        .then(([active]) => setEnabled(active))
        .catch(() => setMessage(m['pages.settings.vault.readFailed']()));
  }, []);
  if (enabled === undefined) return message ? <p role="alert">{message}</p> : null;
  return (
    <section className="mb-6 space-y-3 rounded-xl bg-muted/40 p-4 text-sm">
      <h2 className="font-medium">
        {m['pages.settings.vault.heading']({
          state: enabled ? m['pages.settings.vault.on']() : m['pages.settings.vault.off'](),
        })}
      </h2>
      <p className="text-muted-foreground">
        {m['pages.settings.vault.description']()}
      </p>
      {!mode ? (
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            variant="outline"
            onClick={() => {
              setMessage('');
              setMode('edit');
            }}
          >
            {enabled ? m['pages.settings.vault.change']() : m['pages.settings.vault.set']()}
          </Button>
          {enabled && (
            <Button
              type="button"
              variant="ghost"
              onClick={() => {
                setMessage('');
                setMode('remove');
              }}
            >
              {m['pages.settings.vault.remove']()}
            </Button>
          )}
        </div>
      ) : (
        <form
          key={mode}
          className="space-y-3"
          onSubmit={async (event) => {
            event.preventDefault();
            if (busy) return;
            const form = event.currentTarget;
            const data = new FormData(form);
            const next = String(data.get('next') ?? '');
            if (mode === 'edit' && (next !== data.get('repeat') || Array.from(next).length < 12)) {
              setMessage(m['pages.settings.vault.tooShort']());
              return;
            }
            setBusy(true);
            try {
              await invoke('vault_change', { current: data.get('current') ?? '', next });
              form.reset();
              setEnabled(Boolean(next));
              setMode(undefined);
              setMessage(next ? m['pages.settings.vault.saved']() : m['pages.settings.vault.autoUnlockOn']());
            } catch {
              setMessage(m['pages.settings.vault.saveFailed']());
            } finally {
              setBusy(false);
            }
          }}
        >
          {enabled && (
            <label className="block">
              {m['pages.settings.vault.current']()}
              <Input type="password" name="current" autoComplete="current-password" required />
            </label>
          )}
          {mode === 'edit' ? (
            <>
              <label className="block">
                {m['pages.settings.vault.new']()}
                <Input
                  type="password"
                  name="next"
                  autoComplete="new-password"
                  required
                  minLength={12}
                />
              </label>
              <label className="block">
                {m['pages.settings.vault.confirm']()}
                <Input
                  type="password"
                  name="repeat"
                  autoComplete="new-password"
                  required
                  minLength={12}
                />
              </label>
              <p>{m['pages.settings.vault.hint']()}</p>
            </>
          ) : (
            <p>
              {m['pages.settings.vault.removeWarning']()}
            </p>
          )}
          <Button type="submit" disabled={busy}>
            {mode === 'edit' ? m['pages.settings.vault.savePassword']() : m['pages.settings.vault.removeProtection']()}
          </Button>
          <Button
            type="button"
            variant="ghost"
            disabled={busy}
            onClick={() => {
              setMode(undefined);
              setMessage('');
            }}
          >
            {m['pages.settings.vault.cancel']()}
          </Button>
        </form>
      )}
      {message && <p role="status">{message}</p>}
    </section>
  );
}
