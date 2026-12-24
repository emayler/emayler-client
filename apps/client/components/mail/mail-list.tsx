import { mailPreview } from '@/lib/mail-preview';
import { useMailTimezone } from '@/lib/timezones';
import { MailRowContent } from './mail-row-content';
import { rowHeight } from '@/lib/mail-appearance';
import { useOpenComposer } from '@/lib/compose-dock';
import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
} from 'react';
import { ThreadListContextMenu, threadListFetchingAtom } from '@/components/context/thread-context';
import { useThreadPrefetch, useThreadRowData, useThreads } from '@/hooks/use-threads';
import type { ThreadListSummary } from '@emayl/contract';
import { useStillDownloading } from '@/hooks/use-still-downloading';
import { useOptimisticThreadState } from '@/components/mail/optimistic-thread-state';
import { focusedIndexAtom, useMailNavigation } from '@/hooks/use-mail-navigation';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import type { ParsedMessage, ThreadProps } from '@/types';
import type { ParsedDraft } from '@emayl/contract';
import { useOptimisticActions } from '@/hooks/use-optimistic-actions';
import { cn, dayLabel, FOLDERS, listTime } from '@/lib/utils';
import { type ThreadDestination } from '@/lib/thread-actions';
import { useQuery, useQueryClient, type UseQueryResult } from '@tanstack/react-query';
import { useTRPC } from '@/providers/query-provider';
import { useSearchValue } from '@/hooks/use-search-value';
import { EmptyStateIcon } from '../icons/empty-mail';
import { highlightText } from '@/lib/email-utils.client';
import { getMailLoadState } from '@/lib/mail-load-state';
import {
  mailboxSyncBannerScrollPaddingPx,
  mailboxSyncBannerVisibleAtom,
} from '@/lib/mailbox-sync-banner';
import { massSelectAtom, useMail } from '@/components/mail/use-mail';
import { MailLoadError } from './mail-load-error';
import { markThreadOpenStart } from '@/lib/perf';

import { useLabels } from '@/hooks/use-labels';

import { useMediaQuery } from '@/hooks/use-media-query';
import { useSettings } from '@/hooks/use-settings';

import { resolveRowClickAction, type RowClickAction, type RowClickModifiers } from '@/lib/mail-row-click';
import { VList, type VListHandle } from 'virtua';
import { RenderLabels } from './render-labels';
import { useDraft } from '@/hooks/use-drafts';
import { Archive, Check, FilePenLine, Flag, Star, Trash2, Users } from 'lucide-react';
import { Skeleton } from '../ui/skeleton';

import { m } from '@/paraglide/messages';
import { getLocale } from '@/paraglide/runtime';

import { useConfirmDeleteForever } from '@/lib/permanent-delete';
import { buildCategorySearchValue, parseCategoryIds } from '@/hooks/use-categories';
import { useAtom, useAtomValue, useSetAtom } from 'jotai';
import { useMailFolder } from '@/hooks/use-mail-folder';
import { useMailCategories } from './mail';
import { Button } from '../ui/button';
import { useQueryState } from 'nuqs';

/**
 * Stable callbacks shared by every row. Kept on a single object whose identity never
 * changes so row memoization isn't defeated; implementations read latest state via refs.
 */
export type ThreadRowActions = {
  toggleStar: (threadId: string, starred: boolean) => void;
  toggleImportant: (threadId: string, important: boolean) => void;
  moveTo: (threadId: string, destination: ThreadDestination) => void;
  deleteForever: (threadId: string) => void;
  toggleBulkSelected: (threadId: string) => void;
  /** Warm the thread + latest body on open intent (hover / press). */
  prefetch: (threadId: string) => void;
};

/** Folder-derived flags, computed once by the list (rows must not subscribe to the router). */
export type ThreadFolderFlags = {
  isFolderInbox: boolean;
  isFolderSpam: boolean;
  isFolderSent: boolean;
  isFolderBin: boolean;
};

type UserLabels = ReturnType<typeof useLabels>['userLabels'];

/** A listThreads item: id plus the body-free row summary the server attached to it. */
type ThreadListItem = { id: string; historyId?: string | null; summary?: ThreadListSummary | null };

type ThreadRowProps = Omit<ThreadProps, 'message'> & {
  message: ThreadListItem;
  index?: number;
  /** Row is the thread open in ThreadDisplay. Computed by the list so rows don't subscribe to URL state. */
  isSelected?: boolean;
  isBulkSelected?: boolean;
  actions: ThreadRowActions;
  folderFlags: ThreadFolderFlags;
  highlight: string;
  isDesktop: boolean;
  userLabels: UserLabels;
};

/** Hover intent before warming a thread; skips rows the pointer only passes over. */
const PREFETCH_HOVER_DELAY_MS = 120;

export const rowHeightClass = (isDesktop: boolean) =>
  isDesktop ? 'h-[var(--row-height)]' : 'h-[var(--mobile-row-height)]';

export const ThreadRowSkeleton = ({ isDesktop }: { isDesktop: boolean }) => (
  <div
    className={cn('mx-2 flex items-center gap-2.5 pr-3 pl-9 select-none', rowHeightClass(isDesktop))}
    aria-hidden
  >
    <Skeleton className="size-[34px] shrink-0 rounded-full" />
    <div className="flex min-w-0 flex-1 flex-col gap-2">
      <Skeleton className="h-3 w-28" />
      <Skeleton className="h-3 w-3/5" />
    </div>
  </div>
);

/** Star / important / archive / bin bar. Always mounted and CSS-faded on
 *  row hover (mount-on-hover popped/flickered while sweeping rows). */
const ThreadHoverActions = memo(function ThreadHoverActions({
  index,
  displayStarred,
  displayImportant,
  isFolderBin,
  onToggleStar,
  onToggleImportant,
  onMove,
  onDeleteForever,
}: {
  index?: number;
  displayStarred: boolean;
  displayImportant: boolean;
  isFolderBin: boolean;
  onToggleStar: (e: React.MouseEvent) => void;
  onToggleImportant: (e: React.MouseEvent) => void;
  onMove: (destination: ThreadDestination) => void;
  onDeleteForever: () => void;
}) {
  const side = index === 0 ? 'bottom' : 'top';
  return (
    <div className="pointer-events-none absolute top-1/2 right-2 z-local-action flex -translate-y-1/2 items-center opacity-0 transition-opacity duration-(--motion-duration-fast) ease-emayl group-hover:pointer-events-auto group-hover:opacity-100 group-focus-within:pointer-events-auto group-focus-within:opacity-100">
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            aria-label={displayStarred ? m['common.threadDisplay.unstar']() : m['common.threadDisplay.star']()}
            aria-pressed={displayStarred}
            className="size-8 rounded-[10px]"
            onClick={onToggleStar}
          >
            <Star strokeWidth={1.8} className={displayStarred ? 'fill-(--mail-accent) text-(--mail-accent)' : ''} />
          </Button>
        </TooltipTrigger>
        <TooltipContent side={side}>
          {displayStarred ? m['common.threadDisplay.unstar']() : m['common.threadDisplay.star']()}
        </TooltipContent>
      </Tooltip>
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            aria-label={m['common.mail.toggleImportant']()}
            aria-pressed={displayImportant}
            className="size-8 rounded-[10px]"
            onClick={onToggleImportant}
          >
            <Flag strokeWidth={1.8} className={displayImportant ? 'fill-warning text-warning' : ''} />
          </Button>
        </TooltipTrigger>
        <TooltipContent side={side}>
          {m['common.mail.toggleImportant']()}
        </TooltipContent>
      </Tooltip>
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            aria-label={m['common.threadDisplay.archive']()}
            className="size-8 rounded-[10px]"
            onClick={(e) => {
              e.stopPropagation();
              onMove('archive');
            }}
          >
            <Archive strokeWidth={1.8} />
          </Button>
        </TooltipTrigger>
        <TooltipContent side={side}>
          {m['common.threadDisplay.archive']()}
        </TooltipContent>
      </Tooltip>
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            aria-label={isFolderBin ? m['common.mail.deleteFromBin']() : m['common.actions.Bin']()}
            className="size-8 rounded-[10px]"
            onClick={(e: React.MouseEvent) => {
              e.stopPropagation();
              if (isFolderBin) onDeleteForever();
              else onMove('bin');
            }}
          >
            <Trash2 strokeWidth={1.8} />
          </Button>
        </TooltipTrigger>
        <TooltipContent side={side}>
          {isFolderBin ? m['common.mail.deleteFromBin']() : m['common.actions.Bin']()}
        </TooltipContent>
      </Tooltip>
    </div>
  );
});

/*
 * Perf: a row re-renders only when its own props, row data, optimistic state or hover state
 * change. Do NOT add useQueryState / useParams / useSearchValue / useThreads / useMail /
 * focusedIndexAtom / useOptimisticActions / useLabels here – each of those re-renders every
 * mounted row on any URL change, click, or optimistic action. Pass what's needed as props.
 */
const Thread = memo(
  function Thread({
    message,
    onClick,
    isKeyboardFocused,
    index,
    isSelected: isMailSelected = false,
    isBulkSelected: isMailBulkSelected = false,
    actions,
    folderFlags,
    highlight,
    isDesktop,
    userLabels,
  }: ThreadRowProps) {
    const { isFolderSent, isFolderBin } = folderFlags;
    useMailTimezone();
    const rowQuery = useThreadRowData(message.id, message.summary);
    const rowData = rowQuery.data;
    const prefetchTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

    const { latestMessage, idToUse, cleanName } = useMemo(() => {
      const latestMessage = rowData?.latest;
      const idToUse = latestMessage?.threadId ?? latestMessage?.id;
      const cleanName = latestMessage?.sender?.name
        ? latestMessage.sender.name.trim().replace(/^['"]|['"]$/g, '')
        : '';

      return { latestMessage, idToUse, cleanName };
    }, [rowData?.latest]);

    const optimisticState = useOptimisticThreadState(idToUse ?? message.id);

    const { displayStarred, displayImportant, displayUnread, optimisticLabels } = useMemo(() => {
      const displayStarred =
        optimisticState.optimisticStarred !== null
          ? optimisticState.optimisticStarred
          : (rowData?.labels?.some((tag) => tag.id === 'STARRED') ?? false);

      const displayImportant =
        optimisticState.optimisticImportant !== null
          ? optimisticState.optimisticImportant
          : (rowData?.latest?.tags?.some((tag) => tag.name === 'IMPORTANT') ?? false);

      const displayUnread =
        optimisticState.optimisticRead !== null
          ? !optimisticState.optimisticRead
          : (rowData?.hasUnread ?? false);

      let labels: { id: string; name: string }[] = [];
      if (rowData?.labels) {
        labels = [...rowData.labels];
        const hasStarredLabel = labels.some((label) => label.name === 'STARRED');

        if (optimisticState.optimisticStarred !== null) {
          if (optimisticState.optimisticStarred && !hasStarredLabel) {
            labels.push({ id: 'starred-optimistic', name: 'STARRED' });
          } else if (!optimisticState.optimisticStarred && hasStarredLabel) {
            labels = labels.filter((label) => label.name !== 'STARRED');
          }
        }

        if (optimisticState.optimisticLabels) {
          labels = labels.filter(
            (label) => !optimisticState.optimisticLabels.removedLabelIds.includes(label.id),
          );

          optimisticState.optimisticLabels.addedLabelIds.forEach((labelId) => {
            if (!labels.some((label) => label.id === labelId)) {
              labels.push({ id: labelId, name: labelId });
            }
          });
        }
      }

      return { displayStarred, displayImportant, displayUnread, optimisticLabels: labels };
    }, [
      optimisticState.optimisticStarred,
      optimisticState.optimisticImportant,
      optimisticState.optimisticRead,
      optimisticState.optimisticLabels,
      rowData?.latest?.tags,
      rowData?.hasUnread,
      rowData?.labels,
    ]);

    const threadLabels = useMemo(() => {
      if (!userLabels?.length || !optimisticLabels.length) return EMPTY_LABELS;
      const ids = new Set(optimisticLabels.map((label) => label.id));
      const matched = userLabels.filter((label) => (label.id ? ids.has(label.id) : false));
      return matched.length ? matched : EMPTY_LABELS;
    }, [userLabels, optimisticLabels]);

    const handleToggleStar = useCallback(
      (e: React.MouseEvent) => {
        e.stopPropagation();
        if (!rowData || !idToUse) return;
        actions.toggleStar(idToUse, !displayStarred);
      },
      [rowData, idToUse, displayStarred, actions],
    );

    const handleToggleImportant = useCallback(
      (e: React.MouseEvent) => {
        e.stopPropagation();
        if (!rowData || !idToUse) return;
        actions.toggleImportant(idToUse, !displayImportant);
      },
      [rowData, idToUse, displayImportant, actions],
    );

    const moveThreadTo = useCallback(
      (destination: ThreadDestination) => {
        if (!idToUse) return;
        actions.moveTo(idToUse, destination);
      },
      [idToUse, actions],
    );

    const deleteForever = useCallback(() => {
      if (!idToUse) return;
      actions.deleteForever(idToUse);
    }, [idToUse, actions]);

    const clearPrefetchTimer = useCallback(() => {
      if (prefetchTimer.current) clearTimeout(prefetchTimer.current);
      prefetchTimer.current = null;
    }, []);
    useEffect(() => clearPrefetchTimer, [clearPrefetchTimer]);

    const handleMouseEnter = useCallback(() => {
      window.dispatchEvent(new CustomEvent('emailHover', { detail: { id: idToUse } }));
      if (!idToUse) return;
      clearPrefetchTimer();
      prefetchTimer.current = setTimeout(() => actions.prefetch(idToUse), PREFETCH_HOVER_DELAY_MS);
    }, [idToUse, actions, clearPrefetchTimer]);

    const handleMouseLeave = useCallback(() => {
      clearPrefetchTimer();
      window.dispatchEvent(new CustomEvent('emailHover', { detail: { id: null } }));
    }, [clearPrefetchTimer]);

    // Touch has no hover: start warming on press, ahead of the click.
    const handlePointerDown = useCallback(() => {
      if (idToUse) actions.prefetch(idToUse);
    }, [idToUse, actions]);

    const body = useMemo(() => {
      if (!latestMessage || !rowData) return null;

      const senderText = isFolderSent
        ? latestMessage.to.map((person) => person.name || person.email).join(', ')
        : cleanName || latestMessage.sender.email;
      const date = latestMessage.receivedOn
        ? listTime(latestMessage.receivedOn, getLocale())
        : null;

      const preview = mailPreview(latestMessage);
      return (
        <MailRowContent
          unread={displayUnread}
          selected={isMailSelected}
          email={latestMessage.sender.email}
          name={cleanName || latestMessage.sender.email}
          sender={highlightText(senderText, highlight)}
          subject={highlightText(
            latestMessage.subject || m['common.threadDisplay.noSubject'](),
            highlight,
          )}
          preview={preview.text ? highlightText(preview.text, highlight) : null}
          attached={preview.attached}
          time={latestMessage.receivedOn}
          date={date}
          hoverActions
          group={rowData.isGroupThread ? <Users strokeWidth={1.8} className="size-[17px]" /> : null}
          metadata={
            <>
              {rowData.totalReplies > 1 && (
                <span
                  className="text-muted-foreground shrink-0 text-sm tabular-nums"
                  title={m['common.mailList.replies']()}
                >
                  {rowData.totalReplies}
                </span>
              )}
              {rowData.hasDraft && (
                <FilePenLine
                  strokeWidth={1.8}
                  aria-label={m['common.mailList.draft']()}
                  className="size-3.5 shrink-0 text-(--mail-accent)"
                />
              )}
              {displayStarred && (
                <Star aria-hidden className="size-3.5 shrink-0 fill-(--mail-accent) text-(--mail-accent)" />
              )}
              {displayImportant && (
                <Flag aria-hidden className="size-3.5 shrink-0 fill-warning text-warning" />
              )}
            </>
          }
          labels={!isFolderSent && threadLabels.length > 0 ? <RenderLabels labels={threadLabels} /> : null}
          marker={
            <button
              type="button"
              aria-label={
                isMailBulkSelected
                  ? m['common.mailList.deselectEmail']()
                  : m['common.mailList.selectEmail']()
              }
              aria-pressed={isMailBulkSelected}
              className="group/tick flex h-9 w-[18px] shrink-0 items-center justify-center rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onClick={(event) => {
                event.stopPropagation();
                if (!idToUse) return;
                actions.toggleBulkSelected(idToUse);
              }}
            >
              <span
                className={cn(
                  'size-4 items-center justify-center rounded-[5px]',
                  isMailBulkSelected
                    ? 'flex bg-primary text-primary-foreground'
                    : 'hidden border-[1.5px] border-muted-foreground group-hover:flex group-focus-visible/tick:flex',
                )}
              >
                {isMailBulkSelected && <Check className="size-3" />}
              </span>
              {!isMailBulkSelected && displayUnread && !isFolderSent && (
                <span className="size-[7px] rounded-full bg-[var(--mail-accent)] group-hover:hidden group-focus-visible/tick:hidden" />
              )}
            </button>
          }
        />
      );
    }, [
      latestMessage,
      rowData,
      idToUse,
      isFolderSent,
      highlight,
      displayUnread,
      isMailSelected,
      isMailBulkSelected,
      displayStarred,
      displayImportant,
      threadLabels,
      cleanName,
      actions,
    ]);

    const loadState = getMailLoadState({ ...rowQuery, hasData: !!rowData });
    if (loadState === 'loading') return <ThreadRowSkeleton isDesktop={isDesktop} />;
    if (loadState !== 'ready') {
      return (
        <div
          className={cn(
            'flex flex-col justify-center overflow-hidden select-none',
            rowHeightClass(isDesktop),
          )}
        >
          <MailLoadError
            unavailable={loadState === 'unavailable'}
            onRetry={() => void rowQuery.refetch()}
          />
        </div>
      );
    }
    if (!latestMessage || optimisticState.shouldHide || !idToUse) return null;

    return (
      <div
        role="option"
        data-mail-row=""
        data-mail-row-id={message.id}
        aria-selected={isMailSelected}
        tabIndex={isKeyboardFocused ? 0 : -1}
        onKeyDown={(e) => {
          if ((e.key === 'Enter' || e.key === ' ') && onClick) {
            e.preventDefault();
            onClick(latestMessage);
          }
        }}
        className={cn(
          'flex flex-col justify-center outline-none select-none',
          rowHeightClass(isDesktop),
        )}
        onClick={onClick ? (e) => onClick(latestMessage, e) : undefined}
        onMouseEnter={handleMouseEnter}
        onMouseLeave={handleMouseLeave}
        onPointerDown={handlePointerDown}
      >
        <div
          data-thread-id={idToUse}
          className={cn(
            'group relative mx-2 flex h-full cursor-pointer items-center rounded-xl text-left transition-colors hover:bg-surface-hover',
            (isMailSelected || isMailBulkSelected) && 'bg-selected-row hover:bg-selected-row',
            // Keyboard focus is a soft tint only: no ring or stroke per row.
            isKeyboardFocused && !isMailSelected && 'bg-surface-hover',
          )}
        >
          <ThreadHoverActions
            index={index}
            displayStarred={displayStarred}
            displayImportant={displayImportant}
            isFolderBin={isFolderBin}
            onToggleStar={handleToggleStar}
            onToggleImportant={handleToggleImportant}
            onMove={moveThreadTo}
            onDeleteForever={deleteForever}
          />
          {body}
        </div>
      </div>
    );
  },
  (prev, next) =>
    prev.message === next.message &&
    prev.isKeyboardFocused === next.isKeyboardFocused &&
    prev.isSelected === next.isSelected &&
    prev.isBulkSelected === next.isBulkSelected &&
    prev.index === next.index &&
    prev.actions === next.actions &&
    prev.folderFlags === next.folderFlags &&
    prev.highlight === next.highlight &&
    prev.isDesktop === next.isDesktop &&
    prev.userLabels === next.userLabels &&
    Object.is(prev.onClick, next.onClick),
);

const EMPTY_LABELS: UserLabels = [];

const dayOf = (item?: ThreadListItem) =>
  item?.summary?.latest?.receivedOn ? dayLabel(item.summary.latest.receivedOn, getLocale()) : '';

const Draft = memo(function Draft({
  message,
  isDesktop,
  onRowClickHandled,
}: {
  message: ThreadListItem;
  isDesktop: boolean;
  /** Marks the list-level pointerdown as handled (scroll-click fallback). */
  onRowClickHandled?: () => void;
}) {
  useMailTimezone();
  // List rows carry THREAD ids; resolving the draft record requires
  // drafts.forThread first (thread id != draft id in this engine).
  // The list summary is the instant fallback (native3): local rows
  // synthesize latest.id = the draft id, server draft threads carry
  // the draft message as latest — drafts.get(id) resolves both, and
  // the row paints subject/recipient immediately
  // instead of "(no subject)" while the two queries settle.
  const summaryLatest = message.summary?.latest;
  const summaryDraftId =
    summaryLatest && (summaryLatest.isDraft === true || summaryLatest.id === message.id)
      ? summaryLatest.id
      : null;
  const trpc = useTRPC();
  const forThread = useQuery(
    trpc.drafts.forThread.queryOptions({ threadId: message.id }, { staleTime: 30_000 }),
  );
  const resolvedDraftId = forThread.data?.[0]?.draftId ?? summaryDraftId;
  const draftQuery = useDraft(resolvedDraftId) as UseQueryResult<ParsedDraft>;
  const draft = draftQuery.data;
  const openComposer = useOpenComposer();
  const handleMailClick = useCallback(() => {
    onRowClickHandled?.();
    if (resolvedDraftId) openComposer({ draftId: resolvedDraftId });
  }, [resolvedDraftId, openComposer, onRowClickHandled]);

  const displaySubject = draft?.subject ?? summaryLatest?.subject ?? '';
  const displayRecipient =
    draft?.to?.[0] ??
    (summaryLatest?.to?.[0] ? summaryLatest.to[0].name || summaryLatest.to[0].email : undefined);
  const displayDateMs = draft?.rawMessage?.internalDate
    ? Number(draft.rawMessage.internalDate)
    : summaryLatest?.receivedOn
      ? Date.parse(summaryLatest.receivedOn.split('.')[0] || summaryLatest.receivedOn)
      : NaN;

  // Settled-but-unresolvable: show an honest error row, not a skeleton
  // forever — unless the summary already identifies this draft.
  if (
    !summaryLatest &&
    (draftQuery.isError ||
      (forThread.isFetched && !resolvedDraftId) ||
      (resolvedDraftId && draftQuery.isFetched && !draft))
  ) {
    return (
      <div className={cn('mx-2 flex items-center justify-between gap-4 pr-3 pl-9 text-sm', rowHeightClass(isDesktop))}>
        <span className="text-muted-foreground">{m['common.mail.draftUnavailable']()}</span>
        <button
          type="button"
          className="underline underline-offset-2"
          onClick={() => {
            void forThread.refetch();
            void draftQuery.refetch();
          }}
        >
          {m['common.actions.retry']()}
        </button>
      </div>
    );
  }

  if (!draft && !summaryLatest) return <ThreadRowSkeleton isDesktop={isDesktop} />;

  const recipient = cleanNameDisplay(displayRecipient);
  const recipientEmail =
    summaryLatest?.to?.[0]?.email ?? displayRecipient?.match(/[^\s<>]+@[^\s<>]+/)?.[0] ?? '';
  const iso =
    Number.isFinite(displayDateMs) && displayDateMs > 0 ? new Date(displayDateMs).toISOString() : null;
  const name = recipient || m['common.mail.noRecipient']();
  return (
    <div
      className={cn('outline-none select-none', rowHeightClass(isDesktop))}
      role="option"
      aria-selected={false}
      tabIndex={-1}
      data-mail-row=""
      data-mail-row-id={message.id}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          handleMailClick();
        }
      }}
      onClick={handleMailClick}
    >
      <div className="mx-2 flex h-full cursor-pointer items-center rounded-xl text-left transition-colors hover:bg-surface-hover">
        <MailRowContent
          unread={false}
          email={recipientEmail}
          name={name}
          sender={name}
          subject={displaySubject || m['common.threadDisplay.noSubject']()}
          attached={!!draft?.attachments?.length}
          time={iso}
          date={iso ? listTime(iso, getLocale()) : null}
        />
      </div>
    </div>
  );
});

/**
 * Start loading the next page while at least a page (20) of unseen rows is still below the
 * viewport, so the next page is normally in before the user reaches the end. Because the
 * check also runs after each page lands, this keeps exactly one page buffered ahead.
 */
const LOAD_MORE_THRESHOLD = 20;
/** Trim settings for deep lists (see handleScrollEnd): ~20 threads per page. */
const TRIM_PAGES_ABOVE = 4;
const TRIM_PAGES_KEEP = 2;
const TRIM_WHEN_START_INDEX_BELOW = 10;

export const MailList = memo(
  function MailList() {
    const folder = useMailFolder();
    const { data: settingsData } = useSettings();
    const [openThreadId, setThreadId] = useQueryState('threadId');
    const [, setDraftId] = useQueryState('draftId');
    const [category, setCategory] = useQueryState('category');
    const [searchValue, setSearchValue] = useSearchValue();
    const [threadsQuery, items, , loadMore, trimPages] = useThreads();
    const { isLoading, isPending, isFetching, isFetchingNextPage, hasNextPage } = threadsQuery;
    // While the account context is unresolved the list query is
    // disabled (pending, not loading): show the spinner, never the
    // empty state, so a cold Drafts entry cannot flash "It's empty
    // here" before the first real fetch (native5 race).
    const downloading = useStillDownloading(folder);
    const showListLoading = isLoading || isPending || (downloading && items.length === 0 && !threadsQuery.isError);
    const loadedPages = threadsQuery.data?.pages.length ?? 0;
    const setThreadListFetching = useSetAtom(threadListFetchingAtom);
    // Appending a page doesn't change the rows already shown, so it must not disable the
    // context menu (the next page is now loaded ahead of the viewport almost continuously).
    const isRefreshingList = isLoading || (isFetching && !isFetchingNextPage);
    useEffect(() => {
      setThreadListFetching(isRefreshingList);
    }, [isRefreshingList, setThreadListFetching]);
    const prefetchThread = useThreadPrefetch();
    const { userLabels } = useLabels();
    const itemsRef = useRef(items);
    const parentRef = useRef<HTMLDivElement>(null);
    const vListRef = useRef<VListHandle>(null);

    useEffect(() => {
      itemsRef.current = items;
    }, [items]);

    const allCategories = useMailCategories();

    // Skip category filtering for drafts, spam, sent, archive, bin, snoozed, and starred pages
    const shouldFilter = !['draft', 'spam', 'sent', 'archive', 'bin', 'snoozed', 'starred'].includes(folder || '');

    // Set initial category search value only if not in special folders
    useEffect(() => {
      if (!shouldFilter) return;

      const selectedIds = parseCategoryIds(category);
      const initialValue = buildCategorySearchValue(
        selectedIds.length ? selectedIds : ['All Mail'],
        allCategories,
      );

      if (initialValue && searchValue.value === '') {
        setSearchValue({
          value: initialValue,
          highlight: '',
          folder: '',
        });
      }
    }, [allCategories, category, shouldFilter, searchValue.value, setSearchValue]);

    const handleNavigateToThread = useCallback(
      (threadId: string | null) => {
        markThreadOpenStart(threadId, 'keyboard');
        setThreadId(threadId);
        return;
      },
      [setThreadId],
    );

    const { focusedIndex, handleMouseEnter, keyboardActive } = useMailNavigation({
      items,
      containerRef: parentRef,
      onNavigate: handleNavigateToThread,
    });

    const isDesktop = useMediaQuery('(min-width: 768px)');

    const massSelect = useAtomValue(massSelectAtom);
    // Stuck-modifier guard (lib/mail-row-click.ts): resync physical
    // modifiers from every key event (a swallowed Cmd keyup in WKWebView
    // is corrected by the next key press), and latch scrolls so the
    // first click after scrolling drops stale event modifiers.
    const trackedModifiersRef = useRef<RowClickModifiers | null>(null);
    const staleAfterScrollRef = useRef(false);
    useEffect(() => {
      const resync = (event: KeyboardEvent) => {
        trackedModifiersRef.current = {
          metaKey: event.metaKey,
          ctrlKey: event.ctrlKey,
          shiftKey: event.shiftKey,
          altKey: event.altKey,
        };
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
          staleAfterScrollRef.current = false;
        }
      };
      const clear = () => {
        trackedModifiersRef.current = {
          metaKey: false,
          ctrlKey: false,
          shiftKey: false,
          altKey: false,
        };
      };
      window.addEventListener('keydown', resync);
      window.addEventListener('keyup', resync);
      window.addEventListener('blur', clear);
      return () => {
        window.removeEventListener('keydown', resync);
        window.removeEventListener('keyup', resync);
        window.removeEventListener('blur', clear);
      };
    }, []);
    // Floating sync banner visible? Its bottom padding (below) is inside the
    // scroll content, so appearing/disappearing never moves visible rows.
    const syncBannerVisible = useAtomValue(mailboxSyncBannerVisibleAtom);

    const [mailState, setMail] = useMail();

    const handleSelectMail = useCallback(
      (message: ParsedMessage, currentMode: Exclude<RowClickAction, 'open'>) => {
        const itemId = message.threadId ?? message.id;

        setMail((prevMail) => {
          const mail = prevMail;
          switch (currentMode) {
            case 'mass': {
              const newSelected = mail.bulkSelected.includes(itemId)
                ? mail.bulkSelected.filter((id) => id !== itemId)
                : [...mail.bulkSelected, itemId];
              return { ...mail, bulkSelected: newSelected };
            }
            case 'selectAllBelow': {
              const clickedIndex = itemsRef.current.findIndex((item) => item.id === itemId);

              if (clickedIndex !== -1) {
                const itemsBelow = itemsRef.current.slice(clickedIndex);
                const idsBelow = itemsBelow.map((item) => item.id);
                return { ...mail, bulkSelected: idsBelow };
              }
              return { ...mail, bulkSelected: [itemId] };
            }
            case 'range': {
              // Shift-click: select everything between the last selected thread
              // (the anchor) and the clicked one, keeping earlier selections.
              const items = itemsRef.current;
              const anchorId = mail.bulkSelected.at(-1) ?? openThreadId;
              const anchorIndex = anchorId ? items.findIndex((item) => item.id === anchorId) : -1;
              const clickedIndex = items.findIndex((item) => item.id === itemId);
              if (anchorIndex === -1 || clickedIndex === -1) {
                return { ...mail, bulkSelected: [itemId] };
              }
              const step = clickedIndex > anchorIndex ? -1 : 1;
              const rangeIds: string[] = [];
              // Walk from the clicked row back to the anchor so the anchor stays last.
              for (let i = clickedIndex; i !== anchorIndex + step; i += step) {
                rangeIds.push(items[i]!.id);
              }
              const inRange = new Set(rangeIds);
              return {
                ...mail,
                bulkSelected: [...mail.bulkSelected.filter((id) => !inRange.has(id)), ...rangeIds],
              };
            }
            default: {
              return { ...mail, bulkSelected: [itemId] };
            }
          }
        });
      },
      [openThreadId, setMail],
    );

    const [, setFocusedIndex] = useAtom(focusedIndexAtom);

    const optimisticActions = useOptimisticActions();
    const { optimisticMarkAsRead } = optimisticActions;
    // Modifiers come from the click event itself (see mail-row-click.ts):
    // a global key-state store can stick in WKWebView when a Cmd shortcut
    // swallows keyup, which turned every plain click into bulk-select.
    // Scroll-click fallback (native3): virtua can remount a row between
    // pointerdown and click, so the row's own onClick never fires and a
    // plain click silently no-ops. The list wrapper records the press
    // (row id + point); row handlers mark it handled, and the wrapper's
    // click handler replays any unhandled press that still lands on the
    // same row. See handleListClickFallback below.
    const pendingRowDownRef = useRef<null | {
      rowId: string;
      x: number;
      y: number;
      interactive: boolean;
    }>(null);
    const handledRowDownRef = useRef<typeof pendingRowDownRef.current>(null);
    const markRowClickHandled = useCallback(() => {
      handledRowDownRef.current = pendingRowDownRef.current;
    }, []);

    // Stable click handler (same ref pattern as rowActions below): the
    // previous deps included settingsData and openThreadId-via-handleSelectMail,
    // so the callback identity changed on every settings refetch and every
    // thread open, defeating Thread row memoization for all visible rows.
    // Latest values are read at click time through the ref instead.
    const mailClickStateRef = useRef({
      massSelect,
      optimisticMarkAsRead,
      handleSelectMail,
      handleMouseEnter,
      autoRead: settingsData?.settings?.autoRead ?? true,
    });
    useEffect(() => {
      mailClickStateRef.current = {
        massSelect,
        optimisticMarkAsRead,
        handleSelectMail,
        handleMouseEnter,
        autoRead: settingsData?.settings?.autoRead ?? true,
      };
    });

    const handleMailClick = useCallback(
      (message: ParsedMessage, event?: RowClickModifiers) => {
        const s = mailClickStateRef.current;
        markRowClickHandled();
        const action = resolveRowClickAction(event, s.massSelect, {
          tracked: trackedModifiersRef.current,
          staleAfterScroll: staleAfterScrollRef.current,
        });
        // First click after a scroll consumes the stale-modifier latch.
        staleAfterScrollRef.current = false;

        if (action !== 'open') {
          return s.handleSelectMail(message, action);
        }

        s.handleMouseEnter(message.id);

        const messageThreadId = message.threadId ?? message.id;
        markThreadOpenStart(messageThreadId, 'click');
        const clickedIndex = itemsRef.current.findIndex((item) => item.id === messageThreadId);
        setFocusedIndex(clickedIndex);
        if (message.unread && s.autoRead) s.optimisticMarkAsRead([messageThreadId], true);
        setThreadId(messageThreadId);
        setDraftId(null);
        // Don't clear activeReplyId - let ThreadDisplay handle Reply All auto-opening
      },
      [setFocusedIndex, setThreadId, setDraftId, markRowClickHandled],
    );

    const queryClient = useQueryClient();
    const trpc = useTRPC();
    const openComposer = useOpenComposer();

    const recordRowPointerDown = useCallback((event: React.PointerEvent) => {
      const target = event.target as Element | null;
      const rowEl = target?.closest?.('[data-mail-row-id]');
      const rowId = rowEl?.getAttribute('data-mail-row-id');
      pendingRowDownRef.current = rowId
        ? {
            rowId,
            x: event.clientX,
            y: event.clientY,
            interactive: !!target?.closest?.(
              'button, a, input, textarea, select, [role="menu"], [data-mail-avatar]',
            ),
          }
        : null;
    }, []);

    // Replay a press whose row click never fired (row remounted between
    // pointerdown and click). Only when the release still lands on the
    // pressed row (or the list container, the common-ancestor case) and
    // the press did not start on an interactive element.
    const handleListClickFallback = useCallback(
      (event: React.MouseEvent) => {
        const pending = pendingRowDownRef.current;
        pendingRowDownRef.current = null;
        if (!pending || pending.interactive) return;
        if (handledRowDownRef.current === pending) return;
        if (Math.hypot(event.clientX - pending.x, event.clientY - pending.y) > 6) return;
        const pointEl = document.elementFromPoint?.(event.clientX, event.clientY) as Element | null;
        const pointRowId = pointEl?.closest?.('[data-mail-row-id]')?.getAttribute('data-mail-row-id');
        if (pointRowId && pointRowId !== pending.rowId) return;
        const rowId = pointRowId ?? pending.rowId;
        if (folder === FOLDERS.DRAFT) {
          void (async () => {
            try {
              const resolved = await queryClient.fetchQuery(
                trpc.drafts.forThread.queryOptions({ threadId: rowId }, { staleTime: 0 }),
              );
              const draftId = resolved?.[0]?.draftId;
              if (draftId) openComposer({ draftId });
            } catch {
              // Row's own handler remains the path; nothing opened.
            }
          })();
          return;
        }
        const item = itemsRef.current.find((entry) => entry.id === rowId);
        if (item) handleMailClick(item as unknown as ParsedMessage, event);
      },
      [folder, handleMailClick, openComposer, queryClient, trpc],
    );

    const isFiltering = searchValue.value.trim().length > 0;

    useEffect(() => {
      if (isFiltering && !showListLoading) {
        setSearchValue({
          ...searchValue,
          isLoading: false,
        });
      }
    }, [showListLoading, isFiltering, setSearchValue]);

    const clearFilters = () => {
      setCategory(null);
      setSearchValue({
        value: '',
        highlight: '',
        folder: '',
      });
    };

    const filteredItems = useMemo(() => items.filter((item) => item.id), [items]);

    // Latest values for the stable row actions below (read at event time, not render time).
    const rowActionStateRef = useRef({
      optimisticActions,
      openThreadId,
      focusedIndex,
      folder,
      setMail,
      setThreadId,
      setFocusedIndex,
      prefetchThread,
    });
    useEffect(() => {
      rowActionStateRef.current = {
        optimisticActions,
        openThreadId,
        focusedIndex,
        folder,
        setMail,
        setThreadId,
        setFocusedIndex,
        prefetchThread,
      };
    });

    const confirmDeleteForever = useConfirmDeleteForever();
    const rowActions = useMemo<ThreadRowActions>(
      () => ({
        toggleStar: (id, starred) =>
          rowActionStateRef.current.optimisticActions.optimisticToggleStar([id], starred),
        toggleImportant: (id, important) =>
          rowActionStateRef.current.optimisticActions.optimisticToggleImportant([id], important),
        moveTo: (id, destination) => {
          const s = rowActionStateRef.current;
          const threads = itemsRef.current;
          // Only redirect when the MOVED row is the open thread: advance
          // to the thread that takes its place (next, else previous,
          // else close). Focus follows the same thread (audit R2 P1-7).
          const movedIndex = threads.findIndex((t) => t.id === id);
          if (s.openThreadId && s.openThreadId === id && movedIndex >= 0) {
            const next = threads[movedIndex + 1];
            const prev = movedIndex > 0 ? threads[movedIndex - 1] : undefined;
            const successor = next ?? prev;
            void s.setThreadId(successor?.id ?? null);
            s.setFocusedIndex(
              successor ? (next ? movedIndex : movedIndex - 1) : null,
            );
          }
          s.optimisticActions.optimisticMoveThreadsTo([id], s.folder ?? '', destination);
        },
        deleteForever: (id) => {
          void confirmDeleteForever(1).then((accepted) => {
            if (!accepted) return;
            const s = rowActionStateRef.current;
            const threads = itemsRef.current;
            const movedIndex = threads.findIndex((t) => t.id === id);
            if (s.openThreadId && s.openThreadId === id && movedIndex >= 0) {
              const next = threads[movedIndex + 1];
              const prev = movedIndex > 0 ? threads[movedIndex - 1] : undefined;
              const successor = next ?? prev;
              void s.setThreadId(successor?.id ?? null);
              s.setFocusedIndex(successor ? (next ? movedIndex : movedIndex - 1) : null);
            }
            s.optimisticActions.optimisticDeleteForever([id]);
          });
        },
        toggleBulkSelected: (id) =>
          rowActionStateRef.current.setMail((previous) => ({
            ...previous,
            bulkSelected: previous.bulkSelected.includes(id)
              ? previous.bulkSelected.filter((selectedId) => selectedId !== id)
              : [...previous.bulkSelected, id],
          })),
        prefetch: (id) => void rowActionStateRef.current.prefetchThread(id),
      }),
      [],
    );

    const bulkSelected = useMemo(() => new Set(mailState.bulkSelected), [mailState.bulkSelected]);
    const isDraftFolder = folder === FOLDERS.DRAFT;
    const highlight = searchValue.highlight;

    const folderFlags = useMemo<ThreadFolderFlags>(
      () => ({
        isFolderInbox: folder === FOLDERS.INBOX || !folder,
        isFolderSpam: folder === FOLDERS.SPAM,
        isFolderSent: folder === FOLDERS.SENT,
        isFolderBin: folder === FOLDERS.BIN,
      }),
      [folder],
    );

    // Keyboard focus is open intent too: warm the focused thread (deduped by
    // react-query while j/k moves fast) so Enter/j/k navigation paints from
    // cache like the hover path. Mouse-only focus changes don't warm.
    useEffect(() => {
      if (!keyboardActive || focusedIndex === null) return;
      const item = itemsRef.current[focusedIndex];
      if (item?.id) void prefetchThread(item.id);
    }, [focusedIndex, keyboardActive, prefetchThread]);

    // j/k and archive-advance move to a neighbour of the open thread; warm both so the next
    // open is a cache hit (rows no longer fetch full threads just by being on screen).
    useEffect(() => {
      if (!openThreadId) return;
      const index = itemsRef.current.findIndex((item) => item.id === openThreadId);
      if (index === -1) return;
      for (const neighbour of [itemsRef.current[index + 1], itemsRef.current[index - 1]]) {
        if (neighbour?.id) void prefetchThread(neighbour.id);
      }
    }, [openThreadId, prefetchThread, confirmDeleteForever]);

    /**
     * Load the next page when the viewport is near the end. Runs on scroll *and* whenever the
     * list or fetch state changes: a scroll that happened while a page or refresh was in flight
     * would otherwise be dropped, and a short page that doesn't fill the viewport never scrolls.
     */
    const maybeLoadMore = useCallback(() => {
      const vList = vListRef.current;
      if (!vList || !hasNextPage || isLoading || isFetching) return;
      const endIndex = vList.findEndIndex();
      if (filteredItems.length - 1 - endIndex < LOAD_MORE_THRESHOLD) void loadMore();
    }, [filteredItems.length, hasNextPage, isLoading, isFetching, loadMore]);

    useEffect(() => {
      maybeLoadMore();
      const frame = requestAnimationFrame(maybeLoadMore);
      return () => cancelAnimationFrame(frame);
    }, [maybeLoadMore]);

    // Back near the top of a deep list: drop far pages so refreshes don't refetch them all.
    const handleScrollEnd = useCallback(() => {
      const vList = vListRef.current;
      if (!vList || loadedPages <= TRIM_PAGES_ABOVE) return;
      if (vList.findStartIndex() < TRIM_WHEN_START_INDEX_BELOW) trimPages(TRIM_PAGES_KEEP);
    }, [loadedPages, trimPages]);

    const vListRenderer = useCallback(
      (index: number) => {
        const item = filteredItems[index];
        const day = dayOf(item);
        return item ? (
          <>
            {day && day !== dayOf(filteredItems[index - 1]) && (
              <div
                role="presentation"
                className={cn(
                  'text-muted-foreground flex h-8 items-center px-[18px] text-sm',
                  index > 0 && 'mt-3',
                )}
              >
                {day}
              </div>
            )}
            {isDraftFolder ? (
              <Draft key={item.id} message={item} isDesktop={isDesktop} onRowClickHandled={markRowClickHandled} />
            ) : (
              <Thread
                key={item.id}
                message={item}
                isKeyboardFocused={focusedIndex === index && keyboardActive}
                isSelected={!!openThreadId && item.id === openThreadId}
                isBulkSelected={bulkSelected.has(item.id)}
                index={index}
                onClick={handleMailClick}
                actions={rowActions}
                folderFlags={folderFlags}
                highlight={highlight}
                isDesktop={isDesktop}
                userLabels={userLabels}
              />
            )}
          </>
        ) : (
          <></>
        );
      },
      [
        isDraftFolder,
        filteredItems,
        focusedIndex,
        keyboardActive,
        openThreadId,
        bulkSelected,
        handleMailClick,
        rowActions,
        folderFlags,
        highlight,
        isDesktop,
        userLabels,
      ],
    );

    return (
      <div
        className={cn(
          // @container: rows query the LIST PANEL width (not viewport), so
          // the snippet appears only when the panel itself is wide —
          // in split view the panel is narrow even on a large screen.
          '@container hide-link-indicator flex h-full min-h-0 w-full flex-col',
        )}
      >
        <div ref={parentRef} className="flex min-h-0 w-full flex-1">
          <>
            {showListLoading ? (
              <div
                role="status"
                className="flex h-44 w-full items-center justify-center"
              >
                <span className="sr-only">{m['common.mailList.loading']()}</span>
                <div aria-hidden="true" className="w-full space-y-4 px-4 motion-safe:animate-pulse">
                  {[64, 45, 56].map(width => <div key={width} className="flex items-center gap-3">
                    <div className="size-8 rounded-full bg-muted" />
                    <div className="flex-1 space-y-2"><div className="h-2.5 w-24 rounded bg-muted" /><div className="h-2 rounded bg-muted" style={{width: width + '%'}} /></div>
                  </div>)}
                </div>
              </div>
            ) : threadsQuery.isError && items.length === 0 ? (
              <MailLoadError onRetry={() => void threadsQuery.refetch()} />
            ) : !items || items.length === 0 ? (
              <div className="flex w-full items-center justify-center">
                <div className="flex flex-col items-center justify-center gap-2 px-6 text-center">
                  <EmptyStateIcon width={200} height={200} />
                  <div className="mt-5">
                    <p className="text-lg">{m['common.mailList.emptyTitle']()}</p>
                    <p className="text-md text-muted-foreground dark:text-muted-foreground">
                      {category || searchValue.value.trim().length > 0 ? (
                        <>
                          {m['common.mailList.emptySearchPrefix']()}
                          <button className="underline" onClick={clearFilters}>
                            {m['common.mailList.clearFilters']()}
                          </button>
                        </>
                      ) : (
                        m['common.mailList.emptyDescription']()
                      )}
                    </p>
                  </div>
                </div>
              </div>
            ) : (
              <div
                className="flex min-h-0 flex-1 flex-col"
                id="mail-list-scroll"
                onPointerDown={recordRowPointerDown}
                onClick={handleListClickFallback}
              >
                <ThreadListContextMenu
                  isInbox={folderFlags.isFolderInbox}
                  isSpam={folderFlags.isFolderSpam}
                  isSent={folderFlags.isFolderSent}
                  isBin={folderFlags.isFolderBin}
                >
                  <VList
                    ref={vListRef}
                    role="listbox"
                    aria-label={m['common.mailList.threadsAriaLabel']()}
                    count={filteredItems.length}
                    // Rows are uniform and cheap to mount now; fewer offscreen rows per scroll.
                    overscan={3}
                    itemSize={rowHeight(settingsData?.settings.appearance?.density, isDesktop)}
                    // Bottom padding inside the scroll area only while the
                    // floating sync banner overlays the list bottom, so the
                    // last row (and the footer below the viewport) stays clear.
                    style={
                      syncBannerVisible
                        ? { paddingBottom: mailboxSyncBannerScrollPaddingPx(true) }
                        : undefined
                    }
                    className="scrollbar-none min-h-0 flex-1 overflow-x-hidden"
                    onScroll={() => {
                      staleAfterScrollRef.current = true;
                      maybeLoadMore();
                    }}
                    onScrollEnd={handleScrollEnd}
                  >
                    {vListRenderer}
                  </VList>
                </ThreadListContextMenu>
              </div>
            )}
          </>
        </div>
        <div className="w-full shrink-0 pt-2 text-center">
          {isFetching ? (
            <div role="status" className="text-center">
              <span className="sr-only">{m['common.mailList.loading']()}</span>
              <div
                aria-hidden="true"
                className="border-muted-foreground mx-auto h-4 w-4 animate-spin rounded-full border-2 border-t-transparent"
              />
            </div>
          ) : (
            <div className="h-2" />
          )}
        </div>
      </div>
    );
  },
  () => true,
);

// Helper function to clean name display
const cleanNameDisplay = (name?: string) => {
  if (!name) return '';
  const match = name.match(/^[^\p{L}\p{N}.]*(.*?)[^\p{L}\p{N}.]*$/u);
  return match ? match[1] : name;
};
