import { NavigationHotkeys } from '@/lib/hotkeys/navigation-hotkeys';
import { GlobalHotkeys } from '@/lib/hotkeys/global-hotkeys';
import { HotkeysProvider } from 'react-hotkeys-hook';
import React from 'react';

interface HotkeyProviderWrapperProps {
  children: React.ReactNode;
}

export function HotkeyProviderWrapper({ children }: HotkeyProviderWrapperProps) {
  return (
    <HotkeysProvider initiallyActiveScopes={['global', 'navigation']}>
      <NavigationHotkeys />
      <GlobalHotkeys />
      {children}
    </HotkeysProvider>
  );
}
