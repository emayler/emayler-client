import { mailNavigationCommandAtom } from '@/hooks/use-mail-navigation';
import { enhancedKeyboardShortcuts } from '@/config/shortcuts';
import { useConfirmDeleteForever } from '@/lib/permanent-delete';
import { useOptimisticActions } from '@/hooks/use-optimistic-actions';
import useMoveTo from '@/hooks/driver/use-move-to';
import { useShortcuts } from './use-hotkey-utils';
import { useThread } from '@/hooks/use-threads';
import { useParams } from 'react-router';
import { useQueryState } from 'nuqs';
import { useSetAtom } from 'jotai';

const closeView = (event: KeyboardEvent) => {
  event.preventDefault();
};

export function ThreadDisplayHotkeys() {
  const scope = 'thread-display';
  const [, setMode] = useQueryState('mode');
  const [, setActiveReplyId] = useQueryState('activeReplyId');
  const [openThreadId] = useQueryState('threadId');
  const { data: thread } = useThread(openThreadId);
  const params = useParams<{
    folder: string;
  }>();
  const {
    optimisticDeleteForever,
    optimisticToggleStar,
    optimisticToggleImportant,
    optimisticMarkAsUnread,
  } = useOptimisticActions();
  const confirmDeleteForever = useConfirmDeleteForever();
  const { mutate: moveTo } = useMoveTo();
  const setMailNavigationCommand = useSetAtom(mailNavigationCommandAtom);

  const deleteOpenThread = () => {
    if (!openThreadId) return;
    if (params.folder === 'bin') {
      void confirmDeleteForever(1).then((accepted) => {
        if (!accepted) return;
        optimisticDeleteForever([openThreadId]);
        setMailNavigationCommand('next');
      });
    } else {
      moveTo({
        threadIds: [openThreadId],
        currentFolder: params.folder ?? 'inbox',
        destination: 'bin',
      });
      setMailNavigationCommand('next');
    }
  };

  const handlers = {
    closeView: () => closeView(new KeyboardEvent('keydown', { key: 'Escape' })),
    reply: () => {
      setMode('reply');
      setActiveReplyId(thread?.latest?.id ?? '');
    },
    forward: () => {
      setMode('forward');
      setActiveReplyId(thread?.latest?.id ?? '');
    },
    replyAll: () => {
      setMode('replyAll');
      setActiveReplyId(thread?.latest?.id ?? '');
    },
    delete: deleteOpenThread,
    // These mirror the mail-list keys (e/d/s/i/u) acting on the thread
    // open in the pane. The mail-list scope is disabled while a thread
    // is open, so without thread-scope bindings they were dead keys
    // whenever focus sat in the thread pane (Gmail acts on the open
    // thread). react-hotkeys-hook still ignores form fields, so
    // typing e.g. "e" in the reply composer or notes never fires them.
    archiveThread: () => {
      if (!openThreadId) return;
      moveTo({
        threadIds: [openThreadId],
        currentFolder: params.folder ?? 'inbox',
        destination: 'archive',
      });
      setMailNavigationCommand('next');
    },
    deleteThread: deleteOpenThread,
    starThread: () => {
      if (!openThreadId) return;
      const starred = thread?.latest?.tags?.some((tag) => tag.id === 'STARRED') ?? false;
      optimisticToggleStar([openThreadId], !starred);
    },
    importantThread: () => {
      if (!openThreadId) return;
      const important = thread?.latest?.tags?.some((tag) => tag.name === 'IMPORTANT') ?? false;
      optimisticToggleImportant([openThreadId], !important);
    },
    unreadThread: () => {
      if (!openThreadId) return;
      optimisticMarkAsUnread([openThreadId]);
    },
  };

  const threadDisplayShortcuts = enhancedKeyboardShortcuts.filter(
    (shortcut) => shortcut.scope === scope,
  );

  // Rows are role="option"; keep thread-scoped shortcuts working while a row is focused.
  useShortcuts(threadDisplayShortcuts, handlers, { scope, enableOnFormTags: ['option'] });

  return null;
}
