import {
  claimAddConnectionEvent,
  completeOnboarding,
  consumeAddConnectionRequest,
  decodeAddConnectionRequest,
  encodeAddConnectionRequest,
  hasCompletedOnboarding,
  ONBOARDING_COMPLETED_KEY,
  OPEN_ADD_CONNECTION_KEY,
  peekAddConnectionRequest,
  requestAddConnection,
  shouldShowOnboarding,
} from './first-run';
import { describe, expect, it } from 'vitest';

function fakeStorage(initial: Record<string, string> = {}) {
  const values = new Map(Object.entries(initial));
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
    removeItem: (key: string) => {
      values.delete(key);
    },
  };
}

const throwingStorage = {
  getItem: () => {
    throw new Error('blocked');
  },
  setItem: () => {
    throw new Error('blocked');
  },
  removeItem: () => {
    throw new Error('blocked');
  },
};

describe('onboarding gating', () => {
  it('shows onboarding only for a first-run user with no pending connection', () => {
    expect(shouldShowOnboarding({ completed: false, pendingAddConnection: false })).toBe(true);
    expect(shouldShowOnboarding({ completed: true, pendingAddConnection: false })).toBe(false);
    expect(shouldShowOnboarding({ completed: false, pendingAddConnection: true })).toBe(false);
    expect(shouldShowOnboarding({ completed: true, pendingAddConnection: true })).toBe(false);
  });

  it('reads only the exact saved completion value', () => {
    expect(hasCompletedOnboarding(fakeStorage({ [ONBOARDING_COMPLETED_KEY]: 'true' }))).toBe(true);
    expect(hasCompletedOnboarding(fakeStorage({ [ONBOARDING_COMPLETED_KEY]: 'false' }))).toBe(
      false,
    );
    expect(hasCompletedOnboarding(fakeStorage())).toBe(false);
    expect(hasCompletedOnboarding(throwingStorage)).toBe(false);
  });

  it('completes onboarding idempotently without throwing on blocked storage', () => {
    const storage = fakeStorage();
    expect(completeOnboarding(storage)).toBe(true);
    expect(hasCompletedOnboarding(storage)).toBe(true);
    expect(completeOnboarding(throwingStorage)).toBe(false);
  });
});

describe('add-connection requests', () => {
  it('encodes preset requests and keeps the legacy generic value', () => {
    expect(encodeAddConnectionRequest({ presetId: 'emayler' })).toBe('preset:emayler');
    expect(encodeAddConnectionRequest({})).toBe('1');
    expect(decodeAddConnectionRequest('1')).toEqual({});
    expect(decodeAddConnectionRequest('preset:emayler')).toEqual({ presetId: 'emayler' });
    expect(decodeAddConnectionRequest('preset:')).toEqual({});
    expect(decodeAddConnectionRequest(null)).toBeNull();
    expect(decodeAddConnectionRequest('')).toBeNull();
  });

  it('requesting a connection marks onboarding completed so the dialogs never overlap', () => {
    const storage = fakeStorage();
    expect(requestAddConnection({ presetId: 'emayler' }, storage)).toBe(true);
    expect(hasCompletedOnboarding(storage)).toBe(true);
    expect(peekAddConnectionRequest(storage)).toEqual({ presetId: 'emayler' });
    // Peek does not consume; the flag survives until a dialog claims it.
    expect(storage.values.get(OPEN_ADD_CONNECTION_KEY)).toBe('preset:emayler');
  });

  it('consumption is single-winner: only the first mounted dialog opens', () => {
    const storage = fakeStorage();
    requestAddConnection({}, storage);
    expect(consumeAddConnectionRequest(storage)).toEqual({});
    expect(consumeAddConnectionRequest(storage)).toBeNull();
    expect(peekAddConnectionRequest(storage)).toBeNull();
  });

  it('a saved request still opens for a returning user with completed onboarding', () => {
    const storage = fakeStorage({ [ONBOARDING_COMPLETED_KEY]: 'true' });
    requestAddConnection({ presetId: 'emayler' }, storage);
    expect(
      shouldShowOnboarding({
        completed: hasCompletedOnboarding(storage),
        pendingAddConnection: peekAddConnectionRequest(storage) !== null,
      }),
    ).toBe(false);
    expect(consumeAddConnectionRequest(storage)).toEqual({ presetId: 'emayler' });
  });

  it('blocked storage degrades to no request instead of throwing', () => {
    expect(requestAddConnection({ presetId: 'emayler' }, throwingStorage)).toBe(false);
    expect(peekAddConnectionRequest(throwingStorage)).toBeNull();
    expect(consumeAddConnectionRequest(throwingStorage)).toBeNull();
  });
});

describe('add-connection event claiming', () => {
  it('claims each dispatched event object exactly once across mounted dialogs', () => {
    const first = new Event('emayl:open-add-connection');
    const second = new Event('emayl:open-add-connection');
    expect(claimAddConnectionEvent(first)).toBe(true);
    expect(claimAddConnectionEvent(first)).toBe(false);
    // A new (later) request is a new event object and opens again.
    expect(claimAddConnectionEvent(second)).toBe(true);
  });
});
