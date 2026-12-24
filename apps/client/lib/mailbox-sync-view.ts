import { humanizeOutboxError } from './outbox-view';
import { formatClock } from './utils';
import { m } from '@/paraglide/messages';

export interface MailboxSyncViewState {
  importedThreads: number;
  remainingThreads?: number;
  pendingImports: number;
  blockedImports: number;
  queuedChanges: number;
  confirmingChanges: number;
  blockedChanges: number;
  /** Additive engine field: dead-lettered outbox entries for this account. */
  failedOutbox?: number;
  /** Additive engine field: latest dead outbox entry error. */
  lastOutboxError?: string | null;
  paused: boolean;
  reason: string | null;
  retryAt: number;
  backfillResumeAt?: number;
  reconciling: boolean;
  quota?: { retryAt: number } | null;
}

export function mailboxSyncView(data: MailboxSyncViewState, now = Date.now()) {
  const stored = data.importedThreads;
  // Older persisted query data can precede the new remaining-thread field.
  const remaining = data.remainingThreads ?? data.pendingImports;
  const total = stored + remaining;
  // `blockedChanges` historically mirrored the dead-outbox count; prefer the
  // additive `failedOutbox` field and avoid double-counting the same entries.
  const failedOutbox = data.failedOutbox ?? data.blockedChanges;
  const otherBlockedChanges = Math.max(0, data.blockedChanges - failedOutbox);
  const blocked = data.blockedImports + otherBlockedChanges;
  const changes = data.queuedChanges + data.confirmingChanges;
  const importAttention = data.paused || blocked > 0;
  const outboxAttention = failedOutbox > 0;
  const attention = importAttention || outboxAttention;
  const outboxDetail = outboxAttention
    ? (failedOutbox === 1
        ? m['common.syncStatus.outboxAttentionOne']({
            error: humanizeOutboxError(data.lastOutboxError, 'send', 'dead'),
          })
        : m['common.syncStatus.outboxAttentionMany']({
            count: failedOutbox.toLocaleString(),
            error: humanizeOutboxError(data.lastOutboxError, 'send', 'dead'),
          }))
    : '';
  const capacity =
    data.reason === 'quota_deferred' ||
    data.reason === 'rate_limited' ||
    (data.backfillResumeAt ?? 0) > now ||
    (data.quota?.retryAt ?? 0) > now;
  const retrying = Boolean(data.reason) && !capacity && !attention;
  const retryAt = capacity
    ? Math.max(data.backfillResumeAt ?? 0, data.quota?.retryAt ?? 0, data.reason ? data.retryAt : 0)
    : data.retryAt;
  const retry =
    retryAt > now
      ? ` at ${formatClock(retryAt)}`
      : '';
  let stateDetail = '';
  if (importAttention) {
    stateDetail =
      data.reason === 'reauth_required'
        ? m['common.syncStatus.reauthRequired']()
        : `${blocked ? (blocked === 1
            ? m['common.syncStatus.blockedOpsOne']({ count: blocked.toLocaleString() })
            : m['common.syncStatus.blockedOpsMany']({ count: blocked.toLocaleString() })) : ''}${m['common.syncStatus.syncNeedsAttention']()}`;
  } else if (capacity) {
    stateDetail = m['common.syncStatus.waitingCapacity']({ retry });
  } else if (retrying) {
    stateDetail = m['common.syncStatus.temporaryError']({ retry });
  } else if (changes) {
    stateDetail =
      changes === 1
        ? m['common.syncStatus.labelChangesOne']({ count: changes.toLocaleString() })
        : m['common.syncStatus.labelChangesMany']({ count: changes.toLocaleString() });
  }
  if (outboxDetail) {
    stateDetail = stateDetail ? `${outboxDetail} ${stateDetail}` : outboxDetail;
  }

  if (data.reconciling) {
    return {
      heading: m['common.syncStatus.discovering']({ stored: stored.toLocaleString() }),
      detail: stateDetail || m['common.syncStatus.findingOlder'](),
      percent: null,
      attention,
    };
  }
  if (remaining > 0) {
    const phase = importAttention
      ? m['common.syncStatus.importNeedsAttention']()
      : capacity
        ? m['common.syncStatus.importPaused']()
        : retrying
          ? m['common.syncStatus.importRetrying']()
          : m['common.syncStatus.importingOlder']();
    const percent = Math.min(99, Math.floor((stored / total) * 100));
    return {
      heading: m['common.syncStatus.importHeading']({
        phase,
        stored: stored.toLocaleString(),
        total: total.toLocaleString(),
      }),
      detail: m['common.syncStatus.percentDetail']({
        percent,
        remaining: remaining.toLocaleString(),
        tail: stateDetail || m['common.syncStatus.keepUsing'](),
      }),
      percent,
      attention,
    };
  }
  if (stateDetail) {
    return {
      heading: importAttention
        ? m['common.syncStatus.syncNeedsAttentionHeading']()
        : outboxAttention
          ? m['common.syncStatus.outboxNeedsAttentionHeading']()
          : capacity
            ? m['common.syncStatus.waitingCapacityHeading']()
            : retrying
              ? m['common.syncStatus.retryingHeading']()
              : m['common.syncStatus.syncingLabelChanges'](),
      detail: stateDetail,
      percent: null,
      attention,
      // The Outbox panel above the list already says this one.
      outboxOnly: outboxAttention && !importAttention,
    };
  }
  return null;
}
