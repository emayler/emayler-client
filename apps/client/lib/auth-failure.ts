/**
 * Sign-in failures reach the UI as repeated `account:status` events: the sync
 * pass, the IDLE loop and the outbox each report `authFailed` for the same
 * dead credential. The user needs one message per account per failure
 * episode, so the tracker remembers who was already told and forgets an
 * account once it reports `active` again.
 */
export function createAuthFailureTracker() {
  const notified = new Set<string>();
  return {
    /** True only for the first `authFailed` of an episode. */
    shouldNotify(accountId: string, status: string): boolean {
      if (status === 'active') {
        notified.delete(accountId);
        return false;
      }
      if (status !== 'authFailed' || !accountId || notified.has(accountId)) return false;
      notified.add(accountId);
      return true;
    },
    /** The user was told by another route (for example the login result). */
    markNotified(accountId: string) {
      if (accountId) notified.add(accountId);
    },
    /** A reconnect started a new episode. */
    reset(accountId: string) {
      notified.delete(accountId);
    },
  };
}

export const authFailureTracker = createAuthFailureTracker();

export type DisconnectedMailbox = { address: string; accountId: string };
export type EmaylerLoginOutcome = {
  id: string;
  disconnected: DisconnectedMailbox[];
  /** Mailboxes still being connected in the background after the inbox opened. */
  pending: string[];
};

/** Reads the `emayler_login` result; tolerates the older bare account id. */
export function parseLoginOutcome(raw: unknown): EmaylerLoginOutcome {
  if (typeof raw === 'string') return { id: raw, disconnected: [], pending: [] };
  const record = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
  const list = Array.isArray(record.disconnected) ? record.disconnected : [];
  const disconnected = list.flatMap((entry) => {
    const item = entry && typeof entry === 'object' ? (entry as Record<string, unknown>) : {};
    return typeof item.address === 'string' && item.address
      ? [{ address: item.address, accountId: typeof item.accountId === 'string' ? item.accountId : '' }]
      : [];
  });
  const pending = Array.isArray(record.pending)
    ? record.pending.filter((a): a is string => typeof a === 'string' && !!a)
    : [];
  return { id: typeof record.id === 'string' ? record.id : '', disconnected, pending };
}

export type MailboxesResult = { total: number; saved: number; failed: string[] };
export type BackgroundStatus = { pending: number; results: MailboxesResult[] };

/** Reads `emayler_background_status`: how many background saves still run and the results finished since the last read. */
export function parseBackgroundStatus(raw: unknown): BackgroundStatus {
  const record = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
  const results = (Array.isArray(record.results) ? record.results : []).map((entry) => {
    const item = entry && typeof entry === 'object' ? (entry as Record<string, unknown>) : {};
    return {
      total: typeof item.total === 'number' ? item.total : 0,
      saved: typeof item.saved === 'number' ? item.saved : 0,
      failed: Array.isArray(item.failed)
        ? item.failed.filter((a): a is string => typeof a === 'string' && !!a)
        : [],
    };
  });
  return { pending: typeof record.pending === 'number' ? record.pending : 0, results };
}
