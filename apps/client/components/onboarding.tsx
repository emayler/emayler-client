import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';
import {
  completeOnboarding,
  hasCompletedOnboarding,
  OPEN_ADD_CONNECTION_EVENT,
  peekAddConnectionRequest,
  shouldShowOnboarding,
} from '@/lib/first-run';
import { Button } from '@/components/ui/button';
import { Inbox, LockKeyhole, WifiOff } from 'lucide-react';
import { useState, useEffect } from 'react';
import { m } from '@/paraglide/messages';

/** One welcome sheet: what the app does, then a button. */
export function OnboardingDialog({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const points = [
    [Inbox, m['common.onboarding.step2Title'](), m['common.onboarding.step2Description']()],
    [WifiOff, m['common.onboarding.step3Title'](), m['common.onboarding.step3Description']()],
    [LockKeyhole, m['common.onboarding.step5Title'](), m['common.onboarding.step5Description']()],
  ] as const;
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] overflow-y-auto">
        <DialogTitle className="text-[26px]">{m['common.onboarding.step1Title']()}</DialogTitle>
        <DialogDescription className="mt-2">
          {m['common.onboarding.step1Description']()}
        </DialogDescription>
        <ul className="my-7 space-y-5">
          {points.map(([Icon, title, text]) => (
            <li key={title} className="flex gap-4">
              <Icon aria-hidden strokeWidth={1.8} className="mt-0.5 size-5 shrink-0" />
              <div className="text-[15px]">
                <p className="font-semibold">{title}</p>
                <p className="text-muted-foreground mt-0.5">{text}</p>
              </div>
            </li>
          ))}
        </ul>
        <Button
          className="h-12 w-full text-[15px] font-semibold"
          onClick={() => onOpenChange(false)}
        >
          {m['common.onboarding.getStarted']()}
        </Button>
      </DialogContent>
    </Dialog>
  );
}

export function OnboardingWrapper() {
  const [showOnboarding, setShowOnboarding] = useState(false);

  useEffect(() => {
    // Never alongside the connection dialog: suppress the carousel when
    // onboarding is already saved as completed (returning users) or when
    // a connection request is pending (first-run login setup). Recording
    // a connection request also saves completion, so cancelling the
    // connection dialog cannot make the carousel appear afterwards.
    setShowOnboarding(
      shouldShowOnboarding({
        completed: hasCompletedOnboarding(),
        pendingAddConnection: peekAddConnectionRequest() !== null,
      }),
    );
    // A connection requested while the carousel is open (in-page event)
    // closes it immediately — the two dialogs never overlap.
    const onConnectionRequest = () => {
      completeOnboarding();
      setShowOnboarding(false);
    };
    window.addEventListener(OPEN_ADD_CONNECTION_EVENT, onConnectionRequest);
    return () => window.removeEventListener(OPEN_ADD_CONNECTION_EVENT, onConnectionRequest);
  }, []);

  const handleOpenChange = (open: boolean) => {
    if (!open) {
      completeOnboarding();
    }
    setShowOnboarding(open);
  };

  return <OnboardingDialog open={showOnboarding} onOpenChange={handleOpenChange} />;
}
