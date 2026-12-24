import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { useMailTimezone } from '@/lib/timezones';
import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import { anchorDrafts, modeForDraft, stripQuotedOriginal } from '@/lib/reply';
import { parseAsString, useQueryState, useQueryStates } from 'nuqs';
import { Sparkles, Trash2, X } from 'lucide-react';
import { useTRPC } from '@/providers/query-provider';
import { DRAFT_STALE_MS } from '@/hooks/use-drafts';
import { draftAccountInput } from '@/lib/draft-account';
import { cn, formatDate } from '@/lib/utils';
import type { ParsedMessage } from '@/types';
import { flushSync } from 'react-dom';
import { toast } from 'sonner';
import { removeDraftsFromThreadCache, type ThreadDraftCacheKeys } from '@/lib/draft-cache';
import { markDraftDiscarded, unmarkDraftDiscarded } from '@/lib/discarded-drafts';
import { invalidateDraftDeletedQueries } from '@/hooks/draft-invalidation';
import { m } from '@/paraglide/messages';

/**
 * The reply composer chunk (tiptap etc.). Shared with thread-display's `lazy()` so warming it
 * here means opening a draft doesn't wait on a chunk download.
 */
export const loadReplyComposer = () => import('./reply-composer');

const composerUrlState = {
  mode: parseAsString,
  activeReplyId: parseAsString,
  draftId: parseAsString,
};

/** How long a discarded draft stays recoverable before it is actually deleted. */
const UNDO_DISCARD_MS = 5000;

/**
 * Drafts the user discarded but that haven't been deleted yet. Module-level so the undo window
 * survives the card unmounting (switching threads) and the card stays hidden if it remounts.
 */
const pendingDiscards = new Set<string>();
const discardListeners = new Set<() => void>();
const emitDiscards = () => discardListeners.forEach((l) => l());
const subscribeDiscards = (listener: () => void) => {
  discardListeners.add(listener);
  return () => discardListeners.delete(listener);
};
const useIsPendingDiscard = (messageId: string) =>
  useSyncExternalStore(
    subscribeDiscards,
    () => pendingDiscards.has(messageId),
    () => false,
  );

const previewOf = (draft: ParsedMessage) => {
  const fromBody = () => {
    if (!draft.decodedBody || typeof DOMParser === 'undefined') return '';
    const html = stripQuotedOriginal(draft.decodedBody);
    return new DOMParser().parseFromString(html, 'text/html').body.textContent ?? '';
  };
  return (fromBody() || draft.title || '').replace(/\s+/g, ' ').trim();
};

const recipientLabelOf = (draft: ParsedMessage) => {
  const recipients = [...(draft.to ?? []), ...(draft.cc ?? [])].filter((r) => r.email);
  if (!recipients.length) return null;
  const first = recipients[0]!;
  const name = first.name?.trim() || first.email;
  return recipients.length > 1 ? `${name} +${recipients.length - 1}` : name;
};

/**
 * A saved draft shown in the thread timeline, under the message it replies to.
 * Clicking it opens the composer on exactly this draft; Discard deletes it (with undo).
 * Drafts written by the automatic drafting are shown as suggestions.
 */
export function ThreadDraftCard({
  draft,
  draftId,
  draftIdsLoading,
  anchorMessageId,
  threadId,
}: {
  draft: ParsedMessage;
  /** Provider draft id (resolved separately; thread messages only carry the message id). */
  draftId?: string;
  draftIdsLoading: boolean;
  anchorMessageId: string;
  threadId: string;
}) {
  useMailTimezone();
  const [{ mode }, setComposer] = useQueryStates(composerUrlState);
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const { mutateAsync: deleteDraft } = useMutation(trpc.drafts.delete.mutationOptions());
  const hidden = useIsPendingDiscard(draft.id);

  // Warm everything the composer waits on as soon as the user shows intent (hover, focus,
  // press), so the click usually finds the draft, aliases and code already loaded.
  const prefetch = useCallback(() => {
    void loadReplyComposer();
    if (!draftId) return;
    // No-op while the cached draft is fresh; refetches it after an autosave invalidated it.
    void queryClient.prefetchQuery(
      trpc.drafts.get.queryOptions({ id: draftId, ...draftAccountInput(draftId) }, { staleTime: DRAFT_STALE_MS }),
    );
    // The composer holds off (up to 1.5s) until aliases have been fetched at least once.
    const aliasesKey = trpc.mail.getEmailAliases.queryKey();
    const aliases = queryClient.getQueryState(aliasesKey);
    if (!aliases || (!aliases.dataUpdateCount && aliases.fetchStatus === 'idle')) {
      void queryClient.prefetchQuery({ ...trpc.mail.getEmailAliases.queryOptions(), staleTime: 0 });
    }
  }, [draftId, queryClient, trpc]);

  if (hidden) return null;

  const isSuggestion = !!draft.isEmaylSuggestion;
  const recipientLabel = recipientLabelOf(draft);
  const preview = previewOf(draft);
  const edited = draft.receivedOn ? formatDate(draft.receivedOn) : '';
  const canAct = !!draftId;
  const label = isSuggestion
    ? m['common.composer.suggestedReply']()
    : m['common.composer.draftLabel']();

  const handleOpen = () => {
    if (!draftId) {
      toast.error(
        draftIdsLoading
          ? m['common.toasts.stillLoadingDraft']()
          : m['common.toasts.couldNotOpenDraft'](),
      );
      return;
    }
    prefetch();
    // A composer that's already open keeps its own state, so unmount it first (that also saves
    // whatever was in it) and then open this draft in a fresh one. nuqs updates hook state
    // synchronously, so flushSync commits the unmount right away; both updates are coalesced
    // into a single URL write instead of two awaited round-trips.
    if (mode) {
      flushSync(() => void setComposer({ mode: null, activeReplyId: null, draftId: null }));
    }
    void setComposer({
      draftId,
      mode: modeForDraft(draft),
      activeReplyId: anchorMessageId,
    });
  };

  const handleDiscard = () => {
    if (!draftId) return;
    discardWithUndo({
      messageId: draft.id,
      draftId,
      threadId,
      isSuggestion,
      deleteDraft,
      queryClient,
      onDeleted: () => {
        const ids = [...new Set([draftId, draft.id])];
        return invalidateDraftDeletedQueries(queryClient, {
          // Same folder refresh a send does: without these the discarded
          // draft lingered in the Drafts list/badge until a folder switch.
          lists: trpc.mail.listThreads.infiniteQueryKey(),
          counts: trpc.mail.count.queryKey(),
          draftLists: trpc.drafts.list.queryKey(),
          draftDetails: trpc.drafts.get.queryKey(),
          // It no longer exists: drop its cached payload instead of refetching it.
          deleted: {
            ids,
            detailKey: (id) => trpc.drafts.get.queryKey({ id }),
            forThreadKey: (id) => trpc.drafts.forThread.queryKey({ threadId: id }),
          },
        }).then(() =>
          Promise.all([
            queryClient.invalidateQueries({ queryKey: trpc.mail.get.queryKey({ id: threadId }) }),
            queryClient.invalidateQueries({
              queryKey: trpc.drafts.forThread.queryKey({ threadId }),
            }),
          ]),
        );
      },
      threadKeys: {
        thread: trpc.mail.get.queryKey({ id: threadId }),
        forThread: trpc.drafts.forThread.queryKey({ threadId }),
      },
    });
  };

  return (
    <div
      data-thread-draft={draft.id}
      onPointerEnter={prefetch}
      onPointerDown={prefetch}
      onFocus={prefetch}
      className="bg-muted hover:bg-accent relative mt-3 mb-2 flex items-center gap-3 rounded-2xl py-3 pr-3 pl-4 transition-colors"
    >
      {/* The whole card opens the draft; the buttons sit above this layer. */}
      <button
        type="button"
        onClick={handleOpen}
        aria-label={[label, recipientLabel, preview].filter(Boolean).join(', ')}
        className="absolute inset-0 rounded-2xl"
      />
      <div className="pointer-events-none min-w-0 flex-1 text-[15px]">
        <p className="flex min-w-0 items-center gap-1.5">
          {isSuggestion && <Sparkles className="size-4 shrink-0" />}
          <span className="shrink-0 font-semibold">{label}</span>
          <span className="text-muted-foreground min-w-0 truncate">
            {[recipientLabel ?? m['common.mail.noRecipient'](), !isSuggestion && edited]
              .filter(Boolean)
              .join(' · ')}
          </span>
        </p>
        <p className={cn('text-muted-foreground mt-0.5', isSuggestion ? 'line-clamp-3' : 'truncate')}>
          {preview || m['common.composer.emptyDraft']()}
        </p>
      </div>
      <button
        type="button"
        disabled={!canAct}
        onClick={handleDiscard}
        aria-label={isSuggestion ? m['common.composer.dismiss']() : m['common.composer.discardDraft']()}
        title={isSuggestion ? m['common.composer.dismiss']() : m['common.composer.discardDraft']()}
        className="text-muted-foreground hover:text-foreground hover:bg-background relative flex size-9 shrink-0 items-center justify-center rounded-full disabled:opacity-40"
      >
        {isSuggestion ? <X className="size-[18px]" /> : <Trash2 className="size-[18px]" />}
      </button>
    </div>
  );
}

function discardWithUndo({
  messageId,
  draftId,
  isSuggestion,
  deleteDraft,
  queryClient,
  onDeleted,
  threadKeys,
}: {
  messageId: string;
  draftId: string;
  threadId: string;
  isSuggestion: boolean;
  deleteDraft: (input: { id: string; accountId?: string }) => Promise<unknown>;
  queryClient: QueryClient;
  /** Cache refresh after the delete succeeded. */
  onDeleted: () => Promise<unknown>;
  threadKeys: ThreadDraftCacheKeys;
}) {
  const ids = [...new Set([draftId, messageId])];
  // The card leaves the thread right away (and stays gone until the undo window ends).
  pendingDiscards.add(messageId);
  emitDiscards();

  const restore = () => {
    pendingDiscards.delete(messageId);
    emitDiscards();
  };

  const timer = setTimeout(async () => {
    // Nothing may fetch the draft from here on; the cached thread drops its card now.
    ids.forEach(markDraftDiscarded);
    removeDraftsFromThreadCache(queryClient, threadKeys, ids);
    try {
      await deleteDraft({ id: draftId, ...draftAccountInput(draftId) });
      await onDeleted();
    } catch (error) {
      console.error('Failed to delete draft', error);
      // The draft was not deleted: it is still there, so show its card again.
      ids.forEach(unmarkDraftDiscarded);
      void queryClient.invalidateQueries({ queryKey: threadKeys.thread });
      void queryClient.invalidateQueries({ queryKey: threadKeys.forThread });
      toast.error(m['common.toasts.failedToDiscardDraft']());
      restore();
      return;
    }
    // Keep it hidden until the refetched thread no longer has it, then forget it.
    restore();
  }, UNDO_DISCARD_MS);

  toast(
    isSuggestion
      ? m['common.toasts.suggestionDismissed']()
      : m['common.toasts.draftDiscarded'](),
    {
    duration: UNDO_DISCARD_MS,
    action: {
      label: m['common.toasts.undo'](),
      onClick: () => {
        clearTimeout(timer);
        restore();
      },
    },
  });
}

/**
 * Drafts of a thread, anchored to the messages they reply to, plus their provider draft ids.
 * While a composer is open, the draft it's editing is hidden (it's already on screen).
 */
export function useThreadDraftTimeline(
  threadId: string | null,
  messages: ParsedMessage[] | undefined,
  drafts: ParsedMessage[],
) {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const [mode] = useQueryState('mode');
  const [urlDraftId] = useQueryState('draftId');
  const draftKey = drafts.map((d) => d.id).join(',');

  const idsQuery = useQuery(
    trpc.drafts.forThread.queryOptions(
      { threadId: threadId ?? '' },
      { enabled: !!threadId && drafts.length > 0, staleTime: 30_000 },
    ),
  );

  // A draft appeared or disappeared (autosave, send, other client): refresh the id map.
  const lastDraftKey = useRef<string | null>(null);
  useEffect(() => {
    const previous = lastDraftKey.current;
    lastDraftKey.current = `${threadId}:${draftKey}`;
    // Skip the first render for this thread: the query is already fetching.
    if (!threadId || !draftKey || previous === null || !previous.startsWith(`${threadId}:`)) {
      return;
    }
    if (previous === lastDraftKey.current) return;
    void queryClient.invalidateQueries({ queryKey: trpc.drafts.forThread.queryKey({ threadId }) });
  }, [draftKey, threadId, queryClient, trpc]);

  const draftIds = useMemo(
    () => new Map((idsQuery.data ?? []).map((d) => [d.messageId, d.draftId] as const)),
    [idsQuery.data],
  );

  const draftsByAnchor = useMemo(() => {
    const visible = drafts.filter((d) => {
      if (!mode) return true;
      const id = draftIds.get(d.id);
      // Hide the one being edited, and anything we can't identify yet (most likely the
      // composer's own fresh autosave).
      return !!id && id !== urlDraftId;
    });
    return anchorDrafts(messages ?? [], visible);
  }, [drafts, messages, mode, draftIds, urlDraftId]);

  return { draftsByAnchor, draftIds, draftIdsLoading: idsQuery.isLoading };
}
