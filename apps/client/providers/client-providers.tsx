import { useWindowZoom } from '@/hooks/use-window-zoom';
import { useKeyboardLayout } from '@/components/keyboard-layout-indicator';
import { LoadingProvider } from '@/components/context/loading-context';
import { NuqsAdapter } from 'nuqs/adapters/react-router/v7';
import { SidebarProvider } from '@/components/ui/sidebar';
import { useAnimations } from '@/hooks/use-animations';
import { useSettings } from '@/hooks/use-settings';
import { writeStoredAnimationsPreference } from '@/lib/motion-preference';
import { Provider as JotaiProvider } from 'jotai';
import { useEffect, useRef, type PropsWithChildren } from 'react';
import { useTheme } from 'next-themes';
import Toaster from '@/components/ui/toast';
import { MotionConfig } from 'motion/react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { ThemeProvider } from 'next-themes';

let applyAppearanceModule: Promise<typeof import('@/lib/mail-appearance-apply')> | null = null;
function loadApplyAppearance() {
  return (applyAppearanceModule ??= import('@/lib/mail-appearance-apply'));
}

import { setMailTimezone } from '@/lib/timezones';
import { EmaylerBackgroundBridge } from '@/components/connection/emayler-background-bridge';
import { ScreenLock } from '@/components/settings/mac-controls';
export function ClientProviders({ children }: PropsWithChildren) {
  const { data } = useSettings();
  useEffect(() => setMailTimezone(data?.settings.timezone), [data?.settings.timezone]);
  useKeyboardLayout();
  useWindowZoom();

  const theme = data?.settings.colorTheme || 'system';
  const animationsEnabled = useAnimations();
  useEffect(() => {
    document.documentElement.dataset.animations = animationsEnabled ? 'true' : 'false';
  }, [animationsEnabled]);
  // Mirror the persisted Animations setting so the inline head script in
  // root.tsx can set html[data-animations] before the async settings query
  // resolves on the next cold load.
  const storedAnimations = data?.settings?.animations;
  useEffect(() => {
    if (storedAnimations === undefined) return;
    writeStoredAnimationsPreference(storedAnimations);
  }, [storedAnimations]);

  // Sidebar frost: mirror the persisted sidebarOpacity preference (0-100,
  // default 50) onto --sidebar-opacity for the clamped per-theme mapping
  // in globals.css. The Appearance slider writes the same variable
  // directly for live preview; saving the setting re-runs this effect
  // with the persisted value via the settings query.
  const appearance = data?.settings.appearance;
  useEffect(() => {
    // mail-appearance-apply pulls the contract zod schema; load it lazily so
    // the schema stays out of the root bundle (see lib/mail-appearance.ts).
    let cancelled = false;
    void loadApplyAppearance()
      .then(({ applyAppearance }) => {
        if (!cancelled) applyAppearance(appearance);
      })
      .catch((error) => console.error('Failed to apply mail appearance:', error));
    return () => {
      cancelled = true;
    };
  }, [appearance]);

  const sidebarOpacity = data?.settings?.sidebarOpacity;
  useEffect(() => {
    const value = sidebarOpacity ?? 50;
    document.documentElement.style.setProperty('--sidebar-opacity', String(value / 100));
  }, [sidebarOpacity]);

  // Dev/browser only: without Tauri there is no macOS vibrancy behind the
  // transparent webview, so html.browser-fallback paints solid stand-ins
  // (globals.css). The packaged app (__TAURI__ present) always shows frost.
  useEffect(() => {
    if (!('__TAURI__' in window) && !('__TAURI_INTERNALS__' in window)) {
      document.documentElement.classList.add('browser-fallback');
    }
  }, []);

  return (
    // Single root tooltip authority (500ms open, 100ms skip): every
    // per-site delayDuration={0} provider/override was removed so
    // tooltips feel native instead of instant-on-hover everywhere.
    <TooltipProvider delayDuration={500} skipDelayDuration={100}>
    <NuqsAdapter>
      <JotaiProvider>
        <ThemeProvider
          attribute="class"
          enableSystem
          disableTransitionOnChange
          defaultTheme={theme}
        >
          <ThemeSettingsSync />
          <SidebarProvider>
            <LoadingProvider>
                <MotionConfig reducedMotion={animationsEnabled ? 'user' : 'always'}>
                  <ScreenLock />
                  <EmaylerBackgroundBridge />
                  {children}
                  <Toaster />
                </MotionConfig>
            </LoadingProvider>
          </SidebarProvider>
        </ThemeProvider>
      </JotaiProvider>
    </NuqsAdapter>
    </TooltipProvider>
  );
}

/// One-time settings->theme sync (audit R3 P1-1): next-themes reads
/// defaultTheme only at mount, so a stored colorTheme loaded async
/// would never apply and localStorage would silently win. Applied
/// exactly once per session when settings first resolve; Appearance
/// staging and the nav toggle own all later changes.
function ThemeSettingsSync() {
  const { data } = useSettings();
  const { theme, setTheme } = useTheme();
  const applied = useRef(false);
  useEffect(() => {
    const stored = data?.settings?.colorTheme;
    if (stored && !applied.current) {
      applied.current = true;
      if (stored !== theme) setTheme(stored);
    }
  }, [data, theme, setTheme]);
  return null;
}
