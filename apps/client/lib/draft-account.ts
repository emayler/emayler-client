/**
 * Draft-to-account pinning for drafts restored by undo-send.
 *
 * Undo restores the draft under the account the message was sent from, which may no longer be
 * the active mailbox (the user can switch during the countdown). The draft procedures default
 * to the active account, so a restored draft is remembered here and every draft call for that
 * id carries its account explicitly (`drafts.get` / `create` / `delete` accept `accountId`).
 */
const draftAccounts = new Map<string, string>();

export function rememberDraftAccount(draftId: string, accountId: string | null | undefined): void {
  const id = draftId.trim();
  const account = accountId?.trim();
  if (id && account) draftAccounts.set(id, account);
}

export function draftAccountFor(draftId: string | null | undefined): string | undefined {
  return draftId ? draftAccounts.get(draftId) : undefined;
}

/** Spread into a draft procedure input: `{ accountId }` when pinned, else nothing. */
export function draftAccountInput(draftId: string | null | undefined): { accountId?: string } {
  const accountId = draftAccountFor(draftId);
  return accountId ? { accountId } : {};
}
