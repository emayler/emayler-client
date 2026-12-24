import { isTauri } from '@tauri-apps/api/core';

/** True when running in the packaged macOS shell (WKWebView), not a browser. */
export function isMacPlatform(platform: string): boolean {
  return platform.startsWith('Mac');
}

export function isNativeMacOS(): boolean {
  if (typeof navigator === 'undefined') return false;
  return isMacPlatform(navigator.platform) && isTauri();
}

/**
 * The macOS overlay title bar puts the traffic lights over the top-left
 * of the window. That is only a problem when the window itself is the
 * first thing at the top-left: below the sidebar breakpoint the sidebar
 * (which reserves its own 52px strip, app-sidebar.tsx) is hidden, so the
 * first visible header needs the inset instead.
 */
export function trafficLightsNeedInset(
  nativeMac: boolean,
  belowSidebarBreakpoint: boolean,
): boolean {
  return nativeMac && belowSidebarBreakpoint;
}
