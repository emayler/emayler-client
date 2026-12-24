import { useEffect, useId, useState, type ReactNode } from 'react';
import { invoke } from '@/lib/trpc-invoke';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronRight } from 'lucide-react';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';
import { getLocale } from '@/paraglide/runtime';
import { Button } from '@/components/ui/button';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Skeleton } from '@/components/ui/skeleton';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { useTRPC } from '@/providers/query-provider';
import { useUnsavedSettings } from '@/hooks/use-unsaved-settings';
import { accents } from '@/lib/mail-appearance';
import { formatAgo } from '@/lib/relative-time';
import { changedFields, withoutSubmitted } from '@/lib/settings-dirty';
import { preferredSender, type SenderChoice } from '@/lib/sender';
import { useMailTimezone } from '@/lib/timezones';
import { cn, formatDateTimeFull } from '@/lib/utils';
import { IconTile, rowClass, rowDescription, rowTitle, selectTrigger, subtleButton, primaryButton } from './settings-ui';
import { ClearCacheButton, SyncButton, formatBytes, useStorageUsage, type Details } from './mailbox-actions';

type Prefs = Partial<
  Record<
    'mailboxName' | 'mailboxColor' | 'defaultEmailAlias' | 'personalSignature' | 'newMailNotifications',
    string
  >
>;
const fieldClass = 'mt-1 block w-full rounded-lg bg-background p-2 text-sm';

const initialsOf = (label: string) =>
  label
    .split(/[\s@.]+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]!.toUpperCase())
    .join('');

/** Re-renders every `intervalMs` so relative times ("5 minutes ago") stay true. */
function useNow(intervalMs = 30_000) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(id);
  }, [intervalMs]);
  return now;
}

export function AccountCard({
  connection,
  icon,
  details,
  detailsLoading,
  detailsError,
  retryDetails,
  disconnected,
  shared,
  activate,
  connectionSettings,
  reconnect,
  remove,
}: {
  connection: { id: string; email: string; name?: string | null; picture?: string | null };
  icon?: ReactNode;
  details?: Details;
  detailsLoading: boolean;
  detailsError: boolean;
  retryDetails: () => void;
  disconnected: boolean;
  shared: string[];
  activate: () => void;
  /** Opens the connection settings dialog (password / server accounts). */
  connectionSettings?: ReactNode;
  /** Reconnect action shown while the account is signed out. */
  reconnect?: ReactNode;
  /** The labelled "Remove from this Mac" control with its confirmation dialog. */
  remove: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  // Once opened, the panel stays mounted (hidden) so unsaved edits survive collapsing it.
  const [opened, setOpened] = useState(false);
  const panelId = useId();
  const toggleId = `${panelId}-toggle`;
  const nameId = `${panelId}-name`;
  const now = useNow();
  const tz = useMailTimezone();
  const name = details?.name || connection.name || connection.email;
  const server = details ? (details.host === 'imap.emayler.com' ? 'Emayler' : details.host) : '';
  const synced = details?.lastSync
    ? m['pages.settings.connections.card.synced']({
        time: formatAgo(details.lastSync, now, getLocale(), m['pages.settings.connections.card.justNow']()),
      })
    : m['pages.settings.connections.card.notSynced']();
  const exact = details?.lastSync ? formatDateTimeFull(details.lastSync, tz) : '';
  const messages = details?.volume
    ? details.volume[0] === 1
      ? m['pages.settings.connections.card.messagesOne']()
      : m['pages.settings.connections.card.messagesMany']({ count: details.volume[0].toLocaleString() })
    : '';
  const usage = useStorageUsage().data?.[connection.id];
  // Real stored bytes (mail, cache, index, drafts); the server-reported
  // message size only fills in until the first measurement arrives.
  const size = usage
    ? formatBytes(usage.totalBytes)
    : details?.volume
      ? formatBytes(details.volume[1])
      : '';
  const color = details?.color || accents.blue;

  return (
    <div className={cn(rowClass, 'min-w-0 flex-col flex-nowrap items-stretch gap-3 border-t border-border/60 first:border-t-0')}>
      <div className="flex min-w-0 flex-wrap content-start items-start gap-3">
        {connection.picture ? (
          <img src={connection.picture} alt="" className="size-8 shrink-0 rounded-lg object-cover" width={32} height={32} />
        ) : details ? (
          <span
            aria-hidden
            className="flex size-8 shrink-0 items-center justify-center rounded-lg text-xs font-semibold text-white"
            style={{ backgroundColor: color }}
          >
            {initialsOf(name) || '?'}
          </span>
        ) : (
          <IconTile>{icon}</IconTile>
        )}
        <div className="min-w-0 flex-1 basis-48 space-y-0.5">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <span id={nameId} className={cn(rowTitle, 'truncate')}>{name}</span>
            {details?.active && (
              <span className="rounded-md bg-muted px-1.5 py-0.5 text-[13px] font-medium">
                {m['pages.settings.connections.card.defaultBadge']()}
              </span>
            )}
            {disconnected && (
              <span className="rounded-md bg-danger-surface px-1.5 py-0.5 text-[13px] font-medium text-danger-accent">
                {m['pages.settings.connections.disconnected']()}
              </span>
            )}
          </div>
          <p className={cn(rowDescription, 'truncate')} title={connection.email}>
            {connection.email}
          </p>
          {detailsLoading && !details ? (
            <div className="space-y-1.5 pt-1" role="status" aria-busy="true">
              <Skeleton className="h-3 w-40" />
              <Skeleton className="h-3 w-32" />
            </div>
          ) : details ? (
            <div className={cn(rowDescription, 'space-y-0.5')}>
              <p>
                {server} ·{' '}
                <Tooltip>
                  <TooltipTrigger asChild>
                    <span tabIndex={0} className="cursor-default rounded-sm underline decoration-dotted underline-offset-2">
                      {synced}
                    </span>
                  </TooltipTrigger>
                  {exact && <TooltipContent>{exact}</TooltipContent>}
                </Tooltip>
              </p>
              {details.volume && (
                <p>
                  {messages} · {size}
                </p>
              )}
              {usage && open && (
                <p>
                  {m['pages.settings.connections.card.storageBreakdown']({
                    mail: formatBytes(usage.mailBytes),
                    cache: formatBytes(usage.cacheBytes),
                    index: formatBytes(usage.indexBytes),
                  })}
                </p>
              )}
              {details.status === 'outbox_degraded' && <p>{m['common.app.checkOutbox']()}</p>}
            </div>
          ) : detailsError ? (
            <p role="alert" className={rowDescription}>
              {m['pages.settings.connections.card.detailsError']()}{' '}
              <button type="button" className="underline" onClick={retryDetails}>
                {m['common.actions.retry']()}
              </button>
            </p>
          ) : null}
        </div>
        <Button
          type="button"
          variant="ghost"
          className={cn(subtleButton, 'shrink-0 gap-1')}
          id={toggleId}
          aria-labelledby={`${toggleId} ${nameId}`}
          aria-expanded={open}
          aria-controls={panelId}
          onClick={() => { setOpened(true); setOpen((value) => !value); }}
        >
          {m['pages.settings.connections.card.manage']()}
          <ChevronRight className={cn('size-3.5 transition-transform', open && 'rotate-90')} aria-hidden />
        </Button>
      </div>
      {opened && (
        <div id={panelId} hidden={!open} role="region" aria-labelledby={`${toggleId} ${nameId}`} className="space-y-4 border-t border-border/60 pt-3 text-sm">
          <AccountSettings connection={connection} color={details?.color} />
          <div className="space-y-2">
            {details && (
              <p className="text-muted-foreground">
                {m['pages.settings.connections.card.connection']()}: {details.host} ·{' '}
                {details.oauth
                  ? m['pages.settings.connections.card.authOAuth']()
                  : m['pages.settings.connections.card.authPassword']()}
              </p>
            )}
            {!!shared.length && (
              <p className="break-words text-muted-foreground">{m['common.app.sharesSignIn']({ accounts: shared.join(', ') })}</p>
            )}
            {connectionSettings}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {!disconnected && <SyncButton id={connection.id} />}
            {usage && <ClearCacheButton id={connection.id} clearable={usage.clearableBytes} />}
            {disconnected && reconnect}
            {details && !details.active && (
              <Button type="button" variant="ghost" className={subtleButton} onClick={activate}>
                {m['common.app.useAsDefault']()}
              </Button>
            )}
            <span className="ml-auto">{remove}</span>
          </div>
        </div>
      )}
    </div>
  );
}

function AccountSettings({
  connection,
  color,
}: {
  connection: { id: string; email: string };
  color?: string;
}) {
  const id = connection.id;
  const trpc = useTRPC();
  const cache = useQueryClient();
  const prefs = useQuery({
    queryKey: ['account-prefs', id],
    queryFn: () => invoke<Prefs>('trpc_invoke', { path: 'connections.prefs', input: { accountId: id } }),
    staleTime: 0,
  });
  const aliases = useQuery({
    queryKey: ['account-aliases', id],
    queryFn: () =>
      invoke<SenderChoice[]>('trpc_invoke', { path: 'mail.getEmailAliases', input: { accountId: id } }),
    staleTime: 0,
  });
  const save = useMutation({
    mutationFn: (changes: Record<string, string>) =>
      invoke('trpc_invoke', { path: 'connections.savePrefs', input: { accountId: id, ...changes } }),
  });
  const [changes, set] = useState<Record<string, string>>({});
  // Only fields that differ from what is saved count as edits.
  const savedValues: Record<string, string> = prefs.data
    ? {
        mailboxName: prefs.data.mailboxName ?? '',
        mailboxColor: prefs.data.mailboxColor ?? color ?? '',
        defaultEmailAlias: preferredSender(prefs.data.defaultEmailAlias, aliases.data ?? []),
        personalSignature: prefs.data.personalSignature ?? '',
        newMailNotifications: prefs.data.newMailNotifications ?? 'all',
      }
    : {};
  const edits = changedFields(changes, savedValues);
  const dirty = Object.keys(edits).length > 0;
  useUnsavedSettings(dirty && !save.isPending);

  if (prefs.isError) {
    return (
      <p role="alert">
        {m['pages.settings.connections.card.prefsError']()}{' '}
        <button type="button" className="underline" onClick={() => void prefs.refetch()}>
          {m['common.actions.retry']()}
        </button>
      </p>
    );
  }
  if (!prefs.data) {
    return (
      <div className="space-y-2" role="status" aria-busy="true">
        <Skeleton className="h-9 w-full" />
        <Skeleton className="h-9 w-full" />
        <Skeleton className="h-16 w-full" />
      </div>
    );
  }
  const saved = prefs.data;
  const choices = aliases.data ?? [];
  const from = changes.defaultEmailAlias ?? preferredSender(saved.defaultEmailAlias, choices);
  const swatch = changes.mailboxColor ?? saved.mailboxColor ?? color;
  const field = <K extends string>(key: K, value: string) => set((current) => ({ ...current, [key]: value }));
  return (
    <div className="space-y-3">
      <label className="block">
        {m['pages.settings.connections.card.displayName']()}
        <input
          className={fieldClass}
          maxLength={100}
          placeholder={m['pages.settings.connections.card.displayNamePlaceholder']()}
          value={changes.mailboxName ?? saved.mailboxName ?? ''}
          onChange={(e) => field('mailboxName', e.target.value)}
        />
      </label>
      <div className="flex flex-wrap items-center gap-2">
        {m['pages.settings.connections.card.accountColor']()}
        {Object.entries(accents).map(([name, value]) => (
          <button
            key={name}
            type="button"
            aria-label={name}
            aria-pressed={swatch === value}
            className="size-5 rounded-full aria-pressed:ring-2 aria-pressed:ring-foreground aria-pressed:ring-offset-2"
            style={{ backgroundColor: value }}
            onClick={() => field('mailboxColor', value)}
          />
        ))}
      </div>
      <label className="flex flex-wrap items-center gap-3">
        <span className="flex-1">{m['pages.settings.connections.card.defaultFrom']()}</span>
        <Select
          value={from || undefined}
          disabled={!choices.length}
          onValueChange={(value) => field('defaultEmailAlias', value)}
        >
          <SelectTrigger className={cn(selectTrigger, 'px-2')}>
            <SelectValue
              placeholder={aliases.isLoading ? m['common.actions.loading']() : connection.email}
            />
          </SelectTrigger>
          <SelectContent>
            {choices.map((a) => (
              <SelectItem
                key={a.email}
                value={a.email}
                disabled={a.expiresAt != null && a.expiresAt <= Date.now()}
              >
                {a.email}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </label>
      <label className="block">
        {m['pages.createEmail.signature.title']()}
        <textarea
          className={fieldClass}
          rows={3}
          maxLength={2000}
          value={changes.personalSignature ?? saved.personalSignature ?? ''}
          onChange={(e) => field('personalSignature', e.target.value)}
        />
      </label>
      <label className="flex flex-wrap items-center gap-3">
        <span className="flex-1">{m['navigation.settings.alerts']()}</span>
        <Select
          value={changes.newMailNotifications ?? saved.newMailNotifications ?? 'all'}
          onValueChange={(value) => field('newMailNotifications', value)}
        >
          <SelectTrigger className={cn(selectTrigger, 'px-2')}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">{m['pages.settings.connections.card.notifyAll']()}</SelectItem>
            <SelectItem value="important">
              {m['pages.settings.connections.card.notifyImportant']()}
            </SelectItem>
            <SelectItem value="none">{m['pages.settings.connections.card.notifyNone']()}</SelectItem>
          </SelectContent>
        </Select>
      </label>
      {dirty && (
        <Button
          type="button"
          className={primaryButton}
          disabled={save.isPending}
          onClick={async () => {
            try {
              await save.mutateAsync(edits);
              const [refreshed] = await Promise.all([
                prefs.refetch(),
                cache.invalidateQueries({ queryKey: ['mailbox-details'] }),
                cache.invalidateQueries({ queryKey: trpc.settings.get.queryKey() }),
              ]);
              // Keep what was typed while saving; only clear once fresh data is in.
              if (!refreshed.isError) set((current) => withoutSubmitted(current, edits));
            } catch {
              toast.error(m['common.settings.failedToSave']());
            }
          }}
        >
          {m['common.actions.saveChanges']()}
        </Button>
      )}
    </div>
  );
}
