import { useSettings } from '@/hooks/use-settings';
import { composing, useCloseComposer } from '@/lib/compose-dock';
import { useAtomValue } from 'jotai';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Check, HelpCircle, Inbox, Moon, Plus, SlidersHorizontal, Sun, Users } from 'lucide-react';
import { useRefreshAccountQueries, useActiveConnection, useConnections } from '@/hooks/use-connections';
import { useCallback, useEffect, useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { Link, useLocation, useNavigate } from 'react-router';
import { useLoading } from '../context/loading-context';
import { useSession } from '@/lib/auth-client';
import { AccountPicture } from '@/components/ui/person';
import { AddConnectionDialog } from '../connection/add';
import { dispatchAddConnectionRequest } from '@/lib/first-run';
import { useTRPC } from '@/providers/query-provider';
import { useSidebar } from '@/components/ui/sidebar';
import { m } from '@/paraglide/messages';
import { useTheme } from 'next-themes';
import { applyTheme } from '@/lib/theme-transition';
import { useQueryState } from 'nuqs';
import { cn } from '@/lib/utils';
import { toast } from 'sonner';
import { PROJECT_REPOSITORY_URL } from '@/config/site';

export function NavUser({ compact = false }: { compact?: boolean }) {
  const { data: session } = useSession();
  const { data } = useConnections();
  const [isRendered, setIsRendered] = useState(false);
  const { resolvedTheme, systemTheme, setTheme } = useTheme();
  const { state: sidebarState } = useSidebar();
  const state = compact ? 'collapsed' : sidebarState;
  const trpc = useTRPC();
  const [, setThreadId] = useQueryState('threadId');
  const { mutateAsync: setDefaultConnection } = useMutation(
    trpc.connections.setDefault.mutationOptions(),
  );
  const { mutateAsync: saveUserSettings, isPending: savingTheme } = useMutation(trpc.settings.save.mutationOptions());
  const pathname = useLocation().pathname;
  const navigate = useNavigate();
  const isUnifiedActive = pathname === '/mail/unified';
  const queryClient = useQueryClient();
  const { data: activeConnection, refetch: refetchActiveConnection } = useActiveConnection();
  const [category] = useQueryState('category', { defaultValue: 'All Mail' });
  const switching = useLoading();
  const refreshAccountQueries = useRefreshAccountQueries();

  const getSettingsHref = useCallback(() => {
    const currentPath = category
      ? `${pathname}?category=${encodeURIComponent(category)}`
      : pathname;
    return `/settings/general?from=${encodeURIComponent(currentPath)}`;
  }, [pathname, category]);

  const { data: activeAccount } = useActiveConnection();
  const prefs = useSettings().data?.settings;
  const mailboxLabel = prefs?.mailboxName?.trim() || activeAccount?.name?.trim() || activeAccount?.email?.split('@')[0] || 'Mailbox';

  useEffect(() => setIsRendered(true), []);

  const composingNow = useAtomValue(composing);
  const closeComposer = useCloseComposer();

  const handleAccountSwitch = (connectionId: string) => async () => {
    const currentId = activeConnection?.id ?? activeAccount?.id;
    const switchAccount = async () => {
      // Picking an account from the unified inbox leaves it for that account's own inbox.
      if (isUnifiedActive) navigate('/mail/inbox');
      if (!connectionId || !currentId || connectionId === currentId) return;
      if (switching.isBusy()) return;
      switching.setLoading(true);

      try {
        setThreadId(null);

        await setDefaultConnection({ connectionId });

        await refreshAccountQueries();
      } catch (error) {
        console.error('Error switching accounts:', error);
        toast.error(m['common.navUser.failedToSwitchAccount']());

        await refetchActiveConnection();
      } finally {
        switching.setLoading(false);
      }
    };
    if (composingNow && connectionId !== currentId) {
      toast.info(m['common.navUser.closeDraftBeforeSwitchAccounts'](), {
        action: {
          label: m['common.actions.saveAndCloseDraft'](),
          onClick: async () => {
            const saved = await closeComposer();
            if (!saved) return;
            await switchAccount();
          },
        },
      });
      return;
    }
    await switchAccount();
  };

  const handleThemeToggle = async () => {
    const next: 'light' | 'dark' = resolvedTheme === 'dark' ? 'light' : 'dark';
    try {
      await saveUserSettings({ colorTheme: next });
      queryClient.setQueryData(trpc.settings.get.queryKey(), (current) =>
        current ? { ...current, settings: { ...current.settings, colorTheme: next } } : current,
      );
      applyTheme(next, resolvedTheme, systemTheme, setTheme);
    } catch {
      toast.error(m['common.settings.failedToSave']());
    }
  };

  if (!isRendered || !session) return null;

  const accounts = data?.connections ?? [];
  const email = activeAccount?.email || session.user.email;
  const dark = resolvedTheme === 'dark';
  const itemClass = 'min-h-9 cursor-pointer gap-2.5 rounded-[14px] px-2.5 text-sm [&_svg]:size-[17px]!';

  const menu = (
    <DropdownMenuContent
      className="w-[264px] rounded-[25px] p-[7px]"
      align="start"
      side={compact ? 'bottom' : 'top'}
      sideOffset={8}
    >
      {accounts.map((account) => {
        const current = account.id === activeAccount?.id && !isUnifiedActive;
        return (
          <DropdownMenuItem
            key={account.id}
            onSelect={() => void handleAccountSwitch(account.id)()}
            aria-current={current ? 'true' : undefined}
            className={cn(itemClass, 'min-h-12', current && 'bg-selected-nav focus:bg-selected-nav')}
          >
            <AccountPicture email={account.email} picture={account.picture} />
            <span className="min-w-0 flex-1 leading-tight">
              <span className="block truncate font-semibold">{account.name || account.email}</span>
              {account.name && (
                <span className="text-muted-foreground block truncate">{account.email}</span>
              )}
            </span>
            {current && <Check strokeWidth={1.8} aria-hidden="true" />}
          </DropdownMenuItem>
        );
      })}
      {compact && accounts.length > 1 && (
        <DropdownMenuItem className={itemClass} onSelect={() => navigate('/mail/unified')}>
          <Inbox strokeWidth={1.8} aria-hidden="true" />
          {m['navigation.sidebar.unifiedInbox']()}
        </DropdownMenuItem>
      )}
      {/* After the menu has gone, so the dialog gets the focus. */}
      <DropdownMenuItem
        className={itemClass}
        onSelect={() => setTimeout(() => dispatchAddConnectionRequest(), 0)}
      >
        <Plus strokeWidth={1.8} aria-hidden="true" />
        {m['pages.settings.connections.addEmail']()}
      </DropdownMenuItem>
      <DropdownMenuItem
        role="menuitemcheckbox"
        aria-checked={dark}
        aria-label={m['common.navUser.appTheme']()}
        disabled={savingTheme}
        onSelect={(event) => {
          event.preventDefault();
          void handleThemeToggle();
        }}
        className="relative my-1.5 grid h-[38px] cursor-pointer grid-cols-2 place-items-center rounded-full bg-selected-nav p-[3px] focus:bg-selected-nav data-disabled:opacity-100"
      >
        <span
          aria-hidden="true"
          className={cn(
            'bg-primary absolute inset-y-[3px] left-[3px] w-[calc(50%-3px)] rounded-full transition-transform duration-300 ease-[cubic-bezier(0.32,0.72,0,1)]',
            dark && 'translate-x-full',
          )}
        />
        <Sun strokeWidth={1.8} aria-hidden="true" className={cn('relative size-[17px]!', dark ? 'text-muted-foreground' : 'text-primary-foreground')} />
        <Moon strokeWidth={1.8} aria-hidden="true" className={cn('relative size-[17px]!', dark ? 'text-primary-foreground' : 'text-muted-foreground')} />
      </DropdownMenuItem>
      <DropdownMenuItem className={itemClass} onSelect={() => navigate('/settings/connections')}>
        <Users strokeWidth={1.8} aria-hidden="true" />
        {m['common.unifiedInbox.manageConnections']()}
      </DropdownMenuItem>
      <DropdownMenuItem asChild className={itemClass}>
        <a href={PROJECT_REPOSITORY_URL} target="_blank" rel="noreferrer">
          <HelpCircle strokeWidth={1.8} aria-hidden="true" />
          {m['common.navUser.customerSupport']()}
        </a>
      </DropdownMenuItem>
      <DropdownMenuItem className={itemClass} onSelect={() => navigate(getSettingsHref())}>
        <SlidersHorizontal strokeWidth={1.8} aria-hidden="true" />
        {m['common.actions.settings']()}
      </DropdownMenuItem>
    </DropdownMenuContent>
  );

  const picture = <AccountPicture email={email} picture={activeAccount?.picture} />;

  return (
    <>
      {/* Always mounted: it also answers requests made elsewhere (first run, login). */}
      <AddConnectionDialog>
        <button type="button" hidden />
      </AddConnectionDialog>
      <DropdownMenu>
        {state === 'collapsed' ? (
          <DropdownMenuTrigger asChild>
            <button type="button" aria-label={email} className="mx-auto block shrink-0 rounded-full">
              {picture}
            </button>
          </DropdownMenuTrigger>
        ) : (
          <div className="flex h-[50px] rounded-full border border-(--glass-border) bg-(--glass) shadow-(--shadow-pop) backdrop-blur-[15px]">
            <DropdownMenuTrigger asChild>
              <button type="button" className="flex min-w-0 flex-1 items-center gap-2.5 rounded-full py-1.5 pl-2 text-left">
                {picture}
                <span className="min-w-0 flex-1 text-sm leading-tight tracking-[-0.01em]">
                  <span className="block truncate font-semibold">
                    {prefs?.mailboxColor && (
                      <span
                        className="mr-1.5 inline-block size-2 rounded-full"
                        style={{ backgroundColor: prefs.mailboxColor }}
                      />
                    )}
                    {mailboxLabel}
                  </span>
                  <span className="block truncate">{email}</span>
                </span>
              </button>
            </DropdownMenuTrigger>
            <Link
              to={getSettingsHref()}
              aria-label={m['common.actions.settings']()}
              className="grid w-11 shrink-0 place-items-center rounded-full"
            >
              <SlidersHorizontal strokeWidth={1.8} className="size-[17px]" />
            </Link>
          </div>
        )}
        {menu}
      </DropdownMenu>
    </>
  );
}
