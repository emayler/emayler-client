import { createCoalescedRunner, refreshMailboxQueries } from '@/lib/mail-cache-sync';
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { pruneSettledReadActionsAtom } from '@/store/optimistic-updates';
import { useIsRestoring, useQueryClient } from '@tanstack/react-query';
import { useActiveConnection } from '@/hooks/use-connections';
import { useSearchValue } from '@/hooks/use-search-value';
import useSearchLabels from '@/hooks/use-labels-search';
import { useTRPC } from '@/providers/query-provider';
import { isTauriRuntime } from '@emayl/contract/link';
import { useNavigate } from 'react-router';
import { useSetAtom } from 'jotai';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';
import { authFailureTracker } from '@/lib/auth-failure';

// 10 seconds is appropriate for real-time notifications

/** Max one mailbox-wide refetch (list, counts, drafts, status) per window during sync bursts. */
const MAILBOX_REFRESH_WINDOW_MS = 2000;

/** Focus/mount catch-up is skipped while a list fetch is this recent (matches the list staleTime). */
const LIST_CATCHUP_FRESH_MS = 1000 * 60;

export enum IncomingMessageType {
  UseChatRequest = 'emayl_use_chat_request',
  ChatClear = 'emayl_chat_clear',
  ChatMessages = 'emayl_chat_messages',
  ChatRequestCancel = 'emayl_chat_request_cancel',
  Mail_List = 'emayl_mail_list_threads',
  Mail_Get = 'emayl_mail_get_thread',
  User_Topics = 'emayl_user_topics',
  Mail_SyncStatus = 'emayl_mail_sync_status',
  Mail_Count = 'emayl_mail_count',
}

export enum OutgoingMessageType {
  ChatMessages = 'emayl_chat_messages',
  UseChatResponse = 'emayl_use_chat_response',
  ChatClear = 'emayl_chat_clear',
  Mail_List = 'emayl_mail_list_threads',
  Mail_Get = 'emayl_mail_get_thread',
}

type SyncEventPayload = {
  notify?: boolean;
  level?: string;
  type?: string;
  threadId?: string;
  threadIds?: string[];
  accountId?: string;
  folder?: string;
};

export const NotificationProvider = () => {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const { data: activeConnection } = useActiveConnection();
  const [searchValue] = useSearchValue();
  const { labels } = useSearchLabels();
  const isRestoring = useIsRestoring();
  const pruneSettledReadActions = useSetAtom(pruneSettledReadActionsAtom);
  const navigate = useNavigate();
  const ready = !isRestoring && !!activeConnection?.id;
  useEffect(() => {
    if (!ready || !isTauriRuntime()) return;
    const refreshNames = async () => {
      const { invoke } = await import('@tauri-apps/api/core');
      if (await invoke<boolean>('emayler_sync_names')) {
        await Promise.all([
          queryClient.invalidateQueries({ queryKey: trpc.connections.list.queryKey() }),
          queryClient.invalidateQueries({ queryKey: trpc.connections.getDefault.queryKey() }),
        ]);
      }
    };
    const refresh = () => void refreshNames().catch(() => {
      // Offline or locked profiles keep their cached names.
    });
    refresh();
    window.addEventListener('online', refresh);
    return () => window.removeEventListener('online', refresh);
  }, [ready, queryClient, trpc]);

  const catchUp = useCallback(() => {
    if (!activeConnection?.id || isRestoring) return;
    // Focus/visibility catch-up only: skip when a list was just fetched. Server-driven
    // sync events below use mailboxRefresh instead and always refresh.
    const latestListUpdate = Math.max(
      0,
      ...queryClient
        .getQueryCache()
        .findAll({ queryKey: trpc.mail.listThreads.infiniteQueryKey() })
        .map((query) => query.state.dataUpdatedAt),
      ...queryClient
        .getQueryCache()
        .findAll({ queryKey: trpc.mail.listUnifiedInbox.infiniteQueryKey() })
        .map((query) => query.state.dataUpdatedAt),
    );
    if (Date.now() - latestListUpdate < LIST_CATCHUP_FRESH_MS) return;
    pruneSettledReadActions();
    void queryClient.invalidateQueries({
      queryKey: trpc.mail.listUnifiedInbox.infiniteQueryKey(),
    });
    void refreshMailboxQueries(queryClient, {
      threads: trpc.mail.get.queryKey(),
      lists: trpc.mail.listThreads.infiniteQueryKey(),
      counts: trpc.mail.count.queryKey(),
      draftDetails: trpc.drafts.get.queryKey(),
      draftLists: trpc.drafts.list.queryKey(),
      outbox: trpc.outbox.list.queryKey({ accountId: activeConnection.id }),
      status: trpc.mail.syncStatus.queryKey(),
    });
  }, [activeConnection?.id, isRestoring, pruneSettledReadActions, queryClient, trpc]);

  useEffect(() => {
    catchUp();
    const onVisible = () => {
      if (document.visibilityState === 'visible') catchUp();
    };
    window.addEventListener('focus', catchUp);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      window.removeEventListener('focus', catchUp);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [catchUp]);

  // Mailbox-wide refresh after per-thread pushes, coalesced (see createCoalescedRunner).
  const refreshMailboxRef = useRef(() => {});
  useLayoutEffect(() => {
    refreshMailboxRef.current = () => {
      pruneSettledReadActions();
      void queryClient.invalidateQueries({
        queryKey: trpc.mail.listUnifiedInbox.infiniteQueryKey(),
      });
      const activeId = queryClient.getQueryData<{ id: string }>(
        trpc.connections.getDefault.queryKey(),
      )?.id;
      void refreshMailboxQueries(queryClient, {
        lists: trpc.mail.listThreads.infiniteQueryKey(),
        counts: trpc.mail.count.queryKey(),
        draftDetails: trpc.drafts.get.queryKey(),
        draftLists: trpc.drafts.list.queryKey(),
        outbox: activeId ? trpc.outbox.list.queryKey({ accountId: activeId }) : undefined,
        status: trpc.mail.syncStatus.queryKey(),
      });
    };
  }, [pruneSettledReadActions, queryClient, trpc]);
  const [mailboxRefresh] = useState(() =>
    createCoalescedRunner(() => refreshMailboxRef.current(), MAILBOX_REFRESH_WINDOW_MS),
  );
  useEffect(() => () => mailboxRefresh.cancel(), [mailboxRefresh]);

  // Local-client replacement for the hosted party socket: the Rust shell
  // emits `sync:changed` / `sync:new-mail` Tauri events; outside Tauri this
  // is a no-op and the focus/visibility catch-up above keeps data fresh.
  useEffect(() => {
    if (!isTauriRuntime()) return;

    let unlistenChanged: (() => void) | undefined;
    let unlistenNewMail: (() => void) | undefined;
    let unlistenStatus: (() => void) | undefined;
    let unlistenMenuSettings: (() => void) | undefined;
    const lastNewMailToastAt = new Map<string, number>();
    let cancelled = false;

    const handlePayload = (payload: SyncEventPayload) => {
      try {
        const type = payload?.type;
        if (type === IncomingMessageType.Mail_Get || (payload?.threadId && !type)) {
          const threadId = payload.threadId;
          if (threadId) {
            void queryClient.invalidateQueries({
              queryKey: trpc.mail.get.queryKey({ id: threadId }),
            });
          }
          mailboxRefresh.trigger();
        } else if (type === IncomingMessageType.Mail_Count) {
          void queryClient.invalidateQueries({ queryKey: trpc.mail.count.queryKey() });
        } else if (type === IncomingMessageType.Mail_SyncStatus) {
          void queryClient.invalidateQueries({ queryKey: trpc.mail.syncStatus.queryKey() });
          if (activeConnection?.id) {
            void queryClient.invalidateQueries({
              queryKey: trpc.outbox.list.queryKey({ accountId: activeConnection.id }),
            });
          }
        } else if (type === IncomingMessageType.Mail_List) {
          void queryClient.invalidateQueries({
            queryKey: trpc.mail.listThreads.infiniteQueryKey({
              folder: payload.folder,
              labelIds: labels,
              q: searchValue.value,
            }),
          });
          mailboxRefresh.trigger();
        } else if (type === IncomingMessageType.User_Topics) {
          queryClient.invalidateQueries({
            queryKey: trpc.labels.list.queryKey(),
          });
        } else {
          mailboxRefresh.trigger();
        }
      } catch (error) {
        console.error('error handling sync bridge event', error);
      }
    };

    void (async () => {
      try {
        const { listen } = await import('@tauri-apps/api/event');
        if (cancelled) return;
        unlistenChanged = await listen<SyncEventPayload>('sync:changed', (event) => {
          handlePayload(event.payload);
        });
        unlistenNewMail = await listen<SyncEventPayload>('sync:new-mail', (event) => {
          handlePayload(event.payload);
          mailboxRefresh.trigger();
          const { notify, level, accountId, threadIds = [] } = event.payload;
          if (!notify || !accountId) return;
          const now = Date.now();
          if (now - (lastNewMailToastAt.get(accountId) ?? 0) < 10_000) return;
          lastNewMailToastAt.set(accountId, now);
          toast.success(level === 'important' ? m['common.syncBridge.newImportantMail']()
            : threadIds.length > 1 ? m['common.syncBridge.newMessages']({ count: threadIds.length })
            : m['common.syncBridge.newMail']());
        });
        // Native menu bar (Tauri menu:open-settings): ⌘, from any mail
        // route lands on Settings (which redirects to /settings/general).
        unlistenMenuSettings = await listen('menu:open-settings', () => {
          navigate('/settings');
        });
        unlistenStatus = await listen<{ accountId: string; status: string }>(
          'account:status',
          (event) => {
            const status = event.payload.status;
            // Auth failure must be visible, once per account per failure
            // episode: the sync pass, IDLE and the outbox each report it, so
            // the tracker drops the repeats. The message names the address.
            const accountId = event.payload.accountId;
            if (status === 'authFailed') {
              if (authFailureTracker.shouldNotify(accountId, status)) {
                void (async () => {
                  let address = '';
                  try {
                    const list = await queryClient.fetchQuery(
                      trpc.connections.list.queryOptions(void 0, { staleTime: 1000 * 30 }),
                    );
                    address =
                      list.connections.find((c: { id: string; email?: string }) => c.id === accountId)
                        ?.email ?? '';
                  } catch {
                    // Fall back to the generic wording.
                  }
                  toast.error(
                    address
                      ? m['common.syncBridge.signInFailedFor']({ address })
                      : m['common.syncBridge.signInFailed'](),
                    { id: 'auth-failed:' + accountId },
                  );
                })();
              }
              void queryClient.invalidateQueries({
                queryKey: trpc.connections.list.queryKey(),
              });
              void queryClient.invalidateQueries({
                queryKey: trpc.mail.syncStatus.queryKey(),
              });
            } else if (status === 'outboxDegraded' || status === 'active') {
              authFailureTracker.shouldNotify(accountId, status);
              if (status === 'active') toast.dismiss('auth-failed:' + accountId);
              // Per-entry outbox failures (and their recovery) change the
              // degraded account status; refresh the sync status indicator
              // and that account's outbox so the copy/actions stay live.
              void queryClient.invalidateQueries({
                queryKey: trpc.mail.syncStatus.queryKey(),
              });
              if (event.payload.accountId) {
                void queryClient.invalidateQueries({
                  queryKey: trpc.outbox.list.queryKey({ accountId: event.payload.accountId }),
                });
              }
            }
          },
        );
      } catch (error) {
        console.warn('sync bridge unavailable', error);
      }
    })();

    return () => {
      cancelled = true;
      unlistenChanged?.();
      unlistenNewMail?.();
      unlistenStatus?.();
      unlistenMenuSettings?.();
    };
    // labels/searchValue are read at event time via the latest render's closure;
    // re-subscribing on every search change would churn Tauri listeners.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [catchUp, mailboxRefresh, navigate, queryClient, trpc]);

  return <></>;
};