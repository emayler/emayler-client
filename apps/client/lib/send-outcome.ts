/**
 * Truthful send outcome for the post-send toast.
 *
 * `mail.send` only ENQUEUES to the offline outbox and returns the new
 * entry id; the worker then delivers (or fails and retries with
 * backoff). Claiming "Email sent successfully" at enqueue time lied
 * whenever SMTP was down — the entry sat failed/queued while the user
 * saw a success toast. Poll `outbox.list` for the entry instead:
 * sent rows never appear in that list, so disappearance means the
 * worker confirmed delivery; a still-queued/failed/uncertain row
 * means it did not.
 */

export interface SendOutboxEntryLike {
  id: string | number;
  status?: string | null;
  error?: string | null;
}

export type SendOutcome =
  | { kind: 'sent' }
  | { kind: 'queued' }
  | { kind: 'failed'; error: string | null }
  | { kind: 'uncertain'; error: string | null };

const FAILED_STATUSES = new Set(['failed', 'dead', 'error', 'exhausted']);
const UNCERTAIN_STATUSES = new Set([
  'uncertain',
  'unknown',
  'ambiguous',
  'unconfirmed',
  'maybe_sent',
  'maybe-sent',
]);

/** Classify one outbox row; null while delivery is still in flight. */
export function classifySendEntry(entry: SendOutboxEntryLike): SendOutcome | null {
  const status = (entry.status ?? '').trim().toLowerCase().replace(/\s+/g, '_');
  if (FAILED_STATUSES.has(status)) return { kind: 'failed', error: entry.error ?? null };
  if (UNCERTAIN_STATUSES.has(status)) return { kind: 'uncertain', error: entry.error ?? null };
  // queued / sending / processing / waiting: not an outcome yet.
  return null;
}

/**
 * Wait (bounded) for the outbox worker's verdict on one send.
 *
 * - No entry id (mock server's synchronous send, older backends):
 *   the enqueue already means sent.
 * - Entry absent from the list: delivered (sent rows are terminal
 *   and excluded from outbox.list).
 * - Entry failed/dead or uncertain on any poll: stop early with
 *   that outcome — automatic retries continue in the background,
 *   but the toast must not claim success.
 * - Still in flight when the budget runs out: queued.
 */
export async function waitForSendOutcome({
  outboxId,
  fetchEntries,
  timeoutMs = 6000,
  intervalMs = 250,
  sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)),
}: {
  outboxId?: string | number | null;
  fetchEntries: () => Promise<readonly SendOutboxEntryLike[]>;
  timeoutMs?: number;
  intervalMs?: number;
  sleep?: (ms: number) => Promise<void>;
}): Promise<SendOutcome> {
  if (outboxId == null || outboxId === '') return { kind: 'sent' };
  const wanted = String(outboxId);
  const attempts = Math.max(1, Math.ceil(timeoutMs / Math.max(1, intervalMs)));
  for (let attempt = 0; attempt < attempts; attempt++) {
    let entries: readonly SendOutboxEntryLike[] | null = null;
    try {
      entries = await fetchEntries();
    } catch {
      entries = null; // transient read failure: keep polling
    }
    if (entries) {
      const entry = entries.find((candidate) => String(candidate.id) === wanted);
      if (!entry) return { kind: 'sent' };
      const outcome = classifySendEntry(entry);
      if (outcome) return outcome;
    }
    if (attempt < attempts - 1) await sleep(intervalMs);
  }
  return { kind: 'queued' };
}
