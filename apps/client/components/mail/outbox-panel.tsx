import { useQueryState } from 'nuqs';
import { useMailTimezone } from '@/lib/timezones';
import { useOpenComposer } from '@/lib/compose-dock';
import {
  normalizeOutboxEntries,
  outboxSummary,
  uncertainResendWarning,
  type OutboxEntryView,
} from '@/lib/outbox-view';
import { useActiveConnection } from '@/hooks/use-connections';
import {
  useOutbox,
  useOutboxRestoreDraft,
  useOutboxRetry,
  useOutboxScheduledLate,
  useOutboxSendNow,
  useOutboxUndoSend,
} from '@/hooks/use-outbox';
import { rememberDraftAccount } from '@/lib/draft-account';
import { MailboxSyncStatus } from './mailbox-sync-status';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { ChevronDown, RotateCcw, Undo2 } from 'lucide-react';
import { toast } from 'sonner';
import { cn, formatDateTime } from '@/lib/utils';
import { m } from '@/paraglide/messages';

/**
 * Account-scoped outbox, mounted at the top of the mail list panel so it
 * stays discoverable on narrow desktop windows (and when the sidebar is
 * collapsed). The sync/blocked banner rendered here is a floating overlay
 * anchored to the panel bottom and reserves no layout space. Shows
 * failed/unconfirmed sends and
 * moves for the active account with safe actions: Retry (gated behind a
 * duplicate-delivery warning when delivery is unconfirmed) and Restore
 * draft, which opens the existing composer on the restored draft.
 */
/** Status text of a send inside its undo window: "Sending in Ns", ticking each second. */
function HeldStatus({ entry }: { entry: OutboxEntryView }) {
  const until = entry.holdUntil ? Date.parse(entry.holdUntil) : null;
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (until == null) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [until]);
  if (until == null || until <= now) return <>{entry.statusLabel}</>;
  return <>{m['common.composer.sendingInSeconds']({ seconds: Math.ceil((until - now) / 1000) })}</>;
}

/** With `scheduled`, the Scheduled folder: only mail waiting for its time, always open. */
export function OutboxPanel({ scheduled = false }: { scheduled?: boolean }) {
  useMailTimezone();
  const { data: connection } = useActiveConnection();
  const accountId = connection?.id ?? null;
  const outboxQuery = useOutbox(accountId);
  const retry = useOutboxRetry(accountId);
  const restoreDraft = useOutboxRestoreDraft(accountId);
  const undoSend = useOutboxUndoSend(accountId);
  const sendNow = useOutboxSendNow(accountId);

  // Scheduled sends that went out late (OpenMayl was closed or asleep at their time) are
  // announced once; the engine counts them and resets the count when asked.
  const lateNotice = useOutboxScheduledLate();
  const lateAsked = useRef(false);
  useEffect(() => {
    if (lateAsked.current) return;
    lateAsked.current = true;
    lateNotice.mutate(undefined, {
      onSuccess: ({ count }) => {
        if (count > 0)
          toast.info(
            count === 1
              ? m['common.outbox.scheduledLateOne']()
              : m['common.outbox.scheduledLateMany']({ count }),
            { duration: 12000 },
          );
      },
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const entries = useMemo(
    () => normalizeOutboxEntries(outboxQuery.data ?? []).filter((e) => e.isScheduled === scheduled),
    [outboxQuery.data, scheduled],
  );
  const summary = outboxSummary(entries);
  const hasAttention = (summary?.attentionCount ?? 0) > 0;

  // Collapsed by default so the outbox never starves the mail list; the
  // summary row stays highlighted when something needs attention and the
  // user can expand it on demand.
  const [opened, setExpanded] = useState(false);
  const expanded = opened || scheduled;

  const [request, setRequest] = useQueryState('outbox');
  useEffect(() => {
    if (request === 'open') {
      setExpanded(true);
      void setRequest(null);
    }
  }, [request, setRequest]);
  const panelId = useId().replace(/:/g, '');
  const [pendingResend, setPendingResend] = useState<OutboxEntryView | null>(null);
  const resendTriggerIdRef = useRef<string | null>(null);
  const openComposer = useOpenComposer();

  const listRef = useRef<HTMLUListElement>(null);
  const [showScrollCue, setShowScrollCue] = useState(false);
  const updateScrollCue = useCallback(() => {
    const list = listRef.current;
    if (!list) {
      setShowScrollCue(false);
      return;
    }
    setShowScrollCue(list.scrollHeight - list.scrollTop - list.clientHeight > 1);
  }, []);
  useEffect(() => {
    if (!expanded) {
      setShowScrollCue(false);
      return;
    }
    updateScrollCue();
    const list = listRef.current;
    if (!list) return;
    const observer =
      typeof ResizeObserver !== 'undefined' ? new ResizeObserver(updateScrollCue) : null;
    observer?.observe(list);
    return () => observer?.disconnect();
  }, [expanded, entries.length, updateScrollCue]);

  const focusRetryTrigger = () => {
    const triggerId = resendTriggerIdRef.current;
    if (!triggerId) return;
    // Radix restores focus on close; do it after the dialog unmounts.
    setTimeout(() => {
      document.getElementById(`outbox-retry-${triggerId}`)?.focus();
    }, 0);
  };

  const closeResendDialog = () => {
    setPendingResend(null);
    focusRetryTrigger();
  };

  const handleRetry = (entry: OutboxEntryView) => {
    if (!accountId) return;
    if (entry.isUncertain) {
      resendTriggerIdRef.current = entry.id;
      setPendingResend(entry);
      return;
    }
    runRetry(entry, false);
  };

  const runRetry = (entry: OutboxEntryView, acknowledgeUncertain: boolean) => {
    if (!accountId) return;
    retry.mutate(
      {
        accountId,
        id: entry.rawId,
        // True only from the explicit uncertain-resend confirmation
        // below; the backend refuses to requeue an uncertain entry
        // without it (e.g. a stale failed row acted on late).
        ...(acknowledgeUncertain ? { acknowledgeUncertain: true } : {}),
      },
      {
        onSuccess: () =>
          toast.success(
            entry.kind === 'move'
              ? m['common.outbox.retryMove']()
              : entry.kind === 'appendSent'
                ? m['common.outbox.retrySentCopy']()
                : m['common.outbox.sendingAgain'](),
          ),
        onError: (error) =>
          toast.error(error instanceof Error ? error.message : m['common.outbox.couldNotRetry']()),
      },
    );
  };

  const handleRestoreDraft = (entry: OutboxEntryView) => {
    if (!accountId) return;
    restoreDraft.mutate(
      { accountId, id: entry.rawId },
      {
        onSuccess: ({ draftId }) => {
          rememberDraftAccount(draftId, accountId);
          openComposer({ draftId });
        },
        onError: (error) =>
          toast.error(error instanceof Error ? error.message : m['common.outbox.couldNotRestore']()),
      },
    );
  };

  const handleUndo = (entry: OutboxEntryView) => {
    if (!accountId) return;
    undoSend.mutate(
      { accountId, id: entry.rawId },
      {
        onSuccess: ({ draftId }) => {
          // Restored under the account it was sent from; keep it pinned there.
          rememberDraftAccount(draftId, accountId);
          openComposer({ draftId });
        },
        onError: (error) =>
          toast.error(error instanceof Error ? error.message : m['common.composer.undoTooLate']()),
      },
    );
  };

  // Cancel a scheduled send: it goes back to Drafts, nothing is sent.
  const handleCancelScheduled = (entry: OutboxEntryView) => {
    if (!accountId) return;
    undoSend.mutate(
      { accountId, id: entry.rawId },
      {
        onSuccess: ({ draftId }) => {
          rememberDraftAccount(draftId, accountId);
          toast.success(m['common.outbox.scheduledCanceled']());
        },
        onError: (error) =>
          toast.error(error instanceof Error ? error.message : m['common.composer.undoTooLate']()),
      },
    );
  };

  const handleSendNow = (entry: OutboxEntryView) => {
    if (!accountId) return;
    sendNow.mutate(
      { accountId, id: entry.rawId },
      {
        onError: (error) =>
          toast.error(error instanceof Error ? error.message : m['common.outbox.couldNotRetry']()),
      },
    );
  };

  const isHeldPending = (entry: OutboxEntryView) =>
    (undoSend.isPending && String(undoSend.variables?.id) === entry.id) ||
    (sendNow.isPending && String(sendNow.variables?.id) === entry.id);

  const isRetryPending = (entry: OutboxEntryView) =>
    retry.isPending && retry.variables != null && String(retry.variables.id) === entry.id;
  const isRestorePending = (entry: OutboxEntryView) =>
    restoreDraft.isPending &&
    restoreDraft.variables != null &&
    String(restoreDraft.variables.id) === entry.id;

  // Reserve the one-line summary height from first paint (including while
  // the active connection / outbox query resolves) so the mail list below
  // does not shift on cold load (M-02).
  const showPanel = Boolean(summary) || outboxQuery.isError || outboxQuery.data === undefined;

  return (
    <>
      <MailboxSyncStatus />
      {showPanel ? (
        <section
          aria-label={scheduled ? m['navigation.sidebar.scheduled']() : m['common.outbox.outboxAria']()}
          className={cn(
            'bg-list relative z-sticky-raised flex min-h-0 flex-col px-2 pb-1.5 text-sm',
            scheduled ? 'flex-1' : 'shrink-0',
          )}
        >
          {summary && scheduled ? null : summary ? (
            <button
              type="button"
              aria-expanded={expanded}
              aria-controls={panelId}
              onClick={() => setExpanded((value) => !value)}
              className={cn(
                'text-muted-foreground flex min-h-9 w-full shrink-0 items-center gap-1 rounded-xl px-3.5 text-left outline-none hover:bg-surface-hover hover:text-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
                hasAttention &&
                  'bg-notice-surface text-warning hover:bg-notice-surface hover:text-warning',
              )}
            >
              <span className="min-w-0 flex-1 truncate">{summary.label}</span>
              <span className="sr-only">{m['common.outbox.outboxForAccount']()}</span>
              <ChevronDown
                aria-hidden
                className={cn(
                  'h-3.5 w-3.5 shrink-0 transition-transform duration-(--motion-duration-panel) ease-emayl',
                  expanded && 'rotate-180',
                )}
              />
            </button>
          ) : outboxQuery.isLoading || outboxQuery.data === undefined ? (
            outboxQuery.isLoading ? (
              <p
                role="status"
                className="text-muted-foreground flex min-h-9 items-center px-3.5"
              >
                {m['common.outbox.loadingOutbox']()}
              </p>
            ) : (
              <div aria-hidden className="min-h-9" />
            )
          ) : null}

          {outboxQuery.isError && !summary ? (
            <div className="flex min-h-9 items-center gap-2 px-3.5">
              <span role="alert" className="text-warning">
                {m['common.outbox.outboxUnavailable']()}
              </span>
              <button
                type="button"
                onClick={() => void outboxQuery.refetch()}
                className="text-muted-foreground rounded px-1 underline outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
              >
                {m['common.actions.retry']()}
              </button>
            </div>
          ) : null}

          {entries.length > 0 ? (
            <div
              id={panelId}
              aria-hidden={!expanded}
              inert={!expanded}
              className={cn(
                'grid transition-[grid-template-rows,opacity] duration-(--motion-duration-panel) ease-emayl',
                expanded ? 'grid-rows-[1fr] opacity-100' : 'grid-rows-[0fr] opacity-0',
              )}
            >
              <div className="min-h-0 overflow-hidden">
                <div className="relative mt-1">
                  <ul
                    ref={listRef}
                    tabIndex={expanded ? 0 : -1}
                    onScroll={updateScrollCue}
                    className={cn(
                      'space-y-1.5 overflow-y-auto overscroll-contain rounded-md pb-2 pr-1 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring focus-visible:outline-none',
                      scheduled ? 'max-h-[calc(100dvh-8rem)]' : 'max-h-[min(44dvh,340px)]',
                    )}
                    aria-label={m['common.outbox.listAria']()}
                  >
                    {entries.map((entry) => {
                      const busy = isRetryPending(entry) || isRestorePending(entry) || isHeldPending(entry);
                      return (
                        <li
                          key={entry.id}
                          className="rounded-xl bg-muted px-3.5 py-3"
                        >
                          <div className="flex items-baseline gap-1.5">
                            <span className="min-w-0 flex-1 truncate font-semibold">
                              {entry.subject}
                            </span>
                            <span
                              className={cn(
                                'shrink-0',
                                entry.needsAttention
                                  ? 'text-warning'
                                  : 'text-muted-foreground',
                              )}
                            >
                              {entry.pendingUndo ? <HeldStatus entry={entry} /> : entry.statusLabel}
                            </span>
                          </div>
                          <p
                            role={entry.needsAttention ? 'alert' : undefined}
                            className="text-muted-foreground mt-0.5 leading-relaxed"
                          >
                            {entry.kindLabel} · {entry.errorMessage}
                            {entry.retryAt && <span className="block">{m['common.app.nextRetry']()} · {formatDateTime(entry.retryAt)}</span>}
                          </p>
                          {entry.pendingUndo ? (
                            <div className="mt-2.5 flex flex-wrap gap-1.5">
                              <Button
                                type="button"
                                variant="outline"
                                size="xs"
                                disabled={busy}
                                onClick={() => handleUndo(entry)}
                                className="h-8 rounded-full border-0 bg-accent px-3 text-sm shadow-none hover:bg-surface-control-hover"
                              >
                                <Undo2 aria-hidden className="h-3 w-3" />
                                {m['common.toasts.undo']()}
                              </Button>
                              <Button
                                type="button"
                                variant="outline"
                                size="xs"
                                disabled={busy}
                                onClick={() => handleSendNow(entry)}
                                className="h-8 rounded-full border-0 bg-accent px-3 text-sm shadow-none hover:bg-surface-control-hover"
                              >
                                {m['common.outbox.sendNow']()}
                              </Button>
                            </div>
                          ) : null}
                          {entry.isScheduled ? (
                            <div className="mt-2.5 flex flex-wrap gap-1.5">
                              <Button
                                type="button"
                                variant="outline"
                                size="xs"
                                disabled={busy}
                                onClick={() => handleUndo(entry)}
                                className="h-8 rounded-full border-0 bg-accent px-3 text-sm shadow-none hover:bg-surface-control-hover"
                              >
                                {m['common.outbox.editMessage']()}
                              </Button>
                              <Button
                                type="button"
                                variant="outline"
                                size="xs"
                                disabled={busy}
                                onClick={() => handleCancelScheduled(entry)}
                                className="h-8 rounded-full border-0 bg-accent px-3 text-sm shadow-none hover:bg-surface-control-hover"
                              >
                                {m['common.outbox.cancelScheduled']()}
                              </Button>
                              <Button
                                type="button"
                                variant="outline"
                                size="xs"
                                disabled={busy}
                                onClick={() => handleSendNow(entry)}
                                className="h-8 rounded-full border-0 bg-accent px-3 text-sm shadow-none hover:bg-surface-control-hover"
                              >
                                {m['common.outbox.sendNow']()}
                              </Button>
                            </div>
                          ) : null}
                          {entry.canRetry || entry.canRestoreDraft ? (
                            <div className="mt-2.5 flex flex-wrap gap-1.5">
                              {entry.canRetry ? (
                                <Button
                                  id={`outbox-retry-${entry.id}`}
                                  type="button"
                                  variant="outline"
                                  size="xs"
                                  disabled={busy}
                                  aria-busy={isRetryPending(entry)}
                                  onClick={() => handleRetry(entry)}
                                  className="h-8 rounded-full border-0 bg-accent px-3 text-sm shadow-none hover:bg-surface-control-hover"
                                >
                                  <RotateCcw aria-hidden className="h-3 w-3" />
                                  {isRetryPending(entry)
                                    ? m['common.outbox.retrying']()
                                    : entry.isUncertain
                                      ? m['common.outbox.resend']()
                                      : entry.notSent
                                        ? m['common.outbox.sendNow']()
                                        : m['common.actions.retry']()}
                                </Button>
                              ) : null}
                              {entry.canRestoreDraft ? (
                                <Button
                                  type="button"
                                  variant="outline"
                                  size="xs"
                                  disabled={busy}
                                  aria-busy={isRestorePending(entry)}
                                  onClick={() => handleRestoreDraft(entry)}
                                  className="h-8 rounded-full border-0 bg-accent px-3 text-sm shadow-none hover:bg-surface-control-hover"
                                >
                                  {isRestorePending(entry)
                                    ? m['common.outbox.restoring']()
                                    : entry.notSent
                                      ? m['common.outbox.editMessage']()
                                      : m['common.outbox.restoreDraft']()}
                                </Button>
                              ) : null}
                            </div>
                          ) : null}
                        </li>
                      );
                    })}
                  </ul>
                  {expanded && showScrollCue ? (
                    <div
                      aria-hidden
                      className="from-list pointer-events-none absolute inset-x-0 bottom-0 h-8 bg-gradient-to-t to-transparent"
                    >
                    </div>
                  ) : null}
                </div>
              </div>
            </div>
          ) : null}
        </section>
      ) : scheduled ? (
        <p className="text-muted-foreground px-5 pt-3 text-sm">{m['common.outbox.noScheduled']()}</p>
      ) : null}

      <Dialog
        open={pendingResend != null}
        onOpenChange={(open) => {
          if (!open) closeResendDialog();
        }}
      >
        <DialogContent className="sm:max-w-[425px]">
          <DialogHeader>
            <DialogTitle>{m['common.outbox.resendTitle']()}</DialogTitle>
            <DialogDescription>
              {pendingResend ? uncertainResendWarning(pendingResend) : ''}
            </DialogDescription>
          </DialogHeader>
          {pendingResend ? (
            <p className="text-muted-foreground text-sm leading-relaxed">
              {pendingResend.errorMessage}
            </p>
          ) : null}
          <DialogFooter className="mt-2">
            <Button variant="outline" onClick={closeResendDialog}>
              {m['common.actions.cancel']()}
            </Button>
            <Button
              onClick={() => {
                const entry = pendingResend;
                closeResendDialog();
                if (entry) runRetry(entry, true);
              }}
            >
              {m['common.outbox.resendAnyway']()}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
