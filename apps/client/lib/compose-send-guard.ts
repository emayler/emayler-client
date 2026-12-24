/**
 * Synchronous re-entry guard for composer sends.
 *
 * A React state flag (`isLoading`) only updates after the next render, so two
 * Cmd+Enter keypresses (or a click + Cmd+Enter) in the same tick both pass a
 * state check and enqueue two sends. This guard is claimed synchronously,
 * before any `await`, so the second entry point is rejected in the same tick.
 */
export interface SendGuard {
  /** Claim the guard. Returns false (without side effects) if already held. */
  tryAcquire: () => boolean;
  /** Release the guard. Safe to call when not held. */
  release: () => void;
  readonly held: boolean;
}

export function createSendGuard(): SendGuard {
  let held = false;
  return {
    get held() {
      return held;
    },
    tryAcquire() {
      if (held) return false;
      held = true;
      return true;
    },
    release() {
      held = false;
    },
  };
}

/**
 * Run `fn` only if the guard is free. The guard is always released when `fn`
 * settles — success, failure (throw), or early return (validation/cancel) —
 * so a failed or canceled send never wedges the composer. Returns whether
 * `fn` ran.
 */
export async function runWithSendGuard(
  guard: SendGuard,
  fn: () => Promise<void>,
): Promise<boolean> {
  if (!guard.tryAcquire()) return false;
  try {
    await fn();
  } finally {
    guard.release();
  }
  return true;
}

/** A draft id only counts if a non-blank string was actually persisted. */
export function persistedDraftId(id: string | null | undefined): string | null {
  return typeof id === 'string' && id.trim().length > 0 ? id : null;
}
