/**
 * localStorage mirror of `settings.animations` so the root document can
 * decide html[data-animations] before the async settings query resolves.
 * Must stay in sync with the inline script in app/root.tsx.
 */
export const ANIMATIONS_STORAGE_KEY = 'emayl.animations';

/**
 * Runs before first paint (injected into the server/SSR head, not rendered by
 * React; see app/entry.server.tsx) so the CSS motion kill-switch is set before
 * the async settings query resolves. Must stay in sync with useAnimations.
 */
export const ANIMATIONS_INIT_SCRIPT = `(function(){try{var root=document.documentElement;var reduced=!!(window.matchMedia&&window.matchMedia('(prefers-reduced-motion: reduce)').matches);var stored=null;try{stored=window.localStorage?window.localStorage.getItem('${ANIMATIONS_STORAGE_KEY}'):null;}catch(e){}root.dataset.animations=!reduced&&stored!=='false'?'true':'false';}catch(e){}})();`;

export function readStoredAnimationsPreference(): boolean | null {
  try {
    if (typeof localStorage === 'undefined') return null;
    const raw = localStorage.getItem(ANIMATIONS_STORAGE_KEY);
    if (raw === 'false') return false;
    if (raw === 'true') return true;
    return null;
  } catch {
    return null;
  }
}

export function writeStoredAnimationsPreference(enabled: boolean) {
  try {
    if (typeof localStorage === 'undefined') return;
    localStorage.setItem(ANIMATIONS_STORAGE_KEY, enabled ? 'true' : 'false');
  } catch {
    // Storage can be unavailable in private/native contexts; the setting
    // still reaches html[data-animations] once settings load.
  }
}

export function resolveAnimationsEnabled(options: {
  configured: boolean | undefined;
  reducedMotion: boolean;
  stored?: boolean | null;
}) {
  const { configured, reducedMotion } = options;
  const stored = options.stored === undefined ? readStoredAnimationsPreference() : options.stored;
  return !reducedMotion && (configured ?? stored ?? true);
}

/**
 * Behavior for programmatic scrolls. The CSS kill-switch cannot reach
 * scrollIntoView({ behavior }), so honor the OS reduced-motion setting and
 * the in-app animations toggle (html[data-animations]) here.
 */
export function scrollBehavior(): ScrollBehavior {
  if (typeof document === 'undefined') return 'auto';
  if (document.documentElement.dataset.animations === 'false') return 'auto';
  if (typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches)
    return 'auto';
  return 'smooth';
}
