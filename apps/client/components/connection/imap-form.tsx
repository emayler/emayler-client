import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '../ui/select';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { ChevronDown, ChevronRight, Loader2 } from 'lucide-react';
import { resolvePresetServerSettings, type ImapPreset } from './imap-presets';
import { useTRPC } from '@/providers/query-provider';
import { m } from '@/paraglide/messages';
import { Button } from '../ui/button';
import { Label } from '../ui/label';
import { Input } from '../ui/input';
import { cn } from '@/lib/utils';
import { useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  connectionTestProblems,
  isPasswordMissing,
  serverSettingsChanged,
} from './connection-test-gate';

type Security = 'tls' | 'starttls' | 'plain';

interface ServerFields {
  host: string;
  port: number;
  security: Security;
  username: string;
}

export interface ImapFormInitial {
  email: string;
  name?: string | null;
  imap: ServerFields;
  smtp: ServerFields;
  serverSavesSent?: boolean;
}

const emptyServer = (host: string, port: number, security: Security): ServerFields => ({
  host,
  port,
  security,
  username: '',
});

function ServerSection({
  title,
  value,
  onChange,
  idPrefix,
}: {
  title: string;
  value: ServerFields;
  onChange: (value: ServerFields) => void;
  idPrefix: string;
}) {
  return (
    <fieldset className="space-y-2 rounded-lg border p-3">
      <legend className="px-1 text-xs font-medium">{title}</legend>
      <div className="grid grid-cols-[minmax(0,1fr)_88px] gap-2">
        <div className="space-y-1 min-w-0">
          <Label htmlFor={`${idPrefix}-host`} className="text-xs">
            {m['pages.settings.connections.imap.host']()}
          </Label>
          <Input
            id={`${idPrefix}-host`}
            value={value.host}
            autoCapitalize="off"
            spellCheck={false}
            onChange={(event) => onChange({ ...value, host: event.target.value.trim() })}
          />
        </div>
        <div className="space-y-1 min-w-0">
          <Label htmlFor={`${idPrefix}-port`} className="text-xs">
            {m['pages.settings.connections.imap.port']()}
          </Label>
          <Input
            id={`${idPrefix}-port`}
            inputMode="numeric"
            value={String(value.port || '')}
            onChange={(event) =>
              onChange({ ...value, port: Number(event.target.value.replace(/\D/g, '')) || 0 })
            }
          />
        </div>
      </div>
      <div className="grid grid-cols-[minmax(0,1fr)_120px] gap-2">
        <div className="space-y-1 min-w-0">
          <Label htmlFor={`${idPrefix}-username`} className="text-xs">
            {m['pages.settings.connections.imap.username']()}
          </Label>
          <Input
            id={`${idPrefix}-username`}
            value={value.username}
            autoCapitalize="off"
            spellCheck={false}
            onChange={(event) => onChange({ ...value, username: event.target.value })}
          />
        </div>
        <div className="space-y-1 min-w-0">
          <Label className="text-xs">{m['pages.settings.connections.imap.security']()}</Label>
          <Select
            value={value.security}
            onValueChange={(security) => onChange({ ...value, security: security as Security })}
          >
            <SelectTrigger>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="tls">{m['pages.settings.connections.imap.ssl']()}</SelectItem>
              <SelectItem value="starttls">
                {m['pages.settings.connections.imap.starttls']()}
              </SelectItem>
              {import.meta.env.DEV ? (
                <SelectItem value="plain">{m['pages.settings.connections.imap.plainDev']()}</SelectItem>
              ) : null}
            </SelectContent>
          </Select>
        </div>
      </div>
    </fieldset>
  );
}

export function ImapConnectionForm({
  initial,
  preset,
  onDone,
  onBack,
}: {
  /** Reconnect/edit mode: prefilled settings for an existing connection. */
  initial?: ImapFormInitial;
  /** Known provider (e.g. iCloud): its settings are used instead of autodiscovery. */
  preset?: ImapPreset;
  onDone?: (connectionId: string) => void;
  onBack?: () => void;
}) {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const [step, setStep] = useState<'account' | 'details'>(initial ? 'details' : 'account');
  const [email, setEmail] = useState(initial?.email ?? '');
  const [name, setName] = useState(initial?.name ?? '');
  const [password, setPassword] = useState('');
  const [imap, setImap] = useState<ServerFields>(initial?.imap ?? emptyServer('', 993, 'tls'));
  const [smtp, setSmtp] = useState<ServerFields>(initial?.smtp ?? emptyServer('', 465, 'tls'));
  const [serverSavesSent, setServerSavesSent] = useState(initial?.serverSavesSent ?? false);
  const [showAdvanced, setShowAdvanced] = useState(!!initial);
  const [discovering, setDiscovering] = useState(false);
  const [hint, setHint] = useState<{
    note?: string;
    helpUrl?: string;
    provider?: string;
  } | null>(null);

  const { mutateAsync: createConnection, isPending } = useMutation(
    trpc.connections.imap.create.mutationOptions(),
  );
  const { mutateAsync: testConnection } = useMutation(
    trpc.connections.imap.test.mutationOptions(),
  );
  const [testProblems, setTestProblems] = useState<string[] | null>(null);
  const [testing, setTesting] = useState(false);
  // Empty password on Connect must explain itself inline (the backend
  // rejects empty passwords; there is no keep-stored-password path).
  const [passwordError, setPasswordError] = useState(false);
  const passwordRef = useRef<HTMLInputElement>(null);

  const applyPreset = (selected: ImapPreset) => {
    // Preset hosts never depend on the entered domain, so custom-domain
    // mailboxes (e.g. Emayler on your own domain) connect unchanged;
    // the full address becomes the username for both servers. The
    // values stay editable under "Server settings" (advanced).
    const resolved = resolvePresetServerSettings(selected, email);
    setImap(resolved.imap);
    setSmtp(resolved.smtp);
    setServerSavesSent(resolved.serverSavesSent);
    setHint({ note: selected.note, helpUrl: selected.helpUrl, provider: selected.name });
    setShowAdvanced(false);
    setStep('details');
  };

  const discover = async () => {
    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) return;
    if (preset) return applyPreset(preset);
    setDiscovering(true);
    try {
      const result = await queryClient.fetchQuery(
        trpc.connections.imap.discover.queryOptions({ email }),
      );
      setImap(result.imap);
      setSmtp(result.smtp);
      setServerSavesSent(result.serverSavesSent);
      // Discovery may report an OAuth preference for some providers; the
      // local client always connects with the entered password / app
      // password, so no OAuth action is offered here.
      setHint({
        note: result.note,
        helpUrl: result.helpUrl,
        provider: result.provider,
      });
      // Guessed settings are often wrong; show them so the user can check.
      setShowAdvanced(result.source === 'guess');
    } catch {
      setImap({ ...emptyServer(`imap.${email.split('@')[1]}`, 993, 'tls'), username: email });
      setSmtp({ ...emptyServer(`smtp.${email.split('@')[1]}`, 465, 'tls'), username: email });
      setShowAdvanced(true);
    } finally {
      setDiscovering(false);
      setStep('details');
    }
  };

  const submit = async (force = false) => {
    if (isPasswordMissing(password)) {
      setPasswordError(true);
      passwordRef.current?.focus();
      return;
    }
    setPasswordError(false);
    // Edits that change server settings must prove the new endpoint
    // first (a closed SMTP port previously saved silently). On
    // failure, show the server error and let the user either fix the
    // settings or explicitly save anyway.
    if (!force && initial && serverSettingsChanged(initial, imap, smtp)) {
      setTesting(true);
      try {
        const result = await testConnection({ email, password, imap, smtp, serverSavesSent });
        const problems = connectionTestProblems(result);
        if (problems.length > 0) {
          setTestProblems(problems);
          return;
        }
      } catch (error) {
        setTestProblems([
          m['pages.settings.connections.imap.testFailed']({
            reason:
              error instanceof Error && error.message
                ? error.message
                : m['pages.settings.connections.imap.unknownError'](),
          }),
        ]);
        return;
      } finally {
        setTesting(false);
      }
    }
    try {
      const result = await createConnection({
        email,
        name: name || undefined,
        password,
        imap,
        smtp,
        serverSavesSent,
      });
      toast.success(m['pages.settings.connections.imap.success']());
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: trpc.connections.list.queryKey() }),
        queryClient.invalidateQueries({ queryKey: trpc.connections.getDefault.queryKey() }),
        // The reconnect dialog prefills from connections.imap.settings;
        // without this its cache kept showing pre-edit values (native3).
        queryClient.invalidateQueries({
          queryKey: trpc.connections.imap.settings.queryKey({ connectionId: result.id }),
        }),
        queryClient.invalidateQueries({ queryKey: trpc.mail.listThreads.infiniteQueryKey() }),
        queryClient.invalidateQueries({ queryKey: trpc.mail.listUnifiedInbox.infiniteQueryKey() }),
        queryClient.invalidateQueries({ queryKey: trpc.mail.count.queryKey() }),
        queryClient.invalidateQueries({ queryKey: trpc.labels.list.queryKey() }),
        queryClient.invalidateQueries({ queryKey: trpc.mail.syncStatus.queryKey() }),
      ]);
      onDone?.(result.id);
    } catch (error) {
      toast.error(
        error instanceof Error && error.message
          ? error.message
          : m['pages.settings.connections.imap.error'](),
      );
    }
  };

  if (step === 'account') {
    return (
      <form
        className="mt-5 space-y-4"
        onSubmit={(event) => {
          event.preventDefault();
          void discover();
        }}
      >
        {preset && (
          <p className="bg-muted text-muted-foreground rounded-xl p-3 text-sm">
            {preset.note}{' '}
            {preset.helpUrl && (
              <a href={preset.helpUrl} target="_blank" rel="noreferrer" className="underline">
                {m['pages.settings.connections.imap.learnMore']()}
              </a>
            )}
          </p>
        )}
        <div className="space-y-1">
          <Label htmlFor="imap-email">{m['pages.settings.connections.imap.email']()}</Label>
          <Input
            id="imap-email"
            type="email"
            required
            autoComplete="email"
            placeholder={preset?.placeholder}
            autoFocus
            value={email}
            onChange={(event) => setEmail(event.target.value.trim())}
          />
        </div>
        <div className="space-y-1">
          <Label htmlFor="imap-name">{m['pages.settings.connections.imap.name']()}</Label>
          <Input
            id="imap-name"
            autoComplete="name"
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </div>
        <div className="flex justify-between gap-2 pt-1">
          {onBack ? (
            <Button type="button" variant="ghost" onClick={onBack}>
              {m['pages.settings.connections.imap.back']()}
            </Button>
          ) : (
            <span />
          )}
          <Button type="submit" disabled={!email || discovering}>
            {discovering ? (
              <>
                <Loader2 className="size-4 animate-spin" />
                {m['pages.settings.connections.imap.detecting']()}
              </>
            ) : (
              m['pages.settings.connections.imap.continue']()
            )}
          </Button>
        </div>
      </form>
    );
  }

  const valid =
    !!password &&
    !!imap.host &&
    !!imap.port &&
    !!imap.username &&
    !!smtp.host &&
    !!smtp.port &&
    !!smtp.username;

  return (
    <form
      className="mt-5 space-y-4"
      onSubmit={(event) => {
        event.preventDefault();
        // Empty password goes through submit() so it shows the field
        // error and focuses the password field instead of doing nothing.
        if (isPasswordMissing(password) || valid) void submit();
      }}
    >
      <p className="text-muted-foreground text-sm">{email}</p>

      {hint?.note && (
        <p className="bg-muted text-muted-foreground rounded-xl p-3 text-sm">
          {hint.note}{' '}
          {hint.helpUrl && (
            <a href={hint.helpUrl} target="_blank" rel="noreferrer" className="underline">
              {m['pages.settings.connections.imap.learnMore']()}
            </a>
          )}
        </p>
      )}

      <div className="space-y-1">
        <Label htmlFor="imap-password">{m['pages.settings.connections.imap.password']()}</Label>
        <Input
          ref={passwordRef}
          id="imap-password"
          type="password"
          autoComplete="current-password"
          autoFocus
          aria-invalid={passwordError || undefined}
          aria-describedby={passwordError ? 'imap-password-error' : undefined}
          value={password}
          onChange={(event) => {
            setPassword(event.target.value);
            if (event.target.value) setPasswordError(false);
          }}
        />
        {passwordError && (
          <p id="imap-password-error" role="alert" className="text-destructive text-sm">
            {m['pages.settings.connections.imap.passwordRequired']()}
          </p>
        )}
        <p className="text-muted-foreground text-sm">
          {m['pages.settings.connections.imap.passwordHint']()}
        </p>
      </div>

      <button
        type="button"
        aria-expanded={showAdvanced}
        className="text-muted-foreground flex items-center gap-1 text-sm"
        onClick={() => setShowAdvanced((value) => !value)}
      >
        {showAdvanced ? <ChevronDown className="size-3" /> : <ChevronRight className="size-3" />}
        {m['pages.settings.connections.imap.serverSettings']()}
      </button>

      <div className={cn('space-y-3', !showAdvanced && 'hidden')}>
        <ServerSection
          idPrefix="imap"
          title={m['pages.settings.connections.imap.incoming']()}
          value={imap}
          onChange={(value) => {
            setImap(value);
            setTestProblems(null);
          }}
        />
        <ServerSection
          idPrefix="smtp"
          title={m['pages.settings.connections.imap.outgoing']()}
          value={smtp}
          onChange={(value) => {
            setSmtp(value);
            setTestProblems(null);
          }}
        />
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={serverSavesSent}
            onChange={(event) => setServerSavesSent(event.target.checked)}
          />
          {m['pages.settings.connections.imap.serverSavesSent']()}
        </label>
      </div>

      {testProblems && (
        <div
          role="alert"
          className="bg-muted space-y-2 rounded-xl p-4 text-sm"
        >
          <p className="font-medium">{m['pages.settings.connections.imap.problemsTitle']()}</p>
          <ul className="list-inside list-disc">
            {testProblems.map((problem) => (
              <li key={problem}>{problem}</li>
            ))}
          </ul>
          <p>
            {m['pages.settings.connections.imap.problemsHint']()}
          </p>
          <Button
            type="button"
            variant="outline"
            disabled={isPending || testing}
            onClick={() => void submit(true)}
          >
            {m['pages.settings.connections.imap.saveAnyway']()}
          </Button>
        </div>
      )}

      <div className="flex justify-between gap-2 pt-1">
        {!initial ? (
          <Button type="button" variant="ghost" onClick={() => setStep('account')}>
            {m['pages.settings.connections.imap.back']()}
          </Button>
        ) : (
          <span />
        )}
        <Button
          type="submit"
          // Stay enabled with an empty password so clicking Connect
          // surfaces the field error; disabled only when a filled
          // password still has invalid server fields, or while busy.
          disabled={(!!password && !valid) || isPending || testing}
        >
          {isPending ? (
            <>
              <Loader2 className="size-4 animate-spin" />
              {m['pages.settings.connections.imap.connecting']()}
            </>
          ) : testing ? (
            <>
              <Loader2 className="size-4 animate-spin" />
              {m['pages.settings.connections.imap.testing']()}
            </>
          ) : (
            m['pages.settings.connections.imap.connect']()
          )}
        </Button>
      </div>
    </form>
  );
}
