/**
 * Pure view logic for the account-scoped outbox panel.
 *
 * The Rust engine owns the raw queue states (queued/failed/dead/... plus
 * sync/move/flag payloads); the provisional IPC contract
 * (`outbox.list {accountId}` -> `{id, kind, status, subject, error,
 * canRetry, canRestoreDraft}[]`) deliberately keeps `kind`/`status` as
 * strings, so everything human-facing — labels, operational-error wording,
 * uncertain-delivery detection, capability defaults — is normalized here
 * in one testable place. Nothing here touches React or the transport.
 */

import { m } from '@/paraglide/messages';
import { formatDateTime } from '@/lib/utils';

export interface OutboxEntryInput {
  id: string | number;
  kind: string;
  status: string;
  subject?: string | null;
  error?: string | null;
  canRetry?: boolean | null;
  nextAttemptAt?: string | null;
  canRestoreDraft?: boolean | null;
  /** Send still inside its undo window (not yet released to the sender). */
  held?: boolean | null;
  /** A user-scheduled send: waits for `nextAttemptAt`, across restarts. */
  scheduled?: boolean | null;
}

export type OutboxKind = 'send' | 'move' | 'appendSent' | 'other';
export type OutboxStatus =
  | 'queued'
  | 'failed'
  | 'dead'
  | 'uncertain'
  | 'processing'
  | 'sent'
  | 'unknown';

export interface OutboxEntryView {
  /** String form of the wire id, for keys/DOM ids. Pass `rawId` back to IPC. */
  id: string;
  retryAt?: string;
  rawId: string | number;
  kind: OutboxKind;
  kindLabel: string;
  status: OutboxStatus;
  statusLabel: string;
  subject: string;
  /** Human-readable operational error (never a bare code, never empty). */
  errorMessage: string;
  /** Delivery may already have happened; a resend needs explicit confirmation. */
  isUncertain: boolean;
  canRetry: boolean;
  canRestoreDraft: boolean;
  /** Failed/dead/unconfirmed: the user should look at this. */
  needsAttention: boolean;
  /** Never attempted: OpenMayl closed during the undo window. Offer Send now / Edit. */
  notSent: boolean;
  /** Still inside the undo window; it will send on its own in a moment. */
  pendingUndo: boolean;
  /** End of the undo window (ISO 8601) for a held send; drives the "Sending in Ns" label. */
  holdUntil?: string;
  /** A user-scheduled send (send later), not an undo window. */
  isScheduled: boolean;
  /** When a scheduled send goes out (ISO 8601). */
  scheduledFor?: string;
}

/** Stored error code for a send interrupted by quitting during its undo window. */
export const CLOSED_BEFORE_SEND = 'closed_before_send';

function kindLabel(kind: OutboxKind): string {
  switch (kind) {
    case 'send':
      return m['common.outbox.kindSend']();
    case 'move':
      return m['common.outbox.kindMove']();
    case 'appendSent':
      return m['common.outbox.kindAppendSent']();
    default:
      return m['common.outbox.kindOther']();
  }
}

/** Statuses after which delivery may already have occurred. */
const UNCERTAIN_STATUSES = new Set([
  'uncertain',
  'unknown',
  'ambiguous',
  'unconfirmed',
  'maybe_sent',
  'maybe-sent',
  'processing',
  'sending',
  'in_flight',
  'in-flight',
  'inflight',
]);

/**
 * An ambiguous SMTP/IMAP outcome can hide in the error text even when the
 * state says "failed" (connection dropped after the server accepted the
 * message). Only sends can double-deliver, so this check is send-only.
 */
const UNCERTAIN_ERROR_RE =
  /may have been (sent|delivered)|already been (sent|delivered)|didn'?t confirm|not confirmed|unconfirmed|delivery (is )?unknown|ambiguous/i;

function normalizeToken(value: string): string {
  return value.trim().toLowerCase().replace(/\s+/g, '_');
}

export function normalizeKind(kind: string): OutboxKind {
  const token = normalizeToken(kind ?? '');
  if (token === 'send' || token === 'sending' || token === 'email' || token === 'message') return 'send';
  if (token === 'move' || token === 'moving') return 'move';
  if (token === 'appendsent' || token === 'append_sent' || token === 'sentcopy' || token === 'sent_copy')
    return 'appendSent';
  return 'other';
}

export function normalizeStatus(status: string): OutboxStatus {
  const token = normalizeToken(status ?? '');
  // `held` = inside the undo-send window: waiting to send, nothing owed by the user.
  if (token === 'queued' || token === 'pending' || token === 'waiting' || token === 'held')
    return 'queued';
  if (token === 'failed' || token === 'error') return 'failed';
  if (token === 'dead' || token === 'dead_letter' || token === 'exhausted') return 'dead';
  if (
    token === 'sent' ||
    token === 'delivered' ||
    token === 'done' ||
    token === 'completed' ||
    token === 'restored'
  )
    return 'sent';
  if (token === 'processing' || token === 'sending' || token === 'in_flight' || token === 'inflight') {
    return 'processing';
  }
  if (UNCERTAIN_STATUSES.has(token)) return 'uncertain';
  return 'unknown';
}

export function isUncertainStatus(status: string): boolean {
  const token = normalizeToken(status ?? '');
  return UNCERTAIN_STATUSES.has(token);
}

export function statusLabel(kind: OutboxKind, status: OutboxStatus): string {
  switch (status) {
    case 'queued':
      return kind === 'move'
        ? m['common.outbox.statusWaitingToMove']()
        : kind === 'appendSent'
          ? m['common.outbox.statusWaitingToSaveSentCopy']()
          : m['common.outbox.statusWaitingToSend']();
    case 'failed':
      return kind === 'move'
        ? m['common.outbox.statusCouldNotMove']()
        : kind === 'appendSent'
          ? m['common.outbox.statusCouldNotSaveSentCopy']()
          : m['common.outbox.statusCouldNotSend']();
    case 'dead':
      return kind === 'move'
        ? m['common.outbox.statusMoveFailedAttention']()
        : kind === 'appendSent'
          ? m['common.outbox.statusSentCopyFailedAttention']()
          : m['common.outbox.statusSendFailedAttention']();
    case 'uncertain':
      return kind === 'appendSent'
        ? m['common.outbox.statusSentCopyNotSaved']()
        : m['common.outbox.statusDeliveryUnconfirmed']();
    case 'processing':
      return kind === 'move'
        ? m['common.outbox.statusMoving']()
        : kind === 'appendSent'
          ? m['common.outbox.statusSavingSentCopy']()
          : m['common.outbox.statusSending']();
    case 'sent':
      return kind === 'appendSent'
        ? m['common.outbox.statusSaved']()
        : m['common.outbox.statusSent']();
    default:
      return m['common.outbox.statusNeedsAttention']();
  }
}

const ERROR_CODE_MESSAGE_KEYS: Record<string, string> = {
  auth_failed: 'common.outbox.errorAuthFailed',
  authentication_failed: 'common.outbox.errorAuthFailed',
  reauth_required: 'common.outbox.errorAuthFailed',
  invalid_credentials: 'common.outbox.errorAuthFailed',
  unauthorized: 'common.outbox.errorAuthFailed',
  network_error: 'common.outbox.errorNetwork',
  timeout: 'common.outbox.errorNetwork',
  timed_out: 'common.outbox.errorNetwork',
  connection_failed: 'common.outbox.errorNetwork',
  offline: 'common.outbox.errorOffline',
  mailbox_not_found: 'common.outbox.errorMailboxNotFound',
  message_not_found: 'common.outbox.errorMessageNotFound',
  invalid_input: 'common.outbox.errorInvalidInput',
  closed_before_send: 'common.outbox.errorClosedBeforeSend',
};

function errorCodeMessage(code: string): string | null {
  const key = ERROR_CODE_MESSAGE_KEYS[code];
  if (!key) return null;
  const translation: unknown = Reflect.get(m, key);
  return typeof translation === 'function' ? String(translation()) : null;
}

/** Default wording when the engine gave no (usable) operational error. */
export function defaultOutboxError(kind: OutboxKind, status: OutboxStatus): string {
  if (kind === 'appendSent') {
    if (status === 'queued') return m['common.outbox.defaultAppendSentQueued']();
    if (status === 'uncertain' || status === 'processing')
      return m['common.outbox.defaultAppendSentUncertain']();
    if (status === 'dead') return m['common.outbox.defaultAppendSentDead']();
    return m['common.outbox.defaultAppendSentFailed']();
  }
  if (status === 'uncertain' || status === 'processing') {
    return kind === 'move'
      ? m['common.outbox.defaultUncertainMove']()
      : m['common.outbox.defaultUncertainSend']();
  }
  if (status === 'dead') {
    return kind === 'move'
      ? m['common.outbox.defaultDeadMove']()
      : m['common.outbox.defaultDeadSend']();
  }
  if (status === 'queued') {
    return kind === 'move'
      ? m['common.outbox.defaultQueuedMove']()
      : m['common.outbox.defaultQueuedSend']();
  }
  return kind === 'move'
    ? m['common.outbox.defaultFailedMove']()
    : m['common.outbox.defaultFailedSend']();
}

/**
 * Extract permanently rejected recipient addresses from the engine/SMTP
 * rejection error, e.g. "recipient(s) rejected permanently by server:
 * bad@example.com (550 5.1.1 user unknown)" or "recipients rejected
 * permanently: bad@example.com; 550 ...".
 */
export function parseRejectedRecipients(rawError: string | null | undefined): string[] {
  const raw = (rawError ?? '').split('\n')[0]?.trim() ?? '';
  if (!raw) return [];
  const match =
    /(?:recipient\(s\)|recipients?)\s+rejected\s+permanently(?:\s+by\s+server)?\s*:\s*([^;(]+)/i.exec(raw) ??
    /recipients?\s+rejected\s+permanently\s*:\s*([^;]+)/i.exec(raw);
  if (!match?.[1]) return [];
  return match[1]
    .split(',')
    .map((address) => address.trim())
    .filter(Boolean);
}

/**
 * Turns the engine's operational error into display text: known codes map
 * to sentences, bare unknown codes fall back to the default wording (a
 * code alone means nothing to the user), and real sentences are shown as
 * one trimmed line, capped so a stack trace can't blow up the panel.
 */
export function humanizeOutboxError(
  rawError: string | null | undefined,
  kind: OutboxKind,
  status: OutboxStatus,
): string {
  const raw = (rawError ?? '').split('\n')[0]?.trim().replace(/^error:\s*/i, '') ?? '';
  if (!raw) return defaultOutboxError(kind, status);
  if (kind === 'send') {
    const rejected = parseRejectedRecipients(raw);
    if (rejected.length > 0) {
      return rejected.length === 1
        ? m['common.outbox.rejectedSingle']({ address: rejected[0] })
        : m['common.outbox.rejectedMultiple']({ addresses: rejected.join(', ') });
    }
  }
  if (kind === 'move' && /destination mailbox for label SPAM cannot be resolved/i.test(raw)) {
    return m['common.outbox.spamFolderNotFound']();
  }
  const code = normalizeToken(raw.replace(/[^a-zA-Z0-9_ ]/g, ''));
  const knownError = errorCodeMessage(code);
  if (knownError) return knownError;
  if (/^[a-z0-9_ ]+$/i.test(raw) && !/\s{2,}/.test(raw) && raw.length <= 40 && !/[.!?]/.test(raw)) {
    // Short bare token/phrase with no sentence punctuation: a code, not prose.
    if (!raw.includes(' ')) return defaultOutboxError(kind, status);
  }
  const capped = raw.length > 220 ? raw.slice(0, 217).trimEnd() + '…' : raw;
  return capped;
}

export function subjectLabel(kind: OutboxKind, subject: string | null | undefined): string {
  const trimmed = (subject ?? '').trim();
  if (trimmed) return trimmed;
  if (kind === 'move') return m['common.outbox.subjectMessageMove']();
  if (kind === 'appendSent') return m['common.outbox.subjectSentCopy']();
  if (kind === 'send') return m['common.outbox.subjectNoSubject']();
  return m['common.outbox.subjectSyncChange']();
}

export function normalizeOutboxEntry(entry: OutboxEntryInput): OutboxEntryView {
  const kind = normalizeKind(entry.kind);
  const status = normalizeStatus(entry.status);
  // A Sent-copy append never runs SMTP, so it can never be an uncertain send.
  const isUncertain =
    kind !== 'appendSent' &&
    (normalizeStatus(entry.status) === 'uncertain' ||
      normalizeStatus(entry.status) === 'processing' ||
      (kind === 'send' && UNCERTAIN_ERROR_RE.test(entry.error ?? '')));

  // Respect explicit engine capabilities; derive sane defaults only when absent.
  const canRetry =
    entry.canRetry != null
      ? entry.canRetry === true
      : status === 'failed' || status === 'uncertain' || status === 'dead';
  const canRestoreDraft =
    entry.canRestoreDraft != null
      ? entry.canRestoreDraft === true && kind === 'send'
      : kind === 'send' && (status === 'failed' || status === 'dead');

  const notSent =
    kind === 'send' &&
    (status === 'dead' || status === 'failed') &&
    (entry.error ?? '').trim().toLowerCase() === CLOSED_BEFORE_SEND;
  const isScheduled = entry.held === true && entry.scheduled === true && kind === 'send';
  const scheduledFor =
    isScheduled && entry.nextAttemptAt && Number.isFinite(Date.parse(entry.nextAttemptAt))
      ? entry.nextAttemptAt
      : undefined;
  // A scheduled send is not inside an undo window: it never counts down.
  const pendingUndo = entry.held === true && !isScheduled;

  return {
    id: String(entry.id),
    rawId: entry.id,
    // A held send's due time is its undo deadline, not a retry.
    retryAt:
      !pendingUndo && !isScheduled && entry.nextAttemptAt && Number.isFinite(Date.parse(entry.nextAttemptAt))
        ? entry.nextAttemptAt
        : undefined,
    kind,
    kindLabel:
      kind === 'other' && /flag/i.test(entry.kind ?? '')
        ? m['common.outbox.kindFlag']()
        : kindLabel(kind),
    status,
    statusLabel: notSent
      ? m['common.outbox.statusNotSent']()
      : scheduledFor
        ? m['common.outbox.statusScheduled']({ time: formatDateTime(scheduledFor) })
        : statusLabel(kind, status),
    subject: subjectLabel(kind, entry.subject),
    errorMessage: isScheduled
      ? m['common.outbox.scheduledNote']()
      : humanizeOutboxError(entry.error, kind, status),
    isUncertain,
    canRetry,
    // A move has no message body to restore; never offer it for non-sends.
    canRestoreDraft: kind === 'send' ? canRestoreDraft : false,
    needsAttention: status === 'failed' || status === 'dead' || status === 'uncertain',
    notSent,
    pendingUndo,
    isScheduled,
    scheduledFor,
    holdUntil:
      pendingUndo && entry.nextAttemptAt && Number.isFinite(Date.parse(entry.nextAttemptAt))
        ? entry.nextAttemptAt
        : undefined,
  };
}

/**
 * Normalizes a wire list for display. Entries the engine already delivered
 * (`sent`) are dropped — the panel is for work still owing the user action.
 */
export function normalizeOutboxEntries(entries: readonly OutboxEntryInput[]): OutboxEntryView[] {
  return entries.map(normalizeOutboxEntry).filter((e) => e.status !== 'sent');
}

export interface OutboxSummary {
  count: number;
  attentionCount: number;
  uncertainCount: number;
  /** One-line header for the collapsed panel / sync banner neighbour. */
  label: string;
}

export function outboxSummary(entries: readonly OutboxEntryView[]): OutboxSummary | null {
  if (entries.length === 0) return null;
  const attentionCount = entries.filter((e) => e.needsAttention).length;
  const uncertainCount = entries.filter((e) => e.isUncertain).length;
  const count = entries.length;
  const label =
    attentionCount > 0
      ? attentionCount === 1
        ? m['common.outbox.summaryAttentionOne']()
        : m['common.outbox.summaryAttentionMany']({ count: attentionCount })
      : m['common.outbox.summaryWaiting']({ count });
  return { count, attentionCount, uncertainCount, label };
}

/** Warning shown before a user-authorized resend of an unconfirmed send. */
export function uncertainResendWarning(entry: OutboxEntryView): string {
  return entry.canRestoreDraft
    ? m['common.outbox.resendWarningRestore']({ subject: entry.subject })
    : m['common.outbox.resendWarningCheckSent']({ subject: entry.subject });
}
