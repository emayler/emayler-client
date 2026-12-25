import { addOptimisticActionAtom, removeOptimisticActionAtom } from '@/store/optimistic-updates';
import { formatDateTime } from '@/lib/utils';
import { optimisticActionsManager, type PendingAction } from '@/lib/optimistic-actions-manager';
import { useMutation, useQueryClient } from '@tanstack/react-query';

import { backgroundQueueAtom } from '@/store/backgroundQueue';
import type { ThreadDestination } from '@/lib/thread-actions';
import { useTRPC } from '@/providers/query-provider';
import { useMail } from '@/components/mail/use-mail';
import { moveThreadsTo } from '@/lib/thread-actions';
import {
  patchThreadSummaries,
  removeThreadsFromPages,
  withImportant,
  withLabel,
  withRead,
  withStarred,
  type ThreadListInfiniteData,
} from '@/lib/thread-cache-patch';
import { m } from '@/paraglide/messages';
import { invalidateDraftDeletedQueries } from '@/hooks/draft-invalidation';
import { markDraftDiscarded } from '@/lib/discarded-drafts';
import { useQueryState } from 'nuqs';
import { useCallback } from 'react';
import { useAtom } from 'jotai';
import { toast } from 'sonner';

enum ActionType {
  MOVE = 'MOVE',
  STAR = 'STAR',
  READ = 'READ',
  LABEL = 'LABEL',
  IMPORTANT = 'IMPORTANT',
  SNOOZE = 'SNOOZE',
  UNSNOOZE = 'UNSNOOZE',
}

export function useOptimisticActions() {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const [, setBackgroundQueue] = useAtom(backgroundQueueAtom);
  const [, addOptimisticAction] = useAtom(addOptimisticActionAtom);
  const [, removeOptimisticAction] = useAtom(removeOptimisticActionAtom);
  const [threadId, setThreadId] = useQueryState('threadId');
  const [, setActiveReplyId] = useQueryState('activeReplyId');
  const [, setMail] = useMail();

  // Bulk actions must reset the selection header immediately (the header
  // reads bulkSelected while the deferred/undo action executes seconds later).
  const clearBulkSelectionFor = useCallback(
    (threadIds: string[]) => {
      setMail((prev) =>
        prev.bulkSelected.length > 0 && threadIds.some((id) => prev.bulkSelected.includes(id))
          ? { ...prev, bulkSelected: [] }
          : prev,
      );
    },
    [setMail],
  );
  const { mutateAsync: markAsRead } = useMutation(trpc.mail.markAsRead.mutationOptions());
  const { mutateAsync: markAsUnread } = useMutation(trpc.mail.markAsUnread.mutationOptions());

  const { mutateAsync: toggleStar } = useMutation(trpc.mail.toggleStar.mutationOptions());
  const { mutateAsync: toggleImportant } = useMutation(trpc.mail.toggleImportant.mutationOptions());

  const { mutateAsync: bulkDeleteThread } = useMutation(trpc.mail.bulkDelete.mutationOptions());
  const { mutateAsync: deleteDraftRows } = useMutation(trpc.drafts.deleteRows.mutationOptions());
  const { mutateAsync: deleteForever } = useMutation(trpc.mail.deletePermanent.mutationOptions());
  const { mutateAsync: snoozeThreads } = useMutation(trpc.mail.snoozeThreads.mutationOptions());
  const { mutateAsync: unsnoozeThreads } = useMutation(trpc.mail.unsnoozeThreads.mutationOptions());
  const { mutateAsync: modifyLabels } = useMutation(trpc.mail.modifyLabels.mutationOptions());

  const generatePendingActionId = () =>
    `pending_${Date.now()}_${Math.random().toString(36).substring(2, 9)}`;

  const refreshData = useCallback(
    async (includeLabels = true) => {
      return await Promise.all([
        queryClient.refetchQueries({ queryKey: trpc.mail.count.queryKey() }),
        ...(includeLabels
          ? [queryClient.refetchQueries({ queryKey: trpc.labels.list.queryKey() })]
          : []),
      ]);
    },
    [queryClient, trpc],
  );

  function createPendingAction({
    type,
    threadIds,
    params,
    optimisticId,
    execute,
    undo,
    toastMessage,
  }: {
    type: keyof typeof ActionType;
    threadIds: string[];
    params: PendingAction['params'];
    optimisticId: string;
    execute: () => Promise<void>;
    undo: () => void;
    toastMessage: string;
    folders?: string[];
  }) {
    const pendingActionId = generatePendingActionId();
    optimisticActionsManager.lastActionId = pendingActionId;

    if (!optimisticActionsManager.pendingActionsByType.has(type)) {
      optimisticActionsManager.pendingActionsByType.set(type, new Set());
    }
    optimisticActionsManager.pendingActionsByType.get(type)?.add(pendingActionId);

    const pendingAction = {
      id: pendingActionId,
      type,
      threadIds,
      params,
      optimisticId,
      execute,
      undo,
    };

    optimisticActionsManager.pendingActions.set(pendingActionId, pendingAction as PendingAction);

    const itemCount = threadIds.length;
    const bulkActionMessage = itemCount > 1 ? `${toastMessage} (${itemCount} items)` : toastMessage;

    let started = false;
    async function doAction() {
      if (started || !optimisticActionsManager.pendingActions.has(pendingActionId)) return;
      started = true;
      try {
        await execute();

        // Apply the settled change to cached folder lists directly instead
        // of invalidating the infinite list query (which refetched every
        // loaded page sequentially after each action). Patch first, then
        // drop the optimistic overlay, so rows never fall back to a stale
        // summary in between. Per-thread detail still invalidates below so
        // an open thread refetches its tags/labels from the server.
        const listKey = trpc.mail.listThreads.infiniteQueryKey();
        const idSet = new Set(threadIds);
        const action = pendingAction as PendingAction;
        switch (action.type) {
          case 'MOVE':
          case 'SNOOZE':
          case 'UNSNOOZE':
            queryClient.setQueriesData({ queryKey: listKey }, (data) =>
              removeThreadsFromPages(data as ThreadListInfiniteData | undefined, idSet),
            );
            // The folder it went to may be open or cached without it.
            void queryClient.invalidateQueries({
              queryKey: trpc.mail.listThreads.infiniteQueryKey({
                folder:
                  action.type === 'MOVE'
                    ? (action.params.destination ?? undefined)
                    : action.type === 'SNOOZE'
                      ? 'snoozed'
                      : 'inbox',
              }),
            });
            break;
          case 'STAR':
            queryClient.setQueriesData({ queryKey: listKey }, (data) =>
              patchThreadSummaries(data as ThreadListInfiniteData | undefined, idSet, (s) => withStarred(s, action.params.starred)),
            );
            break;
          case 'READ':
            queryClient.setQueriesData({ queryKey: listKey }, (data) =>
              patchThreadSummaries(data as ThreadListInfiniteData | undefined, idSet, (s) => withRead(s, action.params.read)),
            );
            break;
          case 'IMPORTANT':
            queryClient.setQueriesData({ queryKey: listKey }, (data) =>
              patchThreadSummaries(data as ThreadListInfiniteData | undefined, idSet, (s) => withImportant(s, action.params.important)),
            );
            break;
          case 'LABEL':
            queryClient.setQueriesData({ queryKey: listKey }, (data) =>
              patchThreadSummaries(data as ThreadListInfiniteData | undefined, idSet, (s) =>
                withLabel(s, action.params.labelId, action.params.add),
              ),
            );
            break;
        }
        await Promise.all([
          ...threadIds.map((id) =>
            queryClient.invalidateQueries({ queryKey: trpc.mail.get.queryKey({ id }) }),
          ),
          queryClient.invalidateQueries({
            queryKey: trpc.mail.listUnifiedInbox.infiniteQueryKey(),
          }),
        ]);
        const settled = optimisticActionsManager.settleAction(pendingActionId);
        removeOptimisticAction(optimisticId);
        if (settled?.typeDrained) {
          // Counts still refetch (folder badges); the label list only
          // changes for LABEL actions, so only those refetch it.
          await refreshData(type === ActionType.LABEL);
        }
      } catch (error) {
        console.error('Action failed:', error);
        removeOptimisticAction(optimisticId);
        optimisticActionsManager.settleAction(pendingActionId);
        toast.error(m['common.toasts.actionFailed']());
      }
    }

    if (toastMessage.trim().length) {
      // Pin the toast id to the pending action (native3): Cmd+Z undo
      // dismisses via toastId, which was never stored, so the
      // "Archived [Undo]" toast lingered after the restore.
      const toastId = toast(bulkActionMessage, {
        id: pendingActionId,
        onAutoClose: () => {
          doAction();
        },
        onDismiss: () => {
          doAction();
        },
        action: {
          label: m['common.composer.undo'](),
          onClick: () => {
            undo();
            optimisticActionsManager.settleAction(pendingActionId);
          },
        },
        duration: 5000,
      });
      (pendingAction as PendingAction).toastId = toastId;
    } else {
      doAction();
    }

    return pendingActionId;
  }

  const optimisticMarkAsRead = useCallback(
    (threadIds: string[], silent = false) => {
      if (!threadIds.length) return;

      clearBulkSelectionFor(threadIds);

      const optimisticId = addOptimisticAction({
        type: 'READ',
        threadIds,
        read: true,
      });

      createPendingAction({
        type: 'READ',
        threadIds,
        params: { read: true },
        optimisticId,
        execute: async () => {
          await markAsRead({ ids: threadIds });
        },
        undo: () => {
          removeOptimisticAction(optimisticId);
        },
        toastMessage: silent ? '' : 'Marked as read',
      });
    },
    [queryClient, addOptimisticAction, removeOptimisticAction, markAsRead, clearBulkSelectionFor],
  );

  function optimisticMarkAsUnread(threadIds: string[]) {
    if (!threadIds.length) return;

    clearBulkSelectionFor(threadIds);

    const optimisticId = addOptimisticAction({
      type: 'READ',
      threadIds,
      read: false,
    });

    createPendingAction({
      type: 'READ',
      threadIds,
      params: { read: false },
      optimisticId,
      execute: async () => {
        await markAsUnread({ ids: threadIds });
      },
      undo: () => {
        removeOptimisticAction(optimisticId);
      },
      toastMessage: 'Marked as unread',
    });
  }

  const optimisticToggleStar = useCallback(
    (threadIds: string[], starred: boolean) => {
      if (!threadIds.length) return;

      clearBulkSelectionFor(threadIds);

      const optimisticId = addOptimisticAction({
        type: 'STAR',
        threadIds,
        starred,
      });

      createPendingAction({
        type: 'STAR',
        threadIds,
        params: { starred },
        optimisticId,
        execute: async () => {
          await toggleStar({ ids: threadIds, starred });
        },
        undo: () => {
          removeOptimisticAction(optimisticId);
        },
        toastMessage: starred
          ? m['common.actions.addedToFavorites']()
          : m['common.actions.removedFromFavorites'](),
      });
    },
    [queryClient, addOptimisticAction, removeOptimisticAction, toggleStar, clearBulkSelectionFor],
  );

  function optimisticMoveThreadsTo(
    threadIds: string[],
    currentFolder: string,
    destination: ThreadDestination,
  ) {
    if (!threadIds.length || !destination) return;

    clearBulkSelectionFor(threadIds);

    // setFocusedIndex(null);

    const optimisticId = addOptimisticAction({
      type: 'MOVE',
      threadIds,
      destination,
    });

    threadIds.forEach((id) => {
      setBackgroundQueue({ type: 'add', threadId: `thread:${id}` });
    });

    if (threadId && threadIds.includes(threadId)) {
      setThreadId(null);
      setActiveReplyId(null);
    }
    const successMessage =
      destination === 'inbox'
        ? m['common.actions.movedToInbox']()
        : destination === 'spam'
          ? m['common.actions.movedToSpam']()
          : destination === 'bin'
            ? m['common.actions.movedToBin']()
            : m['common.actions.archived']();

    createPendingAction({
      type: 'MOVE',
      threadIds,
      params: { currentFolder, destination },
      optimisticId,
      execute: async () => {
        await moveThreadsTo({
          threadIds,
          currentFolder,
          destination,
        });

        threadIds.forEach((id) => {
          setBackgroundQueue({ type: 'delete', threadId: `thread:${id}` });
        });
      },
      undo: () => {
        removeOptimisticAction(optimisticId);
        threadIds.forEach((id) => {
          setBackgroundQueue({ type: 'delete', threadId: `thread:${id}` });
        });
      },
      toastMessage: successMessage,
      folders: [currentFolder, destination],
    });
  }

  // Drafts folder rows are drafts, not conversations: deleting one discards its drafts (every
  // local and synced copy) and leaves the message it replies to alone. `mail.bulkDelete` would
  // move the whole thread to the bin and keep the draft.
  function optimisticDiscardDraftRows(rowIds: string[]) {
    if (!rowIds.length) return;
    clearBulkSelectionFor(rowIds);
    const optimisticId = addOptimisticAction({
      type: 'MOVE',
      threadIds: rowIds,
      destination: 'bin',
    });
    rowIds.forEach((id) => setBackgroundQueue({ type: 'add', threadId: `thread:${id}` }));
    if (threadId && rowIds.includes(threadId)) {
      setThreadId(null);
      setActiveReplyId(null);
    }
    const done = () =>
      rowIds.forEach((id) => setBackgroundQueue({ type: 'delete', threadId: `thread:${id}` }));
    createPendingAction({
      type: 'MOVE',
      threadIds: rowIds,
      params: { currentFolder: 'draft', destination: 'bin' },
      optimisticId,
      execute: async () => {
        let discardedIds: string[] = [];
        try {
          const result = await deleteDraftRows({ ids: rowIds });
          // The undo window is over and the drafts are gone: nothing may fetch them again.
          discardedIds = [...new Set([...rowIds, ...result.ids])];
          discardedIds.forEach(markDraftDiscarded);
        } finally {
          done();
        }
        await invalidateDraftDeletedQueries(queryClient, {
          lists: trpc.mail.listThreads.infiniteQueryKey(),
          counts: trpc.mail.count.queryKey(),
          draftLists: trpc.drafts.list.queryKey(),
          draftDetails: trpc.drafts.get.queryKey(),
          deleted: {
            ids: discardedIds,
            detailKey: (id) => trpc.drafts.get.queryKey({ id }),
            forThreadKey: (id) => trpc.drafts.forThread.queryKey({ threadId: id }),
          },
        });
        await Promise.all(
          rowIds.map((id) =>
            queryClient.invalidateQueries({
              queryKey: trpc.drafts.forThread.queryKey({ threadId: id }),
            }),
          ),
        );
      },
      undo: () => {
        removeOptimisticAction(optimisticId);
        done();
      },
      toastMessage: m['common.toasts.draftDiscarded'](),
    });
  }

  function optimisticDeleteThreads(threadIds: string[], currentFolder: string) {
    if (!threadIds.length) return;
    if (currentFolder === 'draft') {
      optimisticDiscardDraftRows(threadIds);
      return;
    }

    clearBulkSelectionFor(threadIds);

    // setFocusedIndex(null);

    const optimisticId = addOptimisticAction({
      type: 'MOVE',
      threadIds,
      destination: 'bin',
    });

    threadIds.forEach((id) => {
      setBackgroundQueue({ type: 'add', threadId: `thread:${id}` });
    });

    if (threadId && threadIds.includes(threadId)) {
      setThreadId(null);
      setActiveReplyId(null);
    }
    createPendingAction({
      type: 'MOVE',
      threadIds,
      params: { currentFolder, destination: 'bin' },
      optimisticId,
      execute: async () => {
        await bulkDeleteThread({ ids: threadIds });

        threadIds.forEach((id) => {
          setBackgroundQueue({ type: 'delete', threadId: `thread:${id}` });
        });
      },
      undo: () => {
        removeOptimisticAction(optimisticId);

        threadIds.forEach((id) => {
          setBackgroundQueue({ type: 'delete', threadId: `thread:${id}` });
        });
      },
      toastMessage: m['common.actions.movedToBin'](),
    });
  }

  const optimisticToggleImportant = useCallback(
    (threadIds: string[], isImportant: boolean) => {
      if (!threadIds.length) return;

      clearBulkSelectionFor(threadIds);

      const optimisticId = addOptimisticAction({
        type: 'IMPORTANT',
        threadIds,
        important: isImportant,
      });

      createPendingAction({
        type: 'IMPORTANT',
        threadIds,
        params: { important: isImportant },
        optimisticId,
        execute: async () => {
          await toggleImportant({ ids: threadIds, important: isImportant });
        },
        undo: () => {
          removeOptimisticAction(optimisticId);
        },
        toastMessage: isImportant ? 'Marked as important' : 'Unmarked as important',
      });
    },
    [queryClient, addOptimisticAction, removeOptimisticAction, toggleImportant, clearBulkSelectionFor],
  );

  function optimisticToggleLabel(threadIds: string[], labelId: string, add: boolean) {
    if (!threadIds.length || !labelId) return;

    clearBulkSelectionFor(threadIds);

    const optimisticId = addOptimisticAction({
      type: 'LABEL',
      threadIds,
      labelIds: [labelId],
      add,
    });

    createPendingAction({
      type: 'LABEL',
      threadIds,
      params: { labelId, add },
      optimisticId,
      execute: async () => {
        await modifyLabels({
          threadId: threadIds,
          addLabels: add ? [labelId] : [],
          removeLabels: add ? [] : [labelId],
        });
      },
      undo: () => {
        removeOptimisticAction(optimisticId);
      },
      toastMessage: add
        ? `Label added${threadIds.length > 1 ? ` to ${threadIds.length} threads` : ''}`
        : `Label removed${threadIds.length > 1 ? ` from ${threadIds.length} threads` : ''}`,
    });
  }

  function optimisticSnooze(threadIds: string[], currentFolder: string, wakeAt: Date) {
    if (!threadIds.length) return;

    clearBulkSelectionFor(threadIds);

    const optimisticId = addOptimisticAction({
      type: 'SNOOZE',
      threadIds,
      wakeAt: wakeAt.toISOString(),
    });

    createPendingAction({
      type: 'SNOOZE',
      threadIds,
      params: { currentFolder, wakeAt: wakeAt.toISOString() },
      optimisticId,
      execute: async () => {
        await snoozeThreads({ ids: threadIds, wakeAt: wakeAt.toISOString() });
      },
      undo: () => {
        removeOptimisticAction(optimisticId);
      },
      toastMessage: `Snoozed until ${formatDateTime(wakeAt)}`,
      folders: [currentFolder, 'snoozed'],
    });
  }

  function optimisticUnsnooze(threadIds: string[], currentFolder: string) {
    const [first, ...rest] = threadIds;
    if (!first) return;

    const optimisticId = addOptimisticAction({
      type: 'UNSNOOZE',
      threadIds,
    });

    createPendingAction({
      type: 'UNSNOOZE',
      threadIds,
      params: { currentFolder },
      optimisticId,
      execute: async () => {
        await unsnoozeThreads({ ids: [first, ...rest] });
      },
      undo: () => {
        removeOptimisticAction(optimisticId);
      },
      toastMessage: 'Moved to Inbox',
      folders: [currentFolder, 'inbox'],
    });
  }

  function optimisticDeleteForever(threadIds: string[]) {
    if (!threadIds.length) return;

    clearBulkSelectionFor(threadIds);

    const optimisticId = addOptimisticAction({
      type: 'MOVE',
      threadIds,
      destination: 'bin',
    });

    threadIds.forEach((id) => {
      setBackgroundQueue({ type: 'add', threadId: `thread:${id}` });
    });

    if (threadId && threadIds.includes(threadId)) {
      setThreadId(null);
      setActiveReplyId(null);
    }

    createPendingAction({
      type: 'MOVE',
      threadIds,
      params: { currentFolder: 'bin', destination: 'bin' },
      optimisticId,
      execute: async () => {
        await deleteForever({ ids: threadIds });

        threadIds.forEach((id) => {
          setBackgroundQueue({ type: 'delete', threadId: `thread:${id}` });
        });
        toast.success(
          threadIds.length === 1
            ? m['common.toasts.deletedForever']()
            : m['common.toasts.deletedForeverMany']({ count: threadIds.length }),
        );
      },
      undo: () => {
        removeOptimisticAction(optimisticId);
        threadIds.forEach((id) => {
          setBackgroundQueue({ type: 'delete', threadId: `thread:${id}` });
        });
      },
      toastMessage: '',
    });
  }

  function undoLastAction() {
    if (!optimisticActionsManager.lastActionId) return;

    const lastAction = optimisticActionsManager.pendingActions.get(
      optimisticActionsManager.lastActionId,
    );
    if (!lastAction) return;

    lastAction.undo();

    optimisticActionsManager.pendingActions.delete(optimisticActionsManager.lastActionId);
    optimisticActionsManager.pendingActionsByType
      .get(lastAction.type)
      ?.delete(optimisticActionsManager.lastActionId);

    if (lastAction.toastId) {
      toast.dismiss(lastAction.toastId);
    }

    optimisticActionsManager.lastActionId = null;
  }

  return {
    optimisticMarkAsRead,
    optimisticMarkAsUnread,
    optimisticToggleStar,
    optimisticMoveThreadsTo,
    optimisticDeleteThreads,
    optimisticDeleteForever,
    optimisticToggleImportant,
    optimisticToggleLabel,
    optimisticSnooze,
    optimisticUnsnooze,
    undoLastAction,
  };
}
