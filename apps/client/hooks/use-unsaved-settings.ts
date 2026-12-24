import { m } from '@/paraglide/messages';
import { toast } from 'sonner';
import { useBlocker } from 'react-router';
import { useEffect } from 'react';

export function useUnsavedSettings(dirty: boolean) {
  const blocker = useBlocker(({ currentLocation, nextLocation }) =>
    dirty && currentLocation.pathname !== nextLocation.pathname);
  useEffect(() => {
    if (blocker.state !== 'blocked') return;
    const id = toast(m['common.settings.leaveUnsaved'](), {
      duration: Infinity,
      action: { label: m['pages.settings.ui.discard'](), onClick: () => blocker.proceed() },
      cancel: { label: m['pages.settings.ui.stay'](), onClick: () => blocker.reset() },
      onDismiss: () => blocker.reset(),
    });
    return () => { toast.dismiss(id); };
  }, [blocker]);
  useEffect(() => {
    if (!dirty) return;
    const warn = (event: BeforeUnloadEvent) => { event.preventDefault(); event.returnValue = ''; };
    window.addEventListener('beforeunload', warn);
    return () => window.removeEventListener('beforeunload', warn);
  }, [dirty]);
}
