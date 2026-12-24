import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  ANIMATIONS_INIT_SCRIPT,
  ANIMATIONS_STORAGE_KEY,
  readStoredAnimationsPreference,
  resolveAnimationsEnabled,
  writeStoredAnimationsPreference,
} from './motion-preference';

afterEach(() => vi.unstubAllGlobals());

describe('animation preference mirror', () => {
  it('resolves configured settings before the stored mirror and defaults on', () => {
    expect(resolveAnimationsEnabled({ configured: true, reducedMotion: false, stored: false })).toBe(true);
    expect(resolveAnimationsEnabled({ configured: false, reducedMotion: false, stored: true })).toBe(false);
    expect(resolveAnimationsEnabled({ configured: undefined, reducedMotion: false, stored: false })).toBe(false);
    expect(resolveAnimationsEnabled({ configured: undefined, reducedMotion: false, stored: null })).toBe(true);
    expect(resolveAnimationsEnabled({ configured: true, reducedMotion: true, stored: true })).toBe(false);
  });

  it('reads and writes the localStorage mirror safely', () => {
    const store = new Map<string, string>();
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => void store.set(key, value),
    });
    expect(readStoredAnimationsPreference()).toBeNull();
    writeStoredAnimationsPreference(false);
    expect(store.get(ANIMATIONS_STORAGE_KEY)).toBe('false');
    expect(readStoredAnimationsPreference()).toBe(false);
    writeStoredAnimationsPreference(true);
    expect(readStoredAnimationsPreference()).toBe(true);
  });

  it('embeds the storage key and reduced-motion check in the before-paint script', () => {
    expect(ANIMATIONS_INIT_SCRIPT).toContain(ANIMATIONS_STORAGE_KEY);
    expect(ANIMATIONS_INIT_SCRIPT).toContain('prefers-reduced-motion: reduce');
    expect(ANIMATIONS_INIT_SCRIPT).toContain('root.dataset.animations');
  });
});
