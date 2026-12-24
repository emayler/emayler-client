import { navigationConfig } from '@/config/navigation';
import { atom, useAtom, useAtomValue, useSetAtom } from 'jotai';
import { X } from 'lucide-react';
import { useCallback, useEffect, useRef } from 'react';
import { useNavigate } from 'react-router';

export type MailTab = {
  id: string;
  folder: string;
  threadId: string | null;
  title: string;
};

type TabDestination = { folder: string; threadId: string | null };

export const mailTabsAtom = atom<MailTab[]>([]);
export const activeMailTabIdAtom = atom<string | null>(null);
const mailTabNavigateAtom = atom<TabDestination | null>(null);

function folderTitle(folder: string) {
  const match = navigationConfig.mail.sections
    .flatMap((section) => section.items)
    .find((item) => item.url === `/mail/${folder}`);
  return match?.title ?? folder;
}

/** Adds the conversation as a tab in this window and switches to it. The
 *  page you were on stays as the first tab. Setters come from useSetAtom
 *  because the app mounts a <JotaiProvider>: getDefaultStore writes are
 *  invisible to every component, which made this a silent no-op. */
export function useOpenMailTab() {
  const existing = useAtomValue(mailTabsAtom);
  const setTabs = useSetAtom(mailTabsAtom);
  const setActiveId = useSetAtom(activeMailTabIdAtom);
  const setNavigate = useSetAtom(mailTabNavigateAtom);
  return useCallback(
    (input: {
      currentFolder: string;
      currentThreadId: string | null;
      folder: string;
      threadId: string;
      title: string;
    }) => {
      const opened: MailTab = {
        id: crypto.randomUUID(),
        folder: input.folder,
        threadId: input.threadId,
        title: input.title.trim() || 'Conversation',
      };
      const tabs =
        existing.length === 0
          ? [
              {
                id: crypto.randomUUID(),
                folder: input.currentFolder || 'inbox',
                threadId: input.currentThreadId,
                title: folderTitle(input.currentFolder || 'inbox'),
              },
              opened,
            ]
          : [...existing, opened];
      setTabs(tabs);
      setActiveId(opened.id);
      setNavigate({ folder: opened.folder, threadId: opened.threadId });
    },
    [existing, setTabs, setActiveId, setNavigate],
  );
}

export function MailTabStrip() {
  const navigate = useNavigate();
  const [tabs, setTabs] = useAtom(mailTabsAtom);
  const [activeId, setActiveId] = useAtom(activeMailTabIdAtom);
  const pending = useAtomValue(mailTabNavigateAtom);
  const setNavigate = useSetAtom(mailTabNavigateAtom);

  useEffect(() => {
    if (!pending) return;
    const query = pending.threadId
      ? `?threadId=${encodeURIComponent(pending.threadId)}`
      : '';
    navigate(`/mail/${pending.folder}${query}`);
    setNavigate(null);
  }, [pending, navigate, setNavigate]);

  const activeButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    activeButton.current?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }, [activeId]);

  if (tabs.length === 0) return null;

  const select = (tab: MailTab) => {
    setActiveId(tab.id);
    setNavigate({ folder: tab.folder, threadId: tab.threadId });
  };

  const close = (tab: MailTab) => {
    const index = tabs.findIndex((item) => item.id === tab.id);
    const remaining = tabs.filter((item) => item.id !== tab.id);
    setTabs(remaining);
    if (activeId !== tab.id) return;
    const next = remaining[index] ?? remaining[index - 1];
    if (!next) {
      setActiveId(null);
      return;
    }
    setActiveId(next.id);
    setNavigate({ folder: next.folder, threadId: next.threadId });
  };

  return (
    <div className="flex h-9 shrink-0 items-end gap-1 overflow-x-auto px-2">
      {tabs.map((tab) => {
        const active = tab.id === activeId;
        return (
          <div
            key={tab.id}
            className={`flex h-8 max-w-[220px] shrink-0 items-center gap-1 rounded-t-md px-2 text-sm transition-colors duration-150 ${
              active
                ? 'bg-black/10 text-foreground dark:bg-white/10'
                : 'text-muted-foreground hover:bg-black/5 hover:text-foreground dark:hover:bg-white/5'
            }`}
          >
            <button
              ref={active ? activeButton : undefined}
              type="button"
              aria-current={active ? 'page' : undefined}
              title={tab.title}
              className="h-full min-w-0 flex-1 truncate rounded-sm text-left focus-visible:ring-2 focus-visible:ring-inset"
              onClick={() => select(tab)}
            >
              {tab.title}
            </button>
            <button
              type="button"
              aria-label={`Close ${tab.title}`}
              className="shrink-0 rounded p-1 transition-colors hover:bg-black/10 focus-visible:ring-2 dark:hover:bg-white/10"
              onClick={() => close(tab)}
            >
              <X className="h-3 w-3" />
            </button>
          </div>
        );
      })}
    </div>
  );
}
