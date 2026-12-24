import { afterEach, describe, expect, it, vi } from 'vitest';
import { applyTheme } from './theme-transition';

function setup(animations = 'true', reduced = false) {
  const root = { dataset: { animations }, style: { viewTransitionName: '' } };
  const start = vi.fn((update: () => void) => {
    update();
    return { finished: Promise.resolve() };
  });
  vi.stubGlobal('document', { documentElement: root, startViewTransition: start });
  vi.stubGlobal('window', { matchMedia: () => ({ matches: reduced }) });
  return { root, start, set: vi.fn() };
}

afterEach(() => vi.unstubAllGlobals());

describe('theme changes', () => {
  it.each([['false', false], ['true', true]] as const)(
    'skips motion with animations=%s and reduced motion=%s',
    (enabled, reduced) => {
      const { start, set } = setup(enabled, reduced);
      applyTheme('dark', 'light', 'light', set);
      expect(start).not.toHaveBeenCalled();
      expect(set).toHaveBeenCalledWith('dark');
    },
  );

  it('saves System without animating an unchanged palette', () => {
    const { start, set } = setup();
    applyTheme('system', 'dark', 'dark', set);
    expect(start).not.toHaveBeenCalled();
    expect(set).toHaveBeenCalledWith('system');
  });

  it('clears the transition name after the change', async () => {
    const { root, start, set } = setup();
    applyTheme('system', 'light', 'dark', set);
    expect(start).toHaveBeenCalledOnce();
    expect(set).toHaveBeenCalledWith('system');
    expect(root.style.viewTransitionName).toBe('theme-transition');
    await Promise.resolve();
    expect(root.style.viewTransitionName).toBe('');
  });

  it('still applies the theme when a snapshot cannot start', () => {
    const { root, start, set } = setup();
    start.mockImplementation(() => { throw new Error('unavailable'); });
    applyTheme('light', 'dark', 'dark', set);
    expect(root.style.viewTransitionName).toBe('');
    expect(set).toHaveBeenCalledWith('light');
  });

  it('skips a running wipe and applies the second theme with its own transition', async () => {
    const root = {
      dataset: { animations: 'true' },
      style: { viewTransitionName: '' },
      classList: { contains: (name: string) => name === 'light' },
    };
    let resolveFirst!: () => void;
    const firstFinished = new Promise<void>((resolve) => { resolveFirst = resolve; });
    const firstTransition = {
      finished: firstFinished,
      skipTransition: vi.fn(() => resolveFirst()),
    };
    let resolveSecond!: () => void;
    const secondFinished = new Promise<void>((resolve) => { resolveSecond = resolve; });
    const start = vi
      .fn()
      .mockImplementationOnce((update: () => void) => {
        update();
        return firstTransition;
      })
      .mockImplementationOnce((update: () => void) => {
        update();
        return { finished: secondFinished, skipTransition: vi.fn() };
      });
    vi.stubGlobal('document', { documentElement: root, startViewTransition: start });
    vi.stubGlobal('window', { matchMedia: () => ({ matches: false }) });
    const set = vi.fn();

    applyTheme('light', 'dark', undefined, set);
    expect(set).toHaveBeenCalledWith('light');
    applyTheme('dark', 'dark', undefined, set);
    expect(firstTransition.skipTransition).toHaveBeenCalledOnce();
    // The queued toggle must not be applied under the first snapshot.
    expect(set).toHaveBeenCalledTimes(1);

    await firstFinished;
    expect(set).toHaveBeenCalledWith('dark');
    expect(start).toHaveBeenCalledTimes(2);
    expect(root.style.viewTransitionName).toBe('theme-transition');

    resolveSecond();
    await secondFinished;
    await Promise.resolve();
    expect(root.style.viewTransitionName).toBe('');
  });
});
