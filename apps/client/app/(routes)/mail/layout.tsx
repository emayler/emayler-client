import { ThreadDisplayHotkeys } from '@/lib/hotkeys/thread-display-hotkeys';
import { NotificationProvider } from '@/components/sync-bridge';
import { DesktopBridge } from '@/components/desktop-bridge';
import { MailListHotkeys } from '@/lib/hotkeys/mail-list-hotkeys';
import { Outlet } from 'react-router';
import { lazy, Suspense } from 'react';

// The onboarding carousel only matters on first run (returning users never
// open it); keep its dialog code out of the shell bundle and load it after
// first paint. It self-gates on the persisted completion flag.
const OnboardingWrapper = lazy(() =>
  import('@/components/onboarding').then((mod) => ({ default: mod.OnboardingWrapper })),
);

export default function MailLayout() {
  return (
    <>
      <MailListHotkeys />
      <ThreadDisplayHotkeys />
      <div className="h-full w-full min-w-0">
        <Outlet />
      </div>
      <Suspense fallback={null}>
        <OnboardingWrapper />
      </Suspense>
      <NotificationProvider />
      <DesktopBridge />
    </>
  );
}
