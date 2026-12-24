import { composing, useCloseComposer } from '@/lib/compose-dock';
import { MailRowContent } from '@/components/mail/mail-row-content';
import { rowHeightClass, ThreadRowSkeleton } from '@/components/mail/mail-list';
import { MailLoadError } from '@/components/mail/mail-load-error';
import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useOptimisticActions } from '@/hooks/use-optimistic-actions';
import { useOptimisticThreadState } from './optimistic-thread-state';
import { useLoading } from '@/components/context/loading-context';
import { useRefreshAccountQueries, useActiveConnection } from '@/hooks/use-connections';
import { CircleAlert, FilePenLine, Users } from 'lucide-react';
import { useUnifiedInbox } from '@/hooks/use-unified-inbox';
import { EmptyStateIcon } from '../icons/empty-mail';
import { useTRPC } from '@/providers/query-provider';
import { useMutation } from '@tanstack/react-query';
import { cn, dayLabel, listTime } from '@/lib/utils';
import { useSettings } from '@/hooks/use-settings';
import { useMailTimezone } from '@/lib/timezones';
import { mailPreview } from '@/lib/mail-preview';
import { getLocale } from '@/paraglide/runtime';
import { VList, type VListHandle } from 'virtua';
import { m } from '@/paraglide/messages';
import { useAtomValue } from 'jotai';
import { useQueryState } from 'nuqs';
import { Link } from 'react-router';
import { toast } from 'sonner';

/** Distinguishes accounts at a glance; assigned by each account's position in the list. */
const ACCOUNT_COLORS = [
  'bg-mainBlue',
  'bg-palette-green',
  'bg-warning',
  'bg-accent-violet',
  'bg-danger-accent',
  'bg-palette-teal',
  'bg-palette-pink',
  'bg-palette-slate',
];

const LOAD_MORE_THRESHOLD = 10;

type UnifiedThread = ReturnType<typeof useUnifiedInbox>['threads'][number];
type UnifiedConnection = ReturnType<typeof useUnifiedInbox>['connections'][number];
type AccountInfo = UnifiedConnection & { color: string };

export function UnifiedInboxList({ isDesktop }: { isDesktop: boolean }) {
  const trpc = useTRPC();
  const switching = useLoading();
  const refreshAccountQueries = useRefreshAccountQueries();
  const { data: activeConnection } = useActiveConnection();
  const { data: settingsData } = useSettings();
  const { optimisticMarkAsRead } = useOptimisticActions();
  const [threadId, setThreadId] = useQueryState('threadId');
  const [, setDraftId] = useQueryState('draftId');
  const [, setMode] = useQueryState('mode');
  const [, setActiveReplyId] = useQueryState('activeReplyId');
  const { mutateAsync: setDefaultConnection } = useMutation(
    trpc.connections.setDefault.mutationOptions(),
  );
  const { query, threads, connections, failedConnectionIds, loadMore } = useUnifiedInbox();
  const vListRef = useRef<VListHandle>(null);
  const composingNow = useAtomValue(composing);
  const closeComposer = useCloseComposer();

  const accounts = useMemo(() => {
    const map = new Map<string, AccountInfo>();
    connections.forEach((connection, i) => {
      map.set(connection.id, {
        ...connection,
        color: ACCOUNT_COLORS[i % ACCOUNT_COLORS.length],
      });
    });
    return map;
  }, [connections]);

  const failedAccounts = useMemo(
    () => failedConnectionIds.map((id) => accounts.get(id)).filter((a) => !!a),
    [failedConnectionIds, accounts],
  );

  /**
   * Every thread action (read, archive, reply...) runs against the default connection, so a
   * thread from another account is opened by making its account the default first. Unlike the
   * account switcher, the unified list itself is kept: it already covers every account.
   */
  const openThread = useCallback(
    async (thread: UnifiedThread, draftClosed = false) => {
      if (switching.isBusy()) return;
      const autoRead = settingsData?.settings?.autoRead ?? true;
      const needsSwitch = !!activeConnection?.id && thread.connectionId !== activeConnection.id;

      if (needsSwitch && composingNow && !draftClosed) {
        toast.info(m['common.navUser.closeDraftBeforeSwitchAccounts'](), {
          action: {
            label: m['common.actions.saveAndCloseDraft'](),
            onClick: async () => {
              const saved = await closeComposer();
              if (!saved) return;
              await openThread(thread, true);
            },
          },
        });
        return;
      }
      if (needsSwitch) {
        switching.setLoading(true);
        try {
          setThreadId(null);
          await setDefaultConnection({ connectionId: thread.connectionId });
          await refreshAccountQueries(true);
        } catch (error) {
          console.error('[UnifiedInbox] Failed to switch account', error);
          toast.error(m['common.navUser.failedToSwitchAccount']());
          return;
        } finally {
          switching.setLoading(false);
        }
      }

      if (thread.summary?.hasUnread && autoRead) optimisticMarkAsRead([thread.id], true);
      setMode(null);
      setActiveReplyId(null);
      setDraftId(null);
      setThreadId(thread.id);
    },
    [
      activeConnection?.id,
      composingNow,
      closeComposer,
      settingsData,
      switching,
      refreshAccountQueries,
      setThreadId,
      setDefaultConnection,
      optimisticMarkAsRead,
      setMode,
      setActiveReplyId,
      setDraftId,
    ],
  );

  const { hasNextPage, isLoading, isFetching } = query;
  const maybeLoadMore = useCallback(() => {
    const vList = vListRef.current;
    if (!vList || !hasNextPage || isLoading || isFetching) return;
    if (threads.length - 1 - vList.findEndIndex() < LOAD_MORE_THRESHOLD) loadMore();
  }, [threads.length, hasNextPage, isLoading, isFetching, loadMore]);

  useEffect(() => {
    maybeLoadMore();
    const frame = requestAnimationFrame(maybeLoadMore);
    return () => cancelAnimationFrame(frame);
  }, [maybeLoadMore]);

  return (
    <div className="flex h-full w-full flex-col">
      {failedAccounts.length > 0 && (
        <p className="bg-muted mx-2 mb-2 flex items-center gap-2 rounded-xl px-3 py-2 text-sm">
          <CircleAlert className="text-destructive size-4 shrink-0" />
          <span className="min-w-0 flex-1">
            {m['common.unifiedInbox.accountsUnavailable']({
              accounts: failedAccounts.map((a) => a.email).join(', '),
            })}
          </span>
          <Link to="/settings/connections" className="shrink-0 font-medium underline underline-offset-4">
            {m['common.unifiedInbox.manageConnections']()}
          </Link>
        </p>
      )}
      {isLoading ? (
        Array.from({ length: 8 }, (_, i) => <ThreadRowSkeleton key={i} isDesktop={isDesktop} />)
      ) : query.isError ? (
        <MailLoadError onRetry={() => void query.refetch()} />
      ) : threads.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-7 text-center">
          <EmptyStateIcon width={200} height={200} />
          <p className="text-lg">{m['common.unifiedInbox.empty']()}</p>
        </div>
      ) : (
        <VList
          ref={vListRef}
          count={threads.length}
          overscan={3}
          className="scrollbar-none flex-1 overflow-x-hidden"
          onScroll={maybeLoadMore}
        >
          {(index) => {
            const thread = threads[index];
            const day = dayOf(thread);
            return (
              <div key={`${thread.connectionId}:${thread.id}`}>
                {day && day !== dayOf(threads[index - 1]) && (
                  <div
                    role="presentation"
                    className={cn('text-muted-foreground flex h-8 items-center px-[18px] text-sm', index > 0 && 'mt-3')}
                  >
                    {day}
                  </div>
                )}
                <UnifiedThreadRow
                  thread={thread}
                  account={accounts.size > 1 ? accounts.get(thread.connectionId) : undefined}
                  isSelected={thread.id === threadId && thread.connectionId === activeConnection?.id}
                  isDesktop={isDesktop}
                  onOpen={openThread}
                />
              </div>
            );
          }}
        </VList>
      )}
    </div>
  );
}

const dayOf = (thread?: UnifiedThread) =>
  thread?.summary?.latest?.receivedOn
    ? dayLabel(thread.summary.latest.receivedOn, getLocale())
    : '';

type UnifiedThreadRowProps = {
  thread: UnifiedThread;
  account: AccountInfo | undefined;
  isSelected: boolean;
  isDesktop: boolean;
  onOpen: (thread: UnifiedThread) => Promise<void>;
};

const UnifiedThreadRow = memo(function UnifiedThreadRow({
  thread,
  account,
  isSelected,
  isDesktop,
  onOpen,
}: UnifiedThreadRowProps) {
  useMailTimezone();
  const summary = thread.summary;
  const latest = summary?.latest;
  // Optimistic read state is keyed by thread id; only meaningful for the active account's
  // threads, but ids are provider-unique so cross-account collisions aren't a concern.
  const optimistic = useOptimisticThreadState(thread.id);
  const [pending, setPending] = useState(false);

  if (!summary || !latest) {
    return <ThreadRowSkeleton isDesktop={isDesktop} />;
  }

  const unread =
    optimistic.optimisticRead !== null ? !optimistic.optimisticRead : summary.hasUnread;
  const senderName = latest.sender?.name?.trim().replace(/^['"]|['"]$/g, '') || '';
  const senderText = senderName || latest.sender?.email || '';

  const handleClick = async () => {
    setPending(true);
    try {
      await onOpen(thread);
    } finally {
      setPending(false);
    }
  };

  const preview = mailPreview(latest);
  return (
    <button
      type="button"
      data-mail-row=""
      data-unified-row=""
      onClick={handleClick}
      disabled={pending}
      aria-current={isSelected ? 'true' : undefined}
      className={cn(
        'hover:bg-surface-hover mx-2 flex w-[calc(100%-1rem)] items-center rounded-xl text-left transition-colors',
        rowHeightClass(isDesktop),
        isSelected && 'bg-selected-row hover:bg-selected-row',
        pending && 'opacity-60',
      )}
    >
      <MailRowContent
        unread={unread}
        selected={isSelected}
        email={latest.sender?.email ?? ''}
        name={senderText}
        sender={senderText}
        subject={latest.subject || m['common.threadDisplay.noSubject']()}
        preview={preview.text}
        attached={preview.attached}
        time={latest.receivedOn}
        date={latest.receivedOn ? listTime(latest.receivedOn, getLocale()) : null}
        group={summary.isGroupThread ? <Users strokeWidth={1.8} className="size-[17px]" /> : null}
        metadata={
          <>
            {summary.totalReplies > 1 && (
              <span
                className="text-muted-foreground shrink-0 text-sm tabular-nums"
                title={m['common.mailList.replies']()}
              >
                {summary.totalReplies}
              </span>
            )}
            {summary.hasDraft && (
              <FilePenLine
                strokeWidth={1.8}
                aria-label={m['common.mailList.draft']()}
                className="size-3.5 shrink-0 text-(--mail-accent)"
              />
            )}
          </>
        }
        labels={
          account && (
            <span
              title={account.email}
              className="text-muted-foreground flex max-w-28 items-center gap-1.5"
            >
              <span className={cn('size-2 shrink-0 rounded-full', account.color)} />
              <span className="truncate">{account.email}</span>
            </span>
          )
        }
      />
    </button>
  );
});
