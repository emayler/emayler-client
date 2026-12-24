import { describe, expect, it } from 'vitest';
import { decideLockKey } from './screen-lock-keys';

const key = (over: Partial<Parameters<typeof decideLockKey>[0]>) =>
  decideLockKey({ locked: false, enabled: true, metaKey: false, ctrlKey: false, shiftKey: false, code: 'KeyA', ...over });

describe('screen lock keyboard policy', () => {
  it('swallows every key while locked, so app hotkeys, the palette and the composer see nothing', () => {
    for (const code of ['KeyC', 'KeyK', 'Escape', 'Enter', 'KeyG']) {
      expect(key({ locked: true, code })).toMatchObject({ swallow: true, lockNow: false });
    }
  });

  it('also cancels ⌘/Ctrl chords while locked', () => {
    expect(key({ locked: true, metaKey: true, code: 'KeyK' }).preventDefault).toBe(true);
    expect(key({ locked: true, ctrlKey: true, code: 'KeyZ' }).preventDefault).toBe(true);
    expect(key({ locked: true, code: 'KeyC' }).preventDefault).toBe(false);
  });

  it('does not unlock or re-lock via ⇧⌘L while already locked', () => {
    expect(key({ locked: true, metaKey: true, shiftKey: true, code: 'KeyL' }).lockNow).toBe(false);
  });

  it('locks on ⇧⌘L only when Screen Lock is enabled', () => {
    const chord = { metaKey: true, shiftKey: true, code: 'KeyL' };
    expect(key(chord)).toEqual({ swallow: true, preventDefault: true, lockNow: true });
    expect(key({ ...chord, enabled: false })).toEqual({ swallow: false, preventDefault: false, lockNow: false });
  });

  it('leaves similar chords alone when unlocked', () => {
    expect(key({ metaKey: true, code: 'KeyL' }).swallow).toBe(false); // ⌘L (palette labels view)
    expect(key({ metaKey: true, shiftKey: true, code: 'KeyF' }).swallow).toBe(false); // clear filters
    expect(key({ shiftKey: true, code: 'KeyL' }).swallow).toBe(false);
    expect(key({ ctrlKey: true, shiftKey: true, code: 'KeyL' }).swallow).toBe(false);
  });
});
