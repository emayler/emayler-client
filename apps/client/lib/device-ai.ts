import { useSettings } from '@/hooks/use-settings';
import { isTauri } from '@tauri-apps/api/core';
import { atom, useAtomValue } from 'jotai';
import { localAI } from './local-ai';

// This preference spans mailboxes. The legacy hosted assistant stays disabled.
export const deviceAI = atom<boolean | null>(null);
deviceAI.onMount = (set) => {
  let mounted = true;
  if (!isTauri()) {
    set(false);
    return;
  }
  void localAI<boolean>({ action: 'enabled' }).then(
    (enabled) => {
      if (mounted) set(enabled);
    },
    () => {
      if (mounted) set(false);
    },
  );
  return () => {
    mounted = false;
  };
};

export function useDeviceAI() {
  const {data} = useSettings();
  return useAtomValue(deviceAI) === true && !!data && !data.settings.mailboxAiOff;
}

// Checking the on-device selection never opens the cloud credential store.
export const appleSelected = atom<boolean | null>(null);
appleSelected.onMount = (set) => {
  if (!isTauri()) return;
  let revision = 0;
  const check = () => {
    const request = ++revision;
    void localAI<boolean>({ action: 'appleSelected' }).then(
      (apple) => {
        if (request === revision) set(apple);
      },
      () => {
        if (request === revision) set(null);
      },
    );
  };
  check();
  window.addEventListener('focus', check);
  return () => {
    revision++;
    window.removeEventListener('focus', check);
  };
};
