import { useTRPC } from '@/providers/query-provider';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { QueryClient } from '@tanstack/react-query';

/**
 * Invalidates everything an outbox retry/restore can change: the outbox
 * list itself, the sync banner's blocked/queued counts, drafts (a restore
 * creates one), and thread lists/counts (a retried send or move lands
 * there). Keyed exactly like the sync bridge's refreshes so focus
 * catch-up and push events keep the panel truthful.
 */
export function invalidateOutboxQueries(
  queryClient: QueryClient,
  trpc: ReturnType<typeof useTRPC>,
  accountId: string,
) {
  return Promise.all([
    queryClient.invalidateQueries({
      queryKey: trpc.outbox.list.queryKey({ accountId }),
    }),
    queryClient.invalidateQueries({ queryKey: trpc.mail.syncStatus.queryKey() }),
    queryClient.invalidateQueries({ queryKey: trpc.drafts.list.queryKey() }),
    queryClient.invalidateQueries({ queryKey: trpc.drafts.get.queryKey() }),
    queryClient.invalidateQueries({ queryKey: trpc.mail.listThreads.infiniteQueryKey() }),
    queryClient.invalidateQueries({ queryKey: trpc.mail.listUnifiedInbox.infiniteQueryKey() }),
    queryClient.invalidateQueries({ queryKey: trpc.mail.count.queryKey() }),
  ]);
}

/** Account-scoped outbox list. Disabled until an account is resolved. */
export function useOutbox(accountId: string | null | undefined) {
  const trpc = useTRPC();
  return useQuery(
    trpc.outbox.list.queryOptions(
      { accountId: accountId ?? '' },
      { enabled: Boolean(accountId), staleTime: 30_000 },
    ),
  );
}

/**
 * Retry one entry (send/move). Uncertain sends must be gated by the caller:
 * `acknowledgeUncertain` is set only from the panel's explicit resend
 * confirmation, and the backend refuses uncertain retries without it.
 * Queries invalidate on settle (success or error), so a refusal refreshes
 * the list to the entry's actual status.
 */
export function useOutboxRetry(accountId: string | null | undefined) {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  return useMutation({
    ...trpc.outbox.retry.mutationOptions(),
    onSettled: () => {
      if (accountId) void invalidateOutboxQueries(queryClient, trpc, accountId);
    },
  });
}

/**
 * Restore one failed send as a draft. The backend consumes the outbox
 * entry and returns the new draft id; the caller opens the existing
 * composer on exactly that draft (no duplicate is created here).
 */
export function useOutboxRestoreDraft(accountId: string | null | undefined) {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  return useMutation({
    ...trpc.outbox.restoreDraft.mutationOptions(),
    onSettled: () => {
      if (accountId) void invalidateOutboxQueries(queryClient, trpc, accountId);
    },
  });
}

/** Undo one held send (inside its undo window); returns the restored draft id. */
export function useOutboxUndoSend(accountId: string | null | undefined) {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  return useMutation({
    ...trpc.outbox.undoSend.mutationOptions(),
    onSettled: () => {
      if (accountId) void invalidateOutboxQueries(queryClient, trpc, accountId);
    },
  });
}

/** Ends the undo window of one held send now; the worker delivers it. */
export function useOutboxSendNow(accountId: string | null | undefined) {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  return useMutation({
    ...trpc.outbox.sendNow.mutationOptions(),
    onSettled: () => {
      if (accountId) void invalidateOutboxQueries(queryClient, trpc, accountId);
    },
  });
}

/** Counts (and resets) scheduled sends that went out after their time while OpenMayl was closed. */
export function useOutboxScheduledLate() {
  const trpc = useTRPC();
  return useMutation(trpc.outbox.takeScheduledLate.mutationOptions());
}
