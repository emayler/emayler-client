import { flushSync } from 'react-dom';

type ThemeRequest = {
  theme: string;
  resolved: string | undefined;
  system: string | undefined;
  setTheme: (theme: string) => void;
};

let activeTransition: ViewTransition | null = null;
let pendingRequest: ThemeRequest | null = null;

function prefersReducedMotion() {
  return !!window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
}

function currentResolvedTheme(fallback: string | undefined) {
  const classList = document.documentElement.classList;
  if (classList?.contains('dark')) return 'dark';
  if (classList?.contains('light')) return 'light';
  return fallback;
}

function startThemeChange(request: ThemeRequest, resolvedOverride?: string) {
  const root = document.documentElement;
  const resolved = resolvedOverride ?? request.resolved;
  const next = request.theme === 'system' ? request.system : request.theme;
  if (
    !next ||
    next === resolved ||
    !document.startViewTransition ||
    root.dataset.animations !== 'true' ||
    prefersReducedMotion()
  ) {
    request.setTheme(request.theme);
    return;
  }

  root.style.viewTransitionName = 'theme-transition';
  let transition: ViewTransition;
  try {
    transition = document.startViewTransition(() => flushSync(() => request.setTheme(request.theme)));
  } catch {
    root.style.viewTransitionName = '';
    activeTransition = null;
    request.setTheme(request.theme);
    return;
  }
  activeTransition = transition;
  const settle = () => {
    if (activeTransition !== transition) return;
    activeTransition = null;
    root.style.viewTransitionName = '';
    const pending = pendingRequest;
    pendingRequest = null;
    if (pending) {
      // The running wipe already applied the first target, so resolve the
      // current palette from the DOM rather than trusting a stale closure.
      startThemeChange(pending, currentResolvedTheme(pending.resolved));
    }
  };
  void transition.finished.then(settle, settle);
}

export function applyTheme(
  theme: string,
  resolved: string | undefined,
  system: string | undefined,
  setTheme: (theme: string) => void,
) {
  if (activeTransition) {
    // A second toggle during the wipe would be captured under the first
    // snapshot and snap at the end; skip that wipe and queue the latest
    // request so it starts its own transition to the final theme.
    pendingRequest = { theme, resolved, system, setTheme };
    try {
      activeTransition.skipTransition?.();
    } catch {
      activeTransition = null;
      document.documentElement.style.viewTransitionName = '';
      const pending = pendingRequest;
      pendingRequest = null;
      if (pending) startThemeChange(pending, currentResolvedTheme(pending.resolved));
    }
    return;
  }
  startThemeChange({ theme, resolved, system, setTheme });
}
