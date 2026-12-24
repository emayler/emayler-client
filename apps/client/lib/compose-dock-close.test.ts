import { createStore } from 'jotai';
import { describe, expect, it, vi } from 'vitest';
import {
  closeComposer,
  composerSaveAndClose,
  composeDock,
  composing,
  openComposer,
} from './compose-dock';

vi.mock('sonner', () => ({ toast: { info: vi.fn() } }));

describe('closeComposer', () => {
  it('clears the dock so the open composer unmounts', async () => {
    const store = createStore();
    store.set(openComposer, { draftId: 'draft-1', initialSubject: 'Unsaved draft' });
    expect(store.get(composing)).toBe(true);

    await expect(store.set(closeComposer)).resolves.toBe(true);
    expect(store.get(composeDock)).toBeNull();
    expect(store.get(composing)).toBe(false);
  });

  it('lets a fresh composer open after the previous one was closed', async () => {
    const store = createStore();
    store.set(openComposer, { draftId: 'draft-1' });
    await store.set(closeComposer);
    store.set(openComposer, { draftId: 'draft-2' });
    expect(store.get(composeDock)?.seed.draftId).toBe('draft-2');
  });

  it('awaits the registered save-and-close promise before clearing the dock', async () => {
    const store = createStore();
    store.set(openComposer, { draftId: 'draft-1' });
    let resolveSave!: (ok: boolean) => void;
    const savePromise = new Promise<boolean>((resolve) => {
      resolveSave = resolve;
    });
    const handler = vi.fn(() => savePromise);
    store.set(composerSaveAndClose, { handler });

    const closing = store.set(closeComposer);
    await Promise.resolve();
    expect(handler).toHaveBeenCalledTimes(1);
    expect(store.get(composeDock)).not.toBeNull();
    expect(store.get(composing)).toBe(true);

    resolveSave(true);
    await expect(closing).resolves.toBe(true);
    expect(store.get(composeDock)).toBeNull();
  });

  it('keeps the dock open and resolves false when the save fails', async () => {
    const store = createStore();
    store.set(openComposer, { draftId: 'draft-1' });
    const handler = vi.fn(async () => false);
    store.set(composerSaveAndClose, { handler });

    await expect(store.set(closeComposer)).resolves.toBe(false);
    expect(handler).toHaveBeenCalledTimes(1);
    expect(store.get(composeDock)?.seed.draftId).toBe('draft-1');
    expect(store.get(composing)).toBe(true);
  });
});
