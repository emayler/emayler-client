import { useEffect } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';
import { isTauriRuntime } from '@emayl/contract/link';
import { m } from '@/paraglide/messages';
import { useTRPC } from '@/providers/query-provider';
import { MAILBOXES_TOAST_ID, MAILBOXES_WATCH_EVENT, settleMailboxes } from '@/lib/emayler-background';

const POLL_MS = 1500;
/** Gives up (and clears the toast) if the backend never answers or never finishes. */
const MAX_POLLS = 200;

/**
 * Always mounted (not tied to /mail or an active connection): reports the
 * mailboxes an Emayler sign-in saved in the background. Results are read from
 * the backend, so one that finished before this component or its toast existed
 * is still shown, and a poll guarantees the loading toast ends.
 */
export function EmaylerBackgroundBridge() {
  const queryClient = useQueryClient();
  const trpc = useTRPC();
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let stopped = false;
    let timer: ReturnType<typeof setInterval> | undefined;
    let unlisten: (() => void) | undefined;
    let polls = 0;
    let failures = 0;
    let busy = false;
    const changed = () => {
      for (const queryKey of [
        trpc.connections.list.queryKey(),
        trpc.connections.getDefault.queryKey(),
        trpc.mail.syncStatus.queryKey(),
        trpc.mail.listUnifiedInbox.infiniteQueryKey(),
        ['mailbox-details'],
      ]) {
        void queryClient.invalidateQueries({ queryKey });
      }
    };
    const stopPolling = () => {
      if (timer) clearInterval(timer);
      timer = undefined;
    };
    const settle = async () => {
      if (busy || stopped) return;
      busy = true;
      try {
        const { invoke } = await import('@tauri-apps/api/core');
        if (stopped) return;
        // After unmount (logout, reset) a pending status read must not raise toasts or
        // refetch queries for a session that is gone.
        const running = await settleMailboxes({
          status: () => invoke('emayler_background_status'),
          dismiss: (id) => toast.dismiss(id),
          failed: (addresses) => {
            if (!stopped) toast.error(m['common.syncBridge.mailboxesFailed']({ addresses: addresses.join(', ') }));
          },
          changed: () => {
            if (!stopped) changed();
          },
        });
        if (stopped) return;
        failures = 0;
        if (running) watch();
        else stopPolling();
      } catch {
        if (++failures >= 3) {
          toast.dismiss(MAILBOXES_TOAST_ID);
          stopPolling();
        }
      } finally {
        busy = false;
      }
    };
    const watch = () => {
      if (timer || stopped) return;
      polls = 0;
      timer = setInterval(() => {
        if (++polls > MAX_POLLS) {
          toast.dismiss(MAILBOXES_TOAST_ID);
          stopPolling();
          return;
        }
        void settle();
      }, POLL_MS);
    };
    const onWatch = () => {
      watch();
      void settle();
    };
    window.addEventListener(MAILBOXES_WATCH_EVENT, onWatch);
    void settle();
    void import('@tauri-apps/api/event')
      .then(({ listen }) => listen('emayler:mailboxes', () => void settle()))
      .then((off) => {
        if (stopped) off();
        else unlisten = off;
      })
      .catch(() => {
        // The poll still delivers results without the event.
      });
    return () => {
      stopped = true;
      stopPolling();
      window.removeEventListener(MAILBOXES_WATCH_EVENT, onWatch);
      unlisten?.();
    };
  }, [queryClient, trpc]);
  return null;
}
