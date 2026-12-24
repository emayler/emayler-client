import { useOptimisticActions } from '@/hooks/use-optimistic-actions';
import { useCallback, useEffect, useMemo, useRef } from 'react';
import { enhancedKeyboardShortcuts } from '@/config/shortcuts';
import { useMailCategories } from '@/components/mail/mail';
import { useSearchValue } from '@/hooks/use-search-value';
import { useLocation, useParams } from 'react-router';
import { massSelectAtom, useMail } from '@/components/mail/use-mail';
import { useSetAtom } from 'jotai';
import { useShortcuts } from './use-hotkey-utils';
import { useThreads } from '@/hooks/use-threads';
import { useConfirmDeleteForever } from '@/lib/permanent-delete';
import { buildCategorySearchValue, type CategorySetting } from '@/hooks/use-categories';
import { m } from '@/paraglide/messages';
import { useQueryState } from 'nuqs';
import { toast } from 'sonner';

export function MailListHotkeys() {
  const scope = 'mail-list';
  const [mail, setMail] = useMail();
  const [, items] = useThreads();
  const hoveredEmailId = useRef<string | null>(null);
  const categories = useMailCategories();
  const [, setCategory] = useQueryState('category');
  const [, setSearchValue] = useSearchValue();
  const pathname = useLocation().pathname;
  const params = useParams<{ folder: string }>();
  const folder = params?.folder ?? 'inbox';
  const shouldUseHover = mail.bulkSelected.length === 0;

  const {
    optimisticMarkAsRead,
    optimisticMarkAsUnread,
    optimisticMoveThreadsTo,
    optimisticToggleImportant,
    optimisticDeleteThreads,
    optimisticDeleteForever,
    optimisticToggleStar,
  } = useOptimisticActions();
  const confirmDeleteForever = useConfirmDeleteForever();

  useEffect(() => {
    const handleEmailHover = (event: CustomEvent<{ id: string | null }>) => {
      hoveredEmailId.current = event.detail.id;
    };

    window.addEventListener('emailHover', handleEmailHover as EventListener);
    return () => {
      window.removeEventListener('emailHover', handleEmailHover as EventListener);
    };
  }, []);

  const selectAll = useCallback(() => {
    if (mail.bulkSelected.length > 0) {
      setMail((prev) => ({
        ...prev,
        bulkSelected: [],
      }));
    } else if (items.length > 0) {
      const allIds = items.map((item) => item.id);
      setMail((prev) => ({
        ...prev,
        bulkSelected: allIds,
      }));
    } else {
      toast.info(m['common.mail.noEmailsToSelect']());
    }
  }, [items, mail]);

  const markAsRead = useCallback(() => {
    if (shouldUseHover && hoveredEmailId.current) {
      optimisticMarkAsRead([hoveredEmailId.current]);
      return;
    }

    const idsToMark = mail.bulkSelected;
    if (idsToMark.length === 0) {
      toast.info(m['common.mail.noEmailsToSelect']());
      return;
    }

    optimisticMarkAsRead(idsToMark);
  }, [mail.bulkSelected, optimisticMarkAsRead, shouldUseHover]);

  const markAsUnread = useCallback(() => {
    if (shouldUseHover && hoveredEmailId.current) {
      optimisticMarkAsUnread([hoveredEmailId.current]);
      return;
    }

    const idsToMark = mail.bulkSelected;
    if (idsToMark.length === 0) {
      toast.info(m['common.mail.noEmailsToSelect']());
      return;
    }

    optimisticMarkAsUnread(idsToMark);
  }, [mail.bulkSelected, optimisticMarkAsUnread, shouldUseHover]);

  const markAsImportant = useCallback(() => {
    if (shouldUseHover && hoveredEmailId.current) {
      optimisticToggleImportant([hoveredEmailId.current], true);
      return;
    }

    const idsToMark = mail.bulkSelected;
    if (idsToMark.length === 0) {
      toast.info(m['common.mail.noEmailsToSelect']());
      return;
    }

    optimisticToggleImportant(idsToMark, true);
  }, [mail.bulkSelected, optimisticToggleImportant, shouldUseHover]);

  const archiveEmail = useCallback(async () => {
    if (shouldUseHover && hoveredEmailId.current) {
      optimisticMoveThreadsTo([hoveredEmailId.current], folder, 'archive');
      return;
    }

    const idsToArchive = mail.bulkSelected;
    if (idsToArchive.length === 0) {
      toast.info(m['common.mail.noEmailsToSelect']());
      return;
    }

    optimisticMoveThreadsTo(idsToArchive, folder, 'archive');
  }, [mail.bulkSelected, folder, optimisticMoveThreadsTo, shouldUseHover]);

  const bulkArchive = useCallback(() => {
    if (shouldUseHover && hoveredEmailId.current) {
      optimisticMoveThreadsTo([hoveredEmailId.current], folder, 'archive');
      return;
    }

    const idsToArchive = mail.bulkSelected;
    if (idsToArchive.length === 0) {
      toast.info(m['common.mail.noEmailsToSelect']());
      return;
    }

    optimisticMoveThreadsTo(idsToArchive, folder, 'archive');
  }, [mail.bulkSelected, folder, optimisticMoveThreadsTo, shouldUseHover]);

  const bulkDelete = useCallback(() => {
    const idsToDelete =
      shouldUseHover && hoveredEmailId.current ? [hoveredEmailId.current] : mail.bulkSelected;
    if (idsToDelete.length === 0) {
      toast.info(m['common.mail.noEmailsToSelect']());
      return;
    }
    if (folder === 'bin') {
      void confirmDeleteForever(idsToDelete.length).then((accepted) => {
        if (accepted) optimisticDeleteForever(idsToDelete);
      });
      return;
    }
    optimisticDeleteThreads(idsToDelete, folder);
  }, [mail.bulkSelected, folder, optimisticDeleteThreads, optimisticDeleteForever, confirmDeleteForever, shouldUseHover]);

  const bulkStar = useCallback(() => {
    if (shouldUseHover && hoveredEmailId.current) {
      optimisticToggleStar([hoveredEmailId.current], true);
      return;
    }

    const idsToStar = mail.bulkSelected;
    if (idsToStar.length === 0) {
      toast.info(m['common.mail.noEmailsToSelect']());
      return;
    }

    optimisticToggleStar(idsToStar, true);
  }, [mail.bulkSelected, optimisticToggleStar, shouldUseHover]);

  const setMassSelect = useSetAtom(massSelectAtom);
  const exitSelectionMode = useCallback(() => {
    setMail((prev) => ({
      ...prev,
      bulkSelected: [],
    }));
    // Escape fully exits selection mode (like the header esc button):
    // a lingering Select toggle made every later plain click
    // bulk-select instead of opening, even after Escape.
    setMassSelect(false);
  }, [shouldUseHover, setMail, setMassSelect]);

  const switchMailListCategory = useCallback(
    (id: CategorySetting['id']) => {
      if (!pathname.includes('/mail/inbox') || !categories.some((cat) => cat.id === id)) return;
      setCategory(id);
      setSearchValue({
        value: buildCategorySearchValue([id], categories),
        highlight: '',
        folder: '',
      });
    },
    [categories, pathname, setCategory, setSearchValue],
  );

  const handlers = useMemo(
    () => ({
      markAsRead,
      markAsUnread,
      markAsImportant,
      selectAll,
      archiveEmail,
      bulkArchive,
      bulkDelete,
      bulkStar,
      exitSelectionMode,
      showImportant: () => switchMailListCategory('Important'),
      showAllMail: () => switchMailListCategory('All Mail'),
      showPersonal: () => switchMailListCategory('Personal'),
      showUpdates: () => switchMailListCategory('Updates'),
      showPromotions: () => switchMailListCategory('Promotions'),
      showUnread: () => switchMailListCategory('Unread'),
    }),
    [
      switchMailListCategory,
      markAsRead,
      markAsUnread,
      markAsImportant,
      selectAll,
      archiveEmail,
      bulkArchive,
      bulkDelete,
      bulkStar,
      exitSelectionMode,
    ],
  );

  const mailListShortcuts = enhancedKeyboardShortcuts.filter(
    (shortcut) => shortcut.scope === scope,
  );

  // Clicking a row focuses its role="option" element; allow the list's own
  // Escape/bulk hotkeys to keep working while that row is focused.
  useShortcuts(mailListShortcuts, handlers, { scope, enableOnFormTags: ['option'] });

  return null;
}
