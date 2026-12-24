import { useActiveConnection } from '@/hooks/use-connections';
import { m } from '@/paraglide/messages';
import { InstantSetting } from '@/components/settings/instant-setting';
import { SmartSettings } from '@/components/settings/smart-settings';
import { Switch } from '@/components/ui/switch';
import { Segments } from '@/components/settings/ai-segments';
import { actionLabel, providerDetail } from '@/lib/ai-labels';
import { appleSelected, deviceAI } from '@/lib/device-ai';
import { useAtom, useSetAtom } from 'jotai';
import {
  threadActions,
  threadDefault,
  replyActions,
  writingActions,
  replyDefault,
  writingDefault,
  defaultAction,
  type Action,
} from '@/lib/ai-actions';
import { useEffect, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';

import { Button } from '@/components/ui/button';
import {
  CheckCircle2,
  ExternalLink,
  LockKeyhole,
  Cloud,
  Cpu,
  ChevronDown,
  Sparkles,
} from 'lucide-react';
import {
  localAI,
  providers,
  type AppleStatus,
  type Provider,
  type Profile,
  type Connection,
  type Model,
} from '@/lib/local-ai';

const field =
  'mt-2 block h-10 w-full rounded-lg bg-field px-3 text-sm font-normal focus-visible:outline-2 focus-visible:outline-blue-500';
const muted = 'text-muted-foreground text-sm leading-relaxed';

function isKeychainError(message: string) {
  return /Always Allow|keychain is locked|keychain password|credential store/i.test(message);
}

export default function AiSettingsPage() {
  const [enabled, setEnabled] = useAtom(deviceAI);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  async function toggle(next: boolean) {
    setSaving(true);
    setError('');
    try {
      setEnabled(await localAI<boolean>({ action: 'setEnabled', enabled: next }));
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }
  return (
    <section className="space-y-6">
      <header className="flex items-center justify-between gap-4">
        <div className="flex min-w-0 items-center gap-3">
          <div className="flex size-10 shrink-0 items-center justify-center rounded-xl bg-[color-mix(in_srgb,var(--mail-accent)_13%,transparent)] text-[var(--mail-accent)]">
            <Sparkles size={21} aria-hidden />
          </div>
          <div>
            <h1 className="text-xl font-semibold tracking-tight">
              <label htmlFor="ai-enabled">{m['pages.settings.ai.features']()}</label>
            </h1>
            <p className={muted} id="ai-description">
              {!isTauri()
                ? m['pages.settings.ai.availableDesktop']()
                : enabled === null
                  ? m['pages.settings.ai.checkingDevice']()
                  : enabled
                    ? m['pages.settings.ai.enabledAll']()
                    : m['pages.settings.ai.blocked']()}
            </p>
          </div>
        </div>
        <Switch
          id="ai-enabled"
          aria-describedby="ai-description"
          checked={enabled === true}
          disabled={!isTauri() || enabled === null || saving}
          onCheckedChange={toggle}
        />
      </header>
      {error && (
        <p role="alert" className="mt-2 text-red-600 dark:text-red-400">
          {error}
        </p>
      )}
      {enabled && <ProviderSettings />}
    </section>
  );
}

function ProviderSettings() {
  const native = isTauri();
  const setLocal = useSetAtom(appleSelected);
  const [manage, setManage] = useState(false);
  const [thread, setThread] = useAtom(threadDefault);
  const [reply, setReply] = useAtom(replyDefault);
  const [writing, setWriting] = useAtom(writingDefault);
  const [apple, setApple] = useState<AppleStatus | null>(null);
  const [active, setActive] = useState<Connection | null>(null);
  const [provider, setProvider] = useState<Provider>('chatgpt');
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [profile, setProfile] = useState('');
  const [models, setModels] = useState<Model[]>([]);
  const [model, setModel] = useState('');
  const [key, setKey] = useState('');
  const [busy, setBusy] = useState(native ? 'loading' : '');
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [manual, setManual] = useState(false);
  const [failedAction, setFailedAction] = useState('');
  const [retry, setRetry] = useState<(() => void) | null>(null);
  const routerLogin = !active && provider === 'openrouter' && !manual;
  const plan = provider === 'chatgpt';
  const choice = providers[provider];
  async function load(connection: Connection | null) {
    setActive(connection);
    setKey('');
    setModels([]);
    setModel(connection?.model ?? '');
    if (connection) {
      setProvider(connection.provider);
      if (connection.provider === 'chatgpt')
        setModels(await localAI<Model[]>({ action: 'models' }));
    } else {
      const saved = await localAI<Profile[]>({ action: 'accounts' });
      setProfiles(saved);
      setProfile(saved[0]?.id ?? '');
    }
  }
  function run(action: string, fn: () => Promise<void>) {
    setBusy(action);
    setError('');
    setNotice('');
    setRetry(null);
    void (async () => {
      try {
        await fn();
        setFailedAction('');
      } catch (e) {
        const message = String(e);
        setError(message);
        setFailedAction(action);
        if (isKeychainError(message)) {
          setRetry(() => () => {
            if (action === 'loading') {
              run('loading', async () =>
                load(await localAI<Connection | null>({ action: 'retry' })),
              );
            } else {
              run(action, fn);
            }
          });
        }
      } finally {
        setBusy('');
      }
    })();
  }
  async function refreshApple() {
    const status = await localAI<AppleStatus>({ action: 'appleStatus' });
    setApple(status);
    setLocal(status.enabled);
    return status;
  }
  async function loadCloud() {
    const saved = await localAI<Connection | null>({ action: 'status' });
    if (saved?.provider === 'apple') {
      await refreshApple();
      return;
    }
    await load(saved);
  }
  useEffect(() => {
    if (!native) return;
    run('loading', async () => {
      if (!(await refreshApple()).enabled) await loadCloud();
    });
  }, [native]);
  useEffect(() => {
    if (!apple || busy) return;
    const check = () => void refreshApple().catch(() => {});
    window.addEventListener('focus', check);
    return () => window.removeEventListener('focus', check);
  }, [apple, busy]);
  function selectApple(enabled: boolean) {
    run('appleSelect', async () => {
      const next = await localAI<AppleStatus>({ action: 'appleSelect', enabled });
      setApple(next);
      setLocal(next.enabled);
      if (next.enabled) void localAI({ action: 'applePrewarm' }).catch(() => {});
      setManage(!next.enabled);
      setActive(null);
      setKey('');
      setProvider('chatgpt');
      setModel('');
      if (!next.enabled) await loadCloud();
    });
  }
  function connect() {
    const action = active ? 'model' : plan ? 'login' : routerLogin ? 'routerLogin' : 'connect';
    void run(action, async () => {
      const request = active
        ? { action, id: active.id, model }
        : plan
          ? { action, profile: profile || null }
          : routerLogin
            ? { action, model }
            : { action, provider, model, key };
      const result = await localAI<Connection>(request);
      setNotice(
        plan
          ? m['pages.settings.ai.noticeChatgpt']()
          : routerLogin
            ? m['pages.settings.ai.noticeOpenrouter']()
            : m['pages.settings.ai.noticeVerified'](),
      );
      await load(result);
      setManage(false);
    });
  }
  function disconnect() {
    void run('disconnect', async () => {
      const result = await localAI<{ revoked: boolean }>({ action: 'disconnect' });
      setNotice(
        result.revoked
          ? provider === 'openrouter'
            ? m['pages.settings.ai.removedRouter']()
            : m['pages.settings.ai.disconnectedDevice']()
          : m['pages.settings.ai.removedChatgpt'](),
      );
      await load(null);
    });
  }
  const local = apple?.enabled === true;
  const expanded = manage || (!local && !active) || !!error || (local && !apple?.available);
  const mailbox = useActiveConnection();
  const ProviderIcon = local ? Cpu : Cloud;
  return (
    <>
      <InstantSetting name="mailboxAiOff" title={m['pages.settings.ai.disableFor']({
          mailbox: mailbox.data?.email ?? m['pages.settings.ai.thisMailbox'](),
        })}
        description={local ? m['pages.settings.ai.appleDesc']() : m['pages.settings.ai.cloudDesc']()}/>
      <section className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl bg-white p-4 text-sm dark:bg-surface-card">
          <div className="flex min-w-0 flex-1 items-center gap-3">
            <span className="flex size-10 shrink-0 items-center justify-center rounded-xl bg-muted">
              <ProviderIcon size={20} aria-hidden />
            </span>
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="font-semibold">
                  {local
                    ? 'Apple Intelligence'
                    : active
                      ? providers[active.provider].name
                      : busy === 'loading'
                        ? m['pages.settings.ai.checkingProvider']()
                        : m['pages.settings.ai.chooseProvider']()}
                </h2>
                {(local || active) && (
                  <span
                    className={
                      local
                        ? 'rounded-md bg-emerald-500/10 px-2 py-0.5 font-medium text-emerald-700 dark:text-emerald-300'
                        : 'rounded-md bg-amber-500/10 px-2 py-0.5 font-medium text-amber-800 dark:text-amber-200'
                    }
                  >
                    {local ? m['pages.settings.ai.onDevice']() : m['pages.settings.ai.cloud']()}
                  </span>
                )}
              </div>
              <p className={muted + ' break-words'}>
                {local
                  ? apple?.available
                    ? m['pages.settings.ai.privateMac']()
                    : apple?.message
                  : active
                    ? m['pages.settings.ai.planLimits']({ model: active.model })
                    : m['pages.settings.ai.sharedProvider']()}
              </p>
            </div>
          </div>
          {(active || local) && !error && (!local || apple?.available) && (
            <button
              type="button"
              disabled={!!busy}
              aria-expanded={expanded}
              aria-controls="provider-options"
              className="inline-flex h-9 items-center gap-1 rounded-lg bg-muted px-3 font-medium transition-colors hover:bg-accent focus-visible:ring-2"
              onClick={() => setManage(!manage)}
            >
              {expanded ? m['pages.settings.ai.done']() : m['pages.settings.ai.manage']()}
              <ChevronDown
                className={'size-4 transition-transform ' + (expanded ? 'rotate-180' : '')}
              />
            </button>
          )}
        </div>
        <div id="provider-options" hidden={!expanded} className="space-y-3">
          {apple && (
            <section className="space-y-3 rounded-2xl bg-white p-5 text-sm dark:bg-surface-card">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                  <h2 className="flex items-center gap-2 font-medium">
                    {apple.enabled && apple.available && (
                      <CheckCircle2 size={17} className="text-emerald-500" />
                    )}
                    Apple Intelligence
                  </h2>
                  <p role="status" className={muted}>
                    {apple.message}
                  </p>
                </div>
                <div className="flex flex-wrap gap-2">
                  {apple.canEnable && (
                    <Button
                      size="sm"
                      disabled={!!busy}
                      onClick={() =>
                        run('appleSettings', async () => {
                          await localAI({ action: 'appleSettings' });
                        })
                      }
                    >
                      {m['pages.settings.ai.openSystemSettings']()}
                    </Button>
                  )}
                  {!apple.available && (
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={!!busy}
                      onClick={() =>
                        run('refresh', async () => {
                          await refreshApple();
                        })
                      }
                    >
                      {m['pages.settings.ai.checkAgain']()}
                    </Button>
                  )}
                  {(apple.available || apple.enabled) && (
                    <Button
                      size="sm"
                      disabled={!!busy}
                      variant={apple.enabled ? 'secondary' : 'default'}
                      onClick={() => selectApple(!apple.enabled)}
                    >
                      {apple.enabled ? m['pages.settings.ai.switchToCloud']() : m['pages.settings.ai.useApple']()}
                    </Button>
                  )}
                </div>
              </div>
              <p className={muted}>
                {apple.enabled
                  ? m['pages.settings.ai.applePauses']()
                  : m['pages.settings.ai.appleOffline']()}
              </p>
            </section>
          )}
          {(!apple?.enabled || error || notice) && (
            <div className="space-y-4 rounded-2xl bg-white p-5 text-sm dark:bg-surface-card">
              {!apple?.enabled && <h2 className="font-medium">{m['pages.settings.ai.cloudProvider']()}</h2>}
              {apple?.enabled ? null : (
                <>
                  {busy === 'loading' ? (
                    <p role="status">{m['pages.settings.ai.checkingDevice']()}</p>
                  ) : failedAction === 'loading' && isKeychainError(error) ? (
                    <p className={muted}>
                      {m['pages.settings.ai.keychainRetry']()}
                    </p>
                  ) : (
                    <>
                      {active ? (
                        <div className="flex flex-wrap items-center justify-between gap-3">
                          <div className="min-w-0">
                            <div className="flex items-center gap-2 font-medium">
                              <CheckCircle2 size={17} className="text-emerald-500" />
                              {choice.name}
                            </div>
                            <p className={muted + ' break-all'}>
                              {[active.email, active.model].filter(Boolean).join(' · ')}
                            </p>
                          </div>
                          <Button
                            type="button"
                            variant="secondary"
                            size="sm"
                            onClick={disconnect}
                            disabled={!!busy}
                          >
                            {m['pages.settings.ai.disconnect']()}
                          </Button>
                        </div>
                      ) : (
                        <>
                          <Segments<Provider>
                            label={m['pages.settings.ai.cloudProvider']()}
                            value={provider}
                            disabled={!!busy}
                            choices={Object.entries(providers)
                              .filter(([id]) => id !== 'apple')
                              .map(([id, item]) => [id as Provider, item.name] as const)}
                            onChange={(id) => {
                              setKey('');
                              setManual(false);
                              setProvider(id);
                              setModel(providers[id].hint);
                              setError('');
                              setNotice('');
                            }}
                          />
                          <p className={muted}>{providerDetail(provider)}</p>
                          {provider === 'openrouter' && (
                            <button
                              type="button"
                              disabled={!!busy}
                              className="text-blue-600 dark:text-blue-400"
                              onClick={() => {
                                setKey('');
                                setManual(!manual);
                                setError('');
                              }}
                            >
                              {manual ? m['pages.settings.ai.browserSignIn']() : m['pages.settings.ai.useApiKey']()}
                            </button>
                          )}
                          {routerLogin ? null : plan ? (
                            profiles.length > 0 && (
                              <label className="block font-medium">
                                {m['pages.settings.ai.chatgptAccount']()}
                                <select
                                  className={field}
                                  disabled={!!busy}
                                  value={profile}
                                  onChange={(e) => setProfile(e.target.value)}
                                >
                                  {profiles.map((p) => (
                                    <option key={p.id} value={p.id}>
                                      {p.email || m['pages.settings.ai.account']()} · {p.id.slice(0, 6)}
                                    </option>
                                  ))}
                                  <option value="">{m['pages.settings.ai.useAnotherAccount']()}</option>
                                </select>
                              </label>
                            )
                          ) : (
                            <label className="block font-medium">
                              {m['pages.settings.ai.apiKey']()}
                              <input
                                key={provider}
                                type="password"
                                value={key}
                                autoComplete="off"
                                spellCheck={false}
                                disabled={!native || !!busy}
                                onChange={(e) => setKey(e.target.value)}
                                placeholder={m['pages.settings.ai.pasteKey']({ provider: choice.name })}
                                className={field}
                              />
                            </label>
                          )}
                        </>
                      )}
                      {(!plan || active) && (
                        <>
                          <label className="block font-medium">
                            {plan ? m['pages.settings.ai.model']() : m['pages.settings.ai.modelId']()}
                            {plan ? (
                              <select
                                className={field}
                                value={model}
                                disabled={!!busy || !models.length}
                                onChange={(e) => setModel(e.target.value)}
                              >
                                {models.map((item) => (
                                  <option key={item.id} value={item.id}>
                                    {item.name}
                                  </option>
                                ))}
                              </select>
                            ) : (
                              <input
                                className={field}
                                value={model}
                                disabled={!!busy}
                                onChange={(e) => setModel(e.target.value)}
                                autoComplete="off"
                                spellCheck={false}
                                placeholder={m['pages.settings.ai.modelExample']({ model: choice.hint })}
                              />
                            )}
                          </label>
                          {provider === 'zen' && (
                            <div className="space-y-2">
                              <div className="flex flex-wrap gap-2">
                                {['deepseek-v4.1-flash-free', 'deepseek-v4.1-flash'].map(
                                  (id, i) => (
                                    <Button
                                      key={id}
                                      type="button"
                                      size="sm"
                                      variant="secondary"
                                      disabled={!!busy || model === id}
                                      onClick={() => {
                                        setModel(id);
                                        setError('');
                                      }}
                                    >
                                      {i === 0 ? m['pages.settings.ai.deepseekFree']() : m['pages.settings.ai.deepseekPaid']()}
                                    </Button>
                                  ),
                                )}
                              </div>
                              <p className={muted}>
                                {m['pages.settings.ai.zenNote']()}
                              </p>
                            </div>
                          )}
                          {!routerLogin && model !== active?.model && (
                            <p className={muted}>
                              {m['pages.settings.ai.testNote']()}
                            </p>
                          )}
                        </>
                      )}
                      {!native && <p className={muted}>{m['pages.settings.ai.openDesktop']()}</p>}
                      {native && !active && (
                        <p className={muted}>
                          {m['pages.settings.ai.keyStoreNote']()}
                        </p>
                      )}
                      {plan && active && (
                        <button
                          type="button"
                          className="inline-flex items-center gap-1 text-blue-600 dark:text-blue-400"
                          onClick={() =>
                            void localAI({ action: 'usage' }).catch((e) => setError(String(e)))
                          }
                        >
                          {m['pages.settings.ai.manageUsage']()} <ExternalLink size={14} />
                        </button>
                      )}
                      <div className="flex flex-wrap items-center justify-end gap-2">
                        {(busy === 'login' || busy === 'routerLogin') && (
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() =>
                              void localAI({ action: 'cancel' }).catch((e) => setError(String(e)))
                            }
                          >
                            {m['pages.settings.ai.cancel']()}
                          </Button>
                        )}
                        {(!active || model !== active.model) && (
                          <Button
                            size="sm"
                            disabled={
                              !native ||
                              !!busy ||
                              (!plan && !routerLogin && !active && !key.trim()) ||
                              ((!!active || !plan) && !model.trim())
                            }
                            onClick={connect}
                          >
                            {busy === 'login' || busy === 'routerLogin'
                              ? m['pages.settings.ai.waitingBrowser']()
                              : busy
                                ? m['pages.settings.ai.checking']()
                                : active
                                  ? m['pages.settings.ai.testChangeModel']()
                                  : plan
                                    ? m['pages.settings.ai.signInChatgpt']()
                                    : routerLogin
                                      ? m['pages.settings.ai.signInOpenrouter']()
                                      : m['pages.settings.ai.testConnect']()}
                          </Button>
                        )}
                      </div>
                    </>
                  )}
                </>
              )}
              {error && (
                <div className="flex flex-wrap items-center gap-3">
                  <p role="alert" className="text-red-600 dark:text-red-400">
                    {error}
                  </p>
                  {retry && (
                    <Button
                      type="button"
                      size="sm"
                      variant="secondary"
                      disabled={!!busy}
                      onClick={retry}
                    >
                      {m['pages.settings.ai.retry']()}
                    </Button>
                  )}
                </div>
              )}
              {notice && <p role="status">{notice}</p>}
            </div>
          )}
        </div>
      </section>
      {apple && (
        <SmartSettings key={local ? 'apple' : 'cloud'} active={local ? 'apple' : 'cloud'} />
      )}
      <section className="space-y-3">
        <h2 className="text-base font-semibold">{m['pages.settings.ai.quickActions']()}</h2>
        <div className="space-y-4 rounded-2xl bg-white p-4 text-sm dark:bg-surface-card">
          {(
            [
              [m['pages.settings.ai.readingThreads'](), threadActions, thread, setThread],
              [m['pages.settings.ai.newReplies'](), replyActions, reply, setReply],
              [m['pages.settings.ai.editingDrafts'](), writingActions, writing, setWriting],
            ] as const
          ).map(([label, choices, value, update]) => (
            <div key={label} className="space-y-2">
              <h3 className="font-medium">{label}</h3>
              <Segments<Action>
                label={label}
                value={defaultAction(value, choices)}
                choices={choices.map((a) => [a, actionLabel(a)] as const)}
                onChange={(a) => update(a)}
              />
            </div>
          ))}
          <p className={muted}>
            {m['pages.settings.ai.quickActionsNote']()}
          </p>
        </div>
      </section>
      <div className="flex items-start gap-2 px-1">
        <LockKeyhole className="text-muted-foreground mt-1 shrink-0" size={16} />
        <p className={muted}>
          {local
            ? m['pages.settings.ai.appleKeeps']()
            : m['pages.settings.ai.cloudReceives']()}
        </p>
      </div>
    </>
  );
}
