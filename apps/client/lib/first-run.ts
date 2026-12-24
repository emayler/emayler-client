/**
 * First-run setup coordination: the onboarding carousel and the
 * add-connection dialog must never be open at the same time.
 *
 * Login (and any in-app setup entry point) records an add-connection
 * request here before navigating. Recording a request also marks
 * onboarding completed, so the carousel cannot appear alongside the
 * connection dialog or pop up afterwards when the user cancels the
 * connection flow. Returning users whose onboarding is already saved
 * as completed simply never see the carousel.
 *
 * Storage helpers never throw: a blocked/absent localStorage falls
 * back to "not completed, no pending request".
 */

export const ONBOARDING_COMPLETED_KEY = 'hasCompletedOnboarding';
export const OPEN_ADD_CONNECTION_KEY = 'emayl.open-add-connection';
export const OPEN_ADD_CONNECTION_EVENT = 'emayl:open-add-connection';

export interface AddConnectionRequest {
  /** ImapPreset id to open directly (e.g. 'emayler'); omitted = generic chooser. */
  presetId?: string;
}

type StorageLike = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

function defaultStorage(): StorageLike | null {
  try {
    return typeof window === 'undefined' ? null : window.localStorage;
  } catch {
    return null;
  }
}

function safeGet(storage: StorageLike | null | undefined, key: string): string | null {
  try {
    return (storage ?? defaultStorage())?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

function safeSet(storage: StorageLike | null | undefined, key: string, value: string): boolean {
  try {
    const target = storage ?? defaultStorage();
    if (!target) return false;
    target.setItem(key, value);
    return true;
  } catch {
    return false;
  }
}

function safeRemove(storage: StorageLike | null | undefined, key: string): void {
  try {
    (storage ?? defaultStorage())?.removeItem(key);
  } catch {
    // storage unavailable; nothing to clean up
  }
}

/** Encoded flag values. '1' is the legacy generic request. */
export function encodeAddConnectionRequest(request: AddConnectionRequest): string {
  return request.presetId ? `preset:${request.presetId}` : '1';
}

export function decodeAddConnectionRequest(raw: string | null): AddConnectionRequest | null {
  if (!raw) return null;
  if (raw.startsWith('preset:')) {
    const presetId = raw.slice('preset:'.length).trim();
    return presetId ? { presetId } : {};
  }
  // '1' (legacy) and any other non-empty value open the generic chooser.
  return {};
}

export function hasCompletedOnboarding(storage?: StorageLike): boolean {
  return safeGet(storage, ONBOARDING_COMPLETED_KEY) === 'true';
}

export function completeOnboarding(storage?: StorageLike): boolean {
  return safeSet(storage, ONBOARDING_COMPLETED_KEY, 'true');
}

/**
 * The single gating rule for the onboarding carousel: show it only for
 * a first-run user who has not already asked to connect an account.
 */
export function shouldShowOnboarding(input: {
  completed: boolean;
  pendingAddConnection: boolean;
}): boolean {
  return !input.completed && !input.pendingAddConnection;
}

/** Look at the pending request without consuming it. */
export function peekAddConnectionRequest(storage?: StorageLike): AddConnectionRequest | null {
  return decodeAddConnectionRequest(safeGet(storage, OPEN_ADD_CONNECTION_KEY));
}

/** Read and clear the pending request. Only the first caller wins. */
export function consumeAddConnectionRequest(storage?: StorageLike): AddConnectionRequest | null {
  const raw = safeGet(storage, OPEN_ADD_CONNECTION_KEY);
  if (raw !== null) safeRemove(storage, OPEN_ADD_CONNECTION_KEY);
  return decodeAddConnectionRequest(raw);
}

/**
 * Record a connection request for the next mail-layout mount. Marks
 * onboarding completed first so the carousel can never overlap the
 * connection dialog (including when the user later cancels it, and
 * regardless of which component mounts its effects first).
 * Returns false when storage is unavailable (the request was not saved).
 */
export function requestAddConnection(
  request: AddConnectionRequest = {},
  storage?: StorageLike,
): boolean {
  completeOnboarding(storage);
  return safeSet(storage, OPEN_ADD_CONNECTION_KEY, encodeAddConnectionRequest(request));
}

/** In-page variant: record the request, then notify mounted dialogs. */
export function dispatchAddConnectionRequest(
  request: AddConnectionRequest = {},
  storage?: StorageLike,
): boolean {
  const saved = requestAddConnection(request, storage);
  try {
    if (typeof window !== 'undefined') {
      window.dispatchEvent(new CustomEvent(OPEN_ADD_CONNECTION_EVENT, { detail: request }));
    }
  } catch {
    // event delivery is best-effort; the stored flag covers remounts
  }
  return saved;
}

/**
 * Several AddConnectionDialog instances can be mounted at once (nav
 * user, settings). A single dispatched event object must open only
 * one of them: the first handler to claim the event wins.
 */
const claimedEvents = new WeakSet<object>();

export function claimAddConnectionEvent(event: object): boolean {
  if (claimedEvents.has(event)) return false;
  claimedEvents.add(event);
  return true;
}
