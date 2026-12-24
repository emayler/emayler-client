export type LockKeyInput = {
  /** The window is currently showing the lock. */
  locked: boolean;
  /** The Screen Lock setting is on (otherwise ⇧⌘L is not ours). */
  enabled: boolean;
  metaKey: boolean;
  ctrlKey: boolean;
  shiftKey: boolean;
  code: string;
};

export type LockKeyDecision = {
  /** Stop every other listener (app hotkeys, palette, composer) from seeing the key. */
  swallow: boolean;
  /** Also cancel the browser/webview default (⌘-combos while locked). */
  preventDefault: boolean;
  /** Start the lock now (⇧⌘L while unlocked and the setting is on). */
  lockNow: boolean;
};

/**
 * Keyboard policy for the screen lock, run in the capture phase on window so
 * it sees keys before react-hotkeys, the command palette and the composer.
 * While locked every key is swallowed; while unlocked only ⇧⌘L is taken, and
 * only when the Screen Lock setting is on.
 */
export function decideLockKey(input: LockKeyInput): LockKeyDecision {
  if (input.locked) {
    return {
      swallow: true,
      preventDefault: input.metaKey || input.ctrlKey,
      lockNow: false,
    };
  }
  if (input.enabled && input.metaKey && input.shiftKey && input.code === 'KeyL') {
    return { swallow: true, preventDefault: true, lockNow: true };
  }
  return { swallow: false, preventDefault: false, lockNow: false };
}
