import { useActiveConnection } from '@/hooks/use-connections';
import { useMailTimezone } from '@/lib/timezones';
import { useAnimations } from '@/hooks/use-animations';
import { mailboxSyncView } from '@/lib/mailbox-sync-view';
import {
  mailboxSyncBannerVisibleAtom,
  shouldShowMailboxSyncBanner,
} from '@/lib/mailbox-sync-banner';
import { useTRPC } from '@/providers/query-provider';
import { useQuery } from '@tanstack/react-query';
import { useSetAtom } from 'jotai';
import { SyncButton } from '@/components/settings/mailbox-actions';
import { useEffect, useState } from 'react';
import { cn } from '@/lib/utils';
import { m } from '@/paraglide/messages';

/**
 * Floating sync-status pill anchored to the bottom of the mail list panel
 * (the `relative` container in mail.tsx that also wraps the list). It is
 * absolutely positioned, so it never changes list layout and reserves no
 * space when hidden — the normal case renders nothing. `MailList` reads
 * `mailboxSyncBannerVisibleAtom` to add scroll-area bottom padding only
 * while this is visible, keeping the last row reachable above the pill.
 */
export function MailboxSyncStatus() {
  useMailTimezone();
  const [offline, setOffline] = useState(() => typeof navigator !== 'undefined' && navigator.onLine === false);
  useEffect(() => {
    const update = () => setOffline(!navigator.onLine);
    window.addEventListener('online', update);
    window.addEventListener('offline', update);
    return () => {
      window.removeEventListener('online', update);
      window.removeEventListener('offline', update);
    };
  }, []);
  const trpc = useTRPC();
  const { data: connection } = useActiveConnection();
  const animationsEnabled = useAnimations();
  const setBannerVisible = useSetAtom(mailboxSyncBannerVisibleAtom);
  const { data, isError } = useQuery(
    trpc.mail.syncStatus.queryOptions(undefined, {
      enabled: Boolean(connection?.id),
      staleTime: Infinity,
      refetchInterval: false,
    }),
  );
  const current = connection?.id && data ? mailboxSyncView(data) : null;
  const view = current?.outboxOnly ? null : current;
  const show = shouldShowMailboxSyncBanner({
    hasConnection: Boolean(connection?.id),
    hasView: Boolean(view),
    isError: offline || isError,
  });

  useEffect(() => {
    setBannerVisible(show);
    return () => setBannerVisible(false);
  }, [show, setBannerVisible]);

  if (!show) {
    return null;
  }
  const heading = offline ? m['common.mail.offline']() : isError ? m['common.syncStatus.unavailableHeading']() : view!.heading;
  const details = offline ? m['common.mail.offlineDetail']() : isError
    ? m['common.syncStatus.unavailableDetail']()
    : view!.detail;
  return (
    <div
      data-mailbox-sync-banner=""
      className={cn(
        'glass-pop text-muted-foreground absolute inset-x-3 bottom-4 z-local-overlay overflow-hidden rounded-[18px] px-4 py-3 text-sm',
        // Fade/slide in only when animations are on (the global
        // html[data-animations='false'] kill-switch collapses them too).
        animationsEnabled && 'animate-in fade-in-0 slide-in-from-bottom-2',
      )}
      role="status"
      aria-live="polite"
      aria-atomic="true"
      title={details}
    >
      <div
        className={`truncate leading-snug font-semibold text-foreground ${
          isError || view?.attention ? 'text-warning' : ''
        }`}
      >
        {heading}
      </div>
      <div className="mt-0.5 leading-snug">{details}</div>
      {!offline && connection?.id && (isError || view?.attention) && <SyncButton id={connection.id} />}
    </div>
  );
}
