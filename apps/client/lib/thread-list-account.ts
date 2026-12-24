/**
 * Account context for the thread-list query (native5 Drafts race).
 *
 * The list query used to fire on mount with no account gate and no
 * account in its key: on a cold route entry it could settle (or be
 * cached within its stale window) before the active connection
 * resolved, rendering "It's empty here" while drafts existed — the
 * sidebar account block, driven by the same `connections.getDefault`
 * query, was still pending at the same moment.
 *
 * The list now waits for the account context to settle and keys the
 * query by account: while `connections.getDefault` is pending the
 * query is disabled (the list shows its loading state via
 * `isPending`); once settled, the input carries the connection id
 * so an account switch can never replay another account's cached
 * list. A settled-but-absent account (no connection configured)
 * keeps the legacy empty-id key so mock/no-account flows still run.
 */
export function resolveThreadListAccount(context: {
  connectionId: string | null | undefined;
  /** `connections.getDefault` is still in flight. */
  isPending: boolean;
}): { enabled: boolean; accountId: string } {
  return {
    enabled: !context.isPending,
    accountId: context.connectionId ?? '',
  };
}

export function threadListInputWithAccount<
  T extends { folder?: string; q?: string; labelIds?: readonly string[] },
>(input: T, accountId: string): T & { connectionId: string } {
  return { ...input, connectionId: accountId };
}
