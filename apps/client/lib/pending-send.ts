/**
 * One send pipeline for new mail, replies, reply-all and forwards.
 *
 * Pressing Send hands the message to the engine at once (`mail.send` with the
 * account it was composed from and the user's undo-send delay). The engine
 * persists it as a `held` outbox row, so it shows in Outbox while pending and
 * survives navigation or quitting; its outbox worker, not this code or any
 * composer, delivers it when the window ends. This module only drives the
 * non-blocking "Sending in N seconds · Undo" toast and reports the outcome.
 */
import { waitForSendOutcome, type SendOutboxEntryLike, type SendOutcome } from './send-outcome';

export interface PendingSendUi {
  /** Non-blocking countdown with an Undo action. Called every second. */
  countdown(args: { secondsLeft: number; onUndo: () => void }): void;
  /** The window ended; waiting for the outbox worker's verdict. */
  working(): void;
  /** Undo arrived too late: the engine already started delivering. */
  undoFailed(): void;
  /** Final, truthful result (sent / queued / failed / uncertain). */
  outcome(outcome: SendOutcome): void;
  /** The message could not be handed to the engine at all. */
  sendFailed(error: unknown): void;
  /** Remove the toast (after a successful undo). */
  dismiss(): void;
  /** A scheduled send was accepted; it will go out at `at` (ISO 8601). */
  scheduled?(at: string): void;
}

export interface PendingSendTimers {
  setInterval: (fn: () => void, ms: number) => unknown;
  clearInterval: (handle: unknown) => void;
  now: () => number;
}

const realTimers: PendingSendTimers = {
  setInterval: (fn, ms) => setInterval(fn, ms),
  clearInterval: (handle) => clearInterval(handle as ReturnType<typeof setInterval>),
  now: () => Date.now(),
};

export interface PendingSendOptions<Payload extends object> {
  /** Account the message was composed from, captured when Send was pressed. */
  accountId: string;
  /** User's undo-send delay in seconds; 0 sends immediately. */
  seconds: number;
  payload: Payload;
  /** Send later: ISO 8601 time. Skips the undo countdown; the engine keeps it in Outbox. */
  scheduleAt?: string;
  send: (
    payload: Payload & { accountId: string; sendDelaySeconds: number; sendAt?: string },
  ) => Promise<
    | {
        outboxId?: string | number;
        /** End of the undo window (ISO 8601), rounded up by the engine. */
        holdUntil?: string | null;
        /** Canonical UTC time a scheduled send goes out. */
        scheduledFor?: string | null;
      }
    | undefined
    | void
  >;
  undo: (args: { accountId: string; id: string | number }) => Promise<{ draftId: string }>;
  fetchOutbox: () => Promise<readonly SendOutboxEntryLike[]>;
  ui: PendingSendUi;
  /** Runs once the engine accepted the message (it consumed the source draft). */
  onQueued?: () => void;
  /** Undo succeeded: reopen the composer on this restored draft. */
  onUndone: (draftId: string) => void;
  onFinished?: (outcome: SendOutcome) => void;
  timers?: PendingSendTimers;
  outcomeTimeoutMs?: number;
}

function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const handle = setTimeout(() => reject(new Error('undo timed out')), ms);
    promise.then(
      (value) => {
        clearTimeout(handle);
        resolve(value);
      },
      (error) => {
        clearTimeout(handle);
        reject(error);
      },
    );
  });
}

/**
 * Hands the message to the engine. Rejects (without touching the UI) when the engine
 * refuses it, so a caller that still has its composer open can keep it for a retry.
 * Resolves once the message is persisted; `done` settles after the countdown/outcome.
 */
export async function startPendingSend<Payload extends object>(
  opts: PendingSendOptions<Payload>,
): Promise<{ done: Promise<void> }> {
  const { accountId, ui } = opts;
  const timers = opts.timers ?? realTimers;
  // Same bounds as the engine (0..60 s).
  const seconds = Math.min(60, Math.max(0, Math.floor(Number(opts.seconds) || 0)));

  if (opts.scheduleAt) {
    const scheduled = await opts.send({
      ...opts.payload,
      accountId,
      sendDelaySeconds: 0,
      sendAt: opts.scheduleAt,
    });
    opts.onQueued?.();
    ui.scheduled?.(scheduled?.scheduledFor ?? opts.scheduleAt);
    opts.onFinished?.({ kind: 'queued' });
    return { done: Promise.resolve() };
  }

  const result = await opts.send({ ...opts.payload, accountId, sendDelaySeconds: seconds });
  opts.onQueued?.();
  const outboxId = result?.outboxId ?? null;

  const finish = async (timeoutMs?: number) => {
    ui.working();
    const outcome = await waitForSendOutcome({
      outboxId,
      fetchEntries: opts.fetchOutbox,
      timeoutMs: timeoutMs ?? opts.outcomeTimeoutMs ?? 8000,
    });
    ui.outcome(outcome);
    opts.onFinished?.(outcome);
  };

  // No delay (or an engine that sent synchronously): report the outcome only.
  if (seconds === 0 || outboxId == null || outboxId === '') {
    return { done: finish() };
  }

  const done = new Promise<void>((resolve) => {
    // The engine's own deadline: it never releases the message before it, so the countdown
    // (which ends here) can never run past the point where Undo stops working. Without one
    // (older engine, mock) fall back to the local delay.
    const engineDeadline = result?.holdUntil ? Date.parse(result.holdUntil) : Number.NaN;
    const deadline = Number.isFinite(engineDeadline)
      ? engineDeadline
      : timers.now() + seconds * 1000;
    let settled = false;
    let handle: unknown;
    const stop = () => {
      settled = true;
      if (handle !== undefined) timers.clearInterval(handle);
    };
    const render = () => {
      const left = Math.max(1, Math.ceil((deadline - timers.now()) / 1000));
      ui.countdown({ secondsLeft: left, onUndo });
    };
    const onUndo = () => {
      if (settled) return;
      stop();
      void (async () => {
        // Undo is idempotent in the engine, so one retry recovers a lost response: it returns
        // the same draft instead of reporting an already-restored message as sent.
        let restoredDraftId: string | null = null;
        for (let attempt = 0; attempt < 2 && restoredDraftId == null; attempt++) {
          try {
            // A hung IPC must not freeze the toast forever.
            restoredDraftId = (
              await withTimeout(
                opts.undo({ accountId, id: outboxId }),
                opts.outcomeTimeoutMs ?? 8000,
              )
            ).draftId;
          } catch {
            // refused (too late) or transport failure; see the retry above
          }
        }
        if (restoredDraftId != null) {
          ui.dismiss();
          try {
            opts.onUndone(restoredDraftId);
          } catch (error) {
            // The message IS restored; a UI failure while reopening it is not an undo failure.
            console.error('Failed to reopen the restored draft:', error);
          }
        } else {
          // The worker already took it: it will be delivered, never twice.
          ui.undoFailed();
          await finish();
        }
        resolve();
      })();
    };
    render();
    handle = timers.setInterval(() => {
      if (settled) return;
      if (timers.now() >= deadline) {
        stop();
        void finish().then(resolve);
        return;
      }
      render();
    }, 1000);
  });
  return { done };
}

/** Fire-and-forget form: a failed hand-off is reported through `ui.sendFailed`. */
export async function runPendingSend<Payload extends object>(
  opts: PendingSendOptions<Payload>,
): Promise<void> {
  let pending: { done: Promise<void> };
  try {
    pending = await startPendingSend(opts);
  } catch (error) {
    opts.ui.sendFailed(error);
    return;
  }
  await pending.done;
}
