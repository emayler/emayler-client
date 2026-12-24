import { createStore } from 'jotai';
import { describe, expect, it, vi } from 'vitest';
import { composeDock, composing, openComposer } from './compose-dock';

vi.mock('sonner', () => ({ toast: { info: vi.fn() } }));

describe('compose dock', () => {
  it('restores the same editor session when Compose is pressed again', () => {
    const store = createStore();
    const seed = { initialTo: 'test@example.test', initialBody: 'Original' };
    store.set(openComposer, seed);
    expect(store.get(composing)).toBe(true);
    store.set(composeDock, { seed, minimized: true });
    store.set(openComposer);
    expect(store.get(composeDock)?.seed).toBe(seed);
    expect(store.get(composeDock)?.minimized).toBe(false);
  });
  it('keeps the current draft when a different draft or mailto link is opened', () => {
    const store = createStore();
    store.set(openComposer, { draftId: 'one' });
    store.set(openComposer, { draftId: 'two' });
    store.set(openComposer, { initialSubject: 'Different' });
    expect(store.get(composeDock)?.seed).toEqual({ draftId: 'one' });
    store.set(composeDock, null);
    expect(store.get(composing)).toBe(false);
    store.set(openComposer, { draftId: 'two' });
    expect(store.get(composeDock)?.seed.draftId).toBe('two');
  });
});
