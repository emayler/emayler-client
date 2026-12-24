import { Channel, invoke } from '@tauri-apps/api/core';
import { useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { useNavigate } from 'react-router';
import { ensureLocalProfile } from '@/lib/local-session';
import { authFailureTracker, parseLoginOutcome } from '@/lib/auth-failure';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';
import { MAILBOXES_TOAST_ID, MAILBOXES_WATCH_EVENT } from '@/lib/emayler-background';
import { useTRPC } from '@/providers/query-provider';

export function useEmayler() {
  const [status, setStatus] = useState('');
  const [waiting, setWaiting] = useState(false);
  const [problem, setProblem] = useState('');
  const navigate = useNavigate();
  const queries = useQueryClient();
  const trpc = useTRPC();

  async function connect(expected?: string, done?: () => void, announce = false) {
    setWaiting(true);
    setStatus(m['pages.settings.connections.emayler.openingBrowser']());
    setProblem('');
    try {
      const progress = new Channel<string>();
      progress.onmessage = setStatus;
      const outcome = parseLoginOutcome(
        await invoke<unknown>('emayler_login', { expected: expected ?? null, progress }),
      );
      // A consent that no longer covers a connected mailbox leaves it signed
      // out. Say so once, by address, with a way back in.
      for (const { address, accountId } of outcome.disconnected) {
        authFailureTracker.markNotified(accountId);
        toast.error(m['common.syncBridge.mailboxDisconnected']({ address }), {
          id: 'auth-failed:' + accountId,
          duration: Infinity,
          action: { label: m['common.syncBridge.reconnect'](), onClick: () => void connect(address, undefined, true) },
        });
      }
      if (expected) {
        const reconnected = outcome.id;
        if (reconnected) {
          authFailureTracker.reset(reconnected);
          toast.dismiss('auth-failed:' + reconnected);
        }
      }
      // The first mailbox is saved and the default: open the inbox now. The
      // others finish in the background and are reported by the always-mounted EmaylerBackgroundBridge.
      if (outcome.pending.length) {
        toast.loading(m['common.syncBridge.connectingMore']({ count: outcome.pending.length }), {
          id: MAILBOXES_TOAST_ID,
          // The always-mounted bridge ends it; this is only the backstop.
          duration: 5 * 60_000,
        });
        window.dispatchEvent(new Event(MAILBOXES_WATCH_EVENT));
      }
      setStatus(m['pages.settings.connections.emayler.openingInbox']());
      await ensureLocalProfile(queries);
      localStorage.removeItem('emayler.native');
      // Refresh only what the inbox reads, without waiting for it: everything
      // here is a local read the mounting inbox would otherwise queue behind.
      for (const queryKey of [
        trpc.connections.list.queryKey(),
        trpc.connections.getDefault.queryKey(),
        trpc.settings.get.queryKey(),
        trpc.mail.listThreads.infiniteQueryKey(),
        trpc.mail.listUnifiedInbox.infiniteQueryKey(),
        trpc.mail.count.queryKey(),
        trpc.labels.list.queryKey(),
        trpc.mail.syncStatus.queryKey(),
      ]) {
        void queries.invalidateQueries({ queryKey });
      }
      done?.();
      if (!expected) navigate('/mail/inbox', { replace: true });
    } catch (error) {
      const message = typeof error === 'string' ? error : m['pages.settings.connections.emayler.signInFailed']();
      setProblem(message);
      // The toast that started this has no inline problem text to show it.
      if (announce) toast.error(message);
    } finally {
      setWaiting(false);
    }
  }
  return { connect, waiting, problem, status };
}
