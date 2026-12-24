import { useMailboxDetails } from '@/components/settings/mailbox-actions';
import { AccountCard } from '@/components/settings/account-card';
import { useRefreshAccountQueries } from '@/hooks/use-connections';
import { useRemovalSummary, RemovalSummary } from '@/components/settings/removal-summary';
import { useAtomValue } from 'jotai';
import { composing } from '@/lib/compose-dock';
import { useActiveConnection } from '@/hooks/use-connections';
import {
  SettingsGroup,
  destructiveButton,
  primaryButton,
  rowClass,
  subtleButton,
} from '@/components/settings/settings-ui';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
  DialogClose,
} from '@/components/ui/dialog';
import { ImapReconnectDialog } from '@/components/connection/imap-reconnect';
import { SettingsCard } from '@/components/settings/settings-card';
import { AddConnectionDialog } from '@/components/connection/add';

import { Plus, Unplug, Mail, Settings2 } from 'lucide-react';
import { useConnections } from '@/hooks/use-connections';
import { getReconnectPath } from '@/lib/auth-recovery';
import { useTRPC } from '@/providers/query-provider';
import { Skeleton } from '@/components/ui/skeleton';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useThreads } from '@/hooks/use-threads';
import { emailProviders } from '@/lib/constants';
import { Button } from '@/components/ui/button';
import { signOut, useSession } from '@/lib/auth-client';
import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router';
import { m } from '@/paraglide/messages';
import { useQueryState } from 'nuqs';
import { cn } from '@/lib/utils';
import { toast } from 'sonner';

export default function ConnectionsPage() {
  const navigate = useNavigate();
  const composingNow = useAtomValue(composing);
  const { data: active } = useActiveConnection();
  const { data, isError, isLoading, refetch: refetchConnections } = useConnections();
  const { refetch } = useSession();

  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const details = useMailboxDetails();
  useEffect(() => { if (data) void details.refetch(); }, [data, active?.id]);
  const refresh = useRefreshAccountQueries();
  const activate = useMutation(trpc.connections.setDefault.mutationOptions());
  const [removing, setRemoving] = useState<string | null>(null);
  const summary = useRemovalSummary(!!removing, removing);
  const { mutateAsync: deleteConnection, isPending: deleting } = useMutation(trpc.connections.delete.mutationOptions());
  const [{ refetch: refetchThreads }] = useThreads();
  const [imapError, setImapError] = useQueryState('imapError');
  const [imapConnected, setImapConnected] = useQueryState('imapConnected');

  // Result of the IMAP OAuth (XOAUTH2) redirect flow.
  useEffect(() => {
    if (imapConnected) {
      toast.success(m['pages.settings.connections.imap.success']());
      void setImapConnected(null);
      void refetchConnections();
    }
    if (imapError) {
      toast.error(m['pages.settings.connections.imap.oauthError']({ reason: imapError }));
      void setImapError(null);
    }
  }, [imapConnected, imapError, setImapConnected, setImapError, refetchConnections]);
  const disconnectAccount = async (connectionId: string) => {
    if (!summary.data || summary.isFetching || summary.isError || deleting || removing !== connectionId) return;
    if (composingNow && connectionId === active?.id) {
      toast.info(m['common.navUser.closeDraftBeforeRemoveAccount']());
      return;
    }
    try {
      await deleteConnection({ connectionId });
    } catch (error) {
      console.error('Error disconnecting account:', error);
      toast.error(m['pages.settings.connections.disconnectError']());
      return;
    }
    setRemoving(null);
    void details.refetch();
    if (data?.connections.length === 1) {
      await signOut();
      window.location.replace('/login');
      return;
    }
    toast.success(m['pages.settings.connections.disconnectSuccess']());
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: trpc.connections.list.queryKey() }),
      queryClient.invalidateQueries({ queryKey: trpc.connections.getDefault.queryKey() }),
      queryClient.invalidateQueries({ queryKey: trpc.mail.listThreads.infiniteQueryKey() }),
      queryClient.invalidateQueries({ queryKey: trpc.mail.listUnifiedInbox.infiniteQueryKey() }),
      queryClient.invalidateQueries({ queryKey: trpc.mail.count.queryKey() }),
      queryClient.invalidateQueries({ queryKey: trpc.labels.list.queryKey() }),
      queryClient.invalidateQueries({ queryKey: trpc.mail.syncStatus.queryKey() }),
    ]);
    void refetchConnections();
    refetch();
    void refetchThreads();
  };

  const addEmailButton = (onClick?: () => void) => (
    <Button className={cn(primaryButton, 'gap-1.5')} onClick={onClick}>
      <Plus className="size-3.5" />
      {m['pages.settings.connections.addEmail']()}
    </Button>
  );

  return (
    <SettingsCard
      title={m['pages.settings.connections.title']()}
      description={m['pages.settings.connections.description']()}
      action={
        <AddConnectionDialog>{addEmailButton()}</AddConnectionDialog>
      }
    >
      <p className="text-sm text-muted-foreground">{m['pages.settings.ui.removeNote']()}</p>
      {isError ? <p role="alert">{m['pages.settings.ui.accountsLoadFailed']()} <button className="underline" onClick={() => void refetchConnections()}>{m['common.actions.retry']()}</button></p> : isLoading ? (
        <SettingsGroup>
          {[0, 1, 2].map((n) => (
            <div key={n} className={rowClass}>
              <Skeleton className="size-8 rounded-lg" />
              <div className="flex flex-1 flex-col gap-1.5">
                <Skeleton className="h-3.5 w-32" />
                <Skeleton className="h-3 w-48" />
              </div>
            </div>
          ))}
        </SettingsGroup>
      ) : data?.connections?.length ? (
        <SettingsGroup>
          {data.connections.map((connection) => {
            const Icon =
              emailProviders.find((p) => p.providerId === connection.providerId)?.icon ??
              (['imap','emayler'].includes(connection.providerId) ? Mail : undefined);
            // Legacy native-Emayler accounts reconnect as IMAP too: the
            // Emayler servers are ordinary IMAP/SMTP hosts.
            const isImap = connection.providerId === 'imap' || connection.providerId === 'emayler';
            const isDisconnected = data.disconnectedIds?.includes(connection.id);
            return (
              <AccountCard
                key={connection.id}
                connection={connection}
                icon={Icon && <Icon />}
                details={details.data?.[connection.id]}
                detailsLoading={details.isLoading}
                detailsError={details.isError}
                retryDetails={() => void details.refetch()}
                disconnected={!!isDisconnected}
                shared={data.connections.filter(c => c.id !== connection.id && details.data?.[connection.id]?.shared?.includes(c.id)).map(c => c.email)}
                connectionSettings={isImap ? (
                  <ImapReconnectDialog connectionId={connection.id} onDone={() => void refetchConnections()}>
                    <Button variant="ghost" className={cn(subtleButton, 'gap-1.5')}>
                      <Settings2 className="size-3.5" />
                      {m['pages.settings.connections.card.connectionSettings']()}
                    </Button>
                  </ImapReconnectDialog>
                ) : undefined}
                reconnect={isImap ? (
                  <ImapReconnectDialog connectionId={connection.id} onDone={() => void refetchConnections()}>
                    <Button variant="ghost" className={cn(subtleButton, 'gap-1.5')}>
                      <Unplug className="size-3.5" />
                      {m['pages.settings.connections.reconnect']()}
                    </Button>
                  </ImapReconnectDialog>
                ) : (
                  <Button
                    variant="ghost"
                    className={cn(subtleButton, 'gap-1.5')}
                    onClick={() => navigate(getReconnectPath(connection.providerId, connection.email))}
                  >
                    <Unplug className="size-3.5" />
                    {m['pages.settings.connections.reconnect']()}
                  </Button>
                )}
                remove={
                  <Dialog open={removing === connection.id} onOpenChange={(open) => {
                    if (!deleting) setRemoving(open ? connection.id : null);
                  }}>
                    <DialogTrigger asChild>
                      <Button variant="ghost" className={destructiveButton}>
                        {m['pages.settings.connections.card.removeFromMac']()}
                      </Button>
                    </DialogTrigger>
                    <DialogContent className="rounded-2xl">
                      <DialogHeader>
                        <DialogTitle className="text-[15px]">
                          {m['pages.settings.connections.disconnectTitle']()}
                        </DialogTitle>
                        <DialogDescription className="text-sm">
                          <bdi className="mb-2 block break-all font-medium">{connection.email}</bdi>
                          {m['pages.settings.connections.disconnectDescription']()}
                        </DialogDescription>
                      </DialogHeader>
                      <RemovalSummary summary={summary} />
                      {data.connections.length === 1 && <p className="text-sm">{m['pages.settings.ui.lastAccountNote']()}</p>}
                      <div className="flex justify-end gap-2">
                        <DialogClose asChild>
                          <Button variant="ghost" className={subtleButton}>
                            {m['pages.settings.connections.cancel']()}
                          </Button>
                        </DialogClose>
                        <Button
                          variant="ghost"
                          disabled={!summary.data || summary.isFetching || summary.isError || deleting}
                          className={destructiveButton}
                          onClick={() => disconnectAccount(connection.id)}
                        >
                          {m['pages.settings.connections.remove']()}
                        </Button>
                      </div>
                    </DialogContent>
                  </Dialog>
                }
                activate={async () => {
                  if (composingNow) return void toast.info(m['common.navUser.closeDraftBeforeSwitchAccounts']());
                  if (activate.isPending) return;
                  try {
                    await activate.mutateAsync({connectionId:connection.id});
                    await refresh();
                    await details.refetch();
                  } catch { toast.error(m['common.navUser.failedToSwitchAccount']()); }
                }}
              />
            );
          })}
        </SettingsGroup>
      ) : <p>{m['pages.settings.ui.noAccounts']()}</p>}
    </SettingsCard>
  );
}
