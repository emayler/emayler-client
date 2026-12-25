import { useEffect } from 'react';
import { useOpenComposer } from '@/lib/compose-dock';
import { useSettings } from '@/hooks/use-settings';
import { useStats } from '@/hooks/use-stats';
import { dockBadgeCount, mailtoComposeSeed, type MailtoDraft } from '@/lib/mailto-seed';
import { isTauriRuntime } from '@emayl/contract/link';

/**
 * Desktop-only glue between the native shell and the mail UI:
 *  - mailto: links the OS opened with OpenMayl pre-fill a composer (never sent),
 *  - File > New Message (⌘N) opens a blank composer,
 *  - the Dock badge shows the unread inbox count.
 */
export function DesktopBridge() {
  const openComposer = useOpenComposer();
  const { data: settings } = useSettings();
  const { data: stats } = useStats();

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let cancelled = false;
    const unlisten: Array<() => void> = [];
    const drain = async () => {
      const { invoke } = await import('@tauri-apps/api/core');
      const drafts = await invoke<MailtoDraft[]>('take_pending_mailto');
      for (const draft of drafts) openComposer(mailtoComposeSeed(draft));
    };
    void (async () => {
      try {
        const { listen } = await import('@tauri-apps/api/event');
        const subs = await Promise.all([
          listen('app:mailto', () => void drain().catch(() => undefined)),
          listen('menu:new-message', () => openComposer()),
        ]);
        if (cancelled) subs.forEach((off) => off());
        else unlisten.push(...subs);
        await drain();
      } catch {
        // Not running inside the native shell.
      }
    })();
    return () => {
      cancelled = true;
      unlisten.forEach((off) => off());
    };
  }, [openComposer]);

  const inboxUnread = stats?.find((s) => s.label?.toLowerCase() === 'inbox')?.count;
  const count = dockBadgeCount({
    inboxUnread,
    folderCounts: settings?.settings.appearance?.folderCounts,
    newMailNotifications: settings?.settings.newMailNotifications,
  });
  useEffect(() => {
    if (!isTauriRuntime()) return;
    void import('@tauri-apps/api/core')
      .then(({ invoke }) => invoke('set_dock_badge', { count }))
      .catch(() => undefined);
  }, [count]);

  return null;
}
