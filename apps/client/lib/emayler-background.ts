import { parseBackgroundStatus } from './auth-failure';

export const MAILBOXES_TOAST_ID = 'emayler-mailboxes';
/** Fired by the sign-in hook once it has shown the "connecting more" toast. */
export const MAILBOXES_WATCH_EVENT = 'emayler:watch';

type Deps = {
  status: () => Promise<unknown>;
  dismiss: (id: string) => void;
  failed: (addresses: string[]) => void;
  /** Background saves changed the account list. */
  changed: () => void;
};

/**
 * Reads what the background mailbox saves have finished and reports it. The
 * backend keeps results until they are read, so this is safe to run at any
 * time (on an event, on a timer, at startup) without losing a result to an
 * event that fired before anyone listened. Returns whether saves are still
 * running; the loading toast is dismissed only once they are not.
 */
export async function settleMailboxes(deps: Deps): Promise<boolean> {
  const { pending, results } = parseBackgroundStatus(await deps.status());
  for (const result of results) {
    if (result.failed.length) deps.failed(result.failed);
    deps.changed();
  }
  if (pending === 0) deps.dismiss(MAILBOXES_TOAST_ID);
  return pending > 0;
}
