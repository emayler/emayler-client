import { SmartMail } from './smart-mail';
import {
  buildCategorySearchValue,
  parseCategoryIds,
  serializeCategoryIds,
  toggleCategoryId,
  useCategorySettings,
  useDefaultCategoryId,
} from '@/hooks/use-categories';
import {
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
  type ImperativePanelGroupHandle,
  type ImperativePanelHandle,
} from '@/components/ui/resizable';
import { useCommandPalette } from '../context/command-palette-context';
import {
  lazy,
  Suspense,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';

import { ThreadDisplay } from '@/components/mail/thread-display';
import { useActiveConnection } from '@/hooks/use-connections';

import { useMediaQuery } from '../../hooks/use-media-query';

import { DeleteForeverDialog } from './delete-forever-dialog';
import { EmptyTrash } from './empty-trash';
import { MailTabStrip } from './mail-tabs';
import { ComposeButton, ZenNavigation, ZenBulkActions } from './zen-navigation';
import { useSearchValue } from '@/hooks/use-search-value';
import { MailList } from '@/components/mail/mail-list';
import { UnifiedInboxList } from '@/components/mail/unified-inbox';
import { OutboxPanel } from '@/components/mail/outbox-panel';
import { useHotkeysContext } from 'react-hotkeys-hook';
import { useAiEnabled } from '@/hooks/use-ai-enabled';
// import SelectAllCheckbox from './select-all-checkbox';
import { useNavigate, useParams } from 'react-router';
import { useAnimations } from '@/hooks/use-animations';
import { massSelectAtom, useMail } from '@/components/mail/use-mail';
import { clearBulkSelectionAtom } from './use-mail';
// AI surfaces render nothing while AI is disabled (the default): load
// their chunks only when aiEnabled actually mounts them (below).
const AISidebar = lazy(() => import('@/components/ui/ai-sidebar'));
const AIToggleButton = lazy(() => import('../ai-toggle-button'));
import { TitlebarDragRegion } from '@/components/ui/titlebar-drag-region';
import { useSession } from '@/lib/auth-client';
import { useTrafficLightInset } from '@/hooks/use-traffic-light-inset';

import { cn, FOLDERS } from '@/lib/utils';

import { m } from '@/paraglide/messages';
import { useQueryState } from 'nuqs';
import { useAtom, useSetAtom } from 'jotai';
import { composePane } from '@/lib/compose-dock';
import {
  Bell,
  Check,
  Flag,
  ListChecks,
  ListFilter,
  Mail,
  MailOpen,
  Search,
  Tag,
  User,
  X,
  type LucideIcon,
} from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';

/** `unified` puts every account's inbox in the list; the reader and writing pane stay the same. */
export function MailLayout({ unified = false }: { unified?: boolean }) {
  const params = useParams<{ folder: string }>();
  const folder = params?.folder ?? 'inbox';
  const scheduled = !unified && folder === FOLDERS.SCHEDULED;
  const [mail, setMail] = useMail();
  const [, clearBulkSelection] = useAtom(clearBulkSelectionAtom);
  const navigate = useNavigate();
  const { data: session, isPending } = useSession();
  const prevFolderRef = useRef(folder);
  const { enableScope, disableScope } = useHotkeysContext();
  const { data: activeConnection } = useActiveConnection();
  const aiEnabled = useAiEnabled();
  const { activeFilters, clearAllFilters, removeFilter } = useCommandPalette();
  const [, setIsCommandPaletteOpen] = useQueryState('isCommandPaletteOpen');

  useEffect(() => {
    if (prevFolderRef.current !== folder) {
      if (mail.bulkSelected.length > 0) {
        clearBulkSelection();
      }
      // Folder change clears search/category state (audit R3 P1-2): the
      // inbox category query otherwise intersects empty with the new
      // folder (keyboard g+d/g+t/g+a/g+b landing on empty lists).
      clearAllFilters();
    }
    prevFolderRef.current = folder;
  }, [folder, mail.bulkSelected.length, clearBulkSelection, clearAllFilters]);

  useEffect(() => {
    if (!session?.user && !isPending) {
      navigate('/login');
    }
  }, [session?.user, isPending]);

  // Split view only at >=1024px: at 768-1023 the 224px sidebar leaves the
  // 32% list panel too narrow to read, so those widths use the single-pane
  // list -> full-screen thread flow (R3).
  const isDesktop = useMediaQuery('(min-width: 1024px)');
  const animationsEnabled = useAnimations();

  const [threadId] = useQueryState('threadId');
  const [massSelect, setMassSelect] = useAtom(massSelectAtom);

  // Keep the thread panel / overlay mounted for one panel-token exit
  // transition after the URL clears threadId (M-09). Skips the delay when
  // animations are disabled so reduced motion closes immediately.
  const [lastThreadId, setLastThreadId] = useState<string | null>(null);
  const closingThread = !threadId && lastThreadId !== null && animationsEnabled;
  const threadVisible = !!threadId || closingThread;
  useEffect(() => {
    if (threadId) {
      if (lastThreadId !== threadId) setLastThreadId(threadId);
      return;
    }
    if (!lastThreadId) return;
    if (!animationsEnabled) {
      setLastThreadId(null);
      return;
    }
    const timer = setTimeout(() => setLastThreadId(null), 220);
    return () => clearTimeout(timer);
  }, [threadId, lastThreadId, animationsEnabled]);

  // Split-view sizing is imperative: react-resizable-panels throws
  // ("Previous layout not found for panel index -1") when panels mount or
  // unmount conditionally with declarative constraints. Both panels stay
  // mounted; the thread panel collapses/expands and the group layout is set
  // explicitly (list ~32% / reading ~68% of the content area).
  const panelGroupRef = useRef<ImperativePanelGroupHandle>(null);
  const threadPanelRef = useRef<ImperativePanelHandle>(null);

  // The reader pane is always there on a wide window, open mail or not.
  const splitOpen = isDesktop;
  useLayoutEffect(() => {
    if (splitOpen) {
      // Single layout authority (audit R2 P1-1): expand()+setLayout() in
      // the same tick made the group warn "Invalid layout total size".
      panelGroupRef.current?.setLayout([32, 68]);
    } else {
      threadPanelRef.current?.collapse();
    }
  }, [splitOpen]);

  // The writing window sits exactly over the reading pane, so it follows that pane's edges.
  const readerRef = useRef<HTMLDivElement>(null);
  const setComposePane = useSetAtom(composePane);
  useLayoutEffect(() => {
    const pane = readerRef.current;
    if (!pane || !splitOpen) return;
    const { style } = document.documentElement;
    const measure = () => {
      const rect = pane.getBoundingClientRect();
      style.setProperty('--pane-left', `${rect.left}px`);
      style.setProperty('--pane-top', `${rect.top}px`);
      style.setProperty('--pane-width', `${rect.width}px`);
      style.setProperty('--pane-height', `${rect.height}px`);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(pane);
    measure();
    setComposePane(true);
    return () => {
      observer.disconnect();
      setComposePane(false);
    };
  }, [splitOpen, setComposePane]);

  useEffect(() => {
    if (threadId) {
      enableScope('thread-display');
      disableScope('mail-list');
    } else {
      enableScope('mail-list');
      disableScope('thread-display');
    }

    return () => {
      disableScope('thread-display');
      disableScope('mail-list');
    };
  }, [threadId, enableScope, disableScope]);

  // The mail-list scope follows the route/thread state above, never the
  // mouse: mouse-leave used to disable it, so j/k were dead until the
  // pointer happened to re-enter the list panel. Text fields and dialogs
  // are already excluded by react-hotkeys-hook's form-tag filtering and
  // the command-palette `enabled` flags in use-mail-navigation.
  const needsTrafficLightInset = useTrafficLightInset();
  const [smartSlot, setSmartSlot] = useState<HTMLElement | null>(null);
  const hasCategories =
    !unified &&
    folder === 'inbox' &&
    (activeConnection?.providerId === 'google' || activeConnection?.providerId === 'imap');

  // Add mailto protocol handler registration
  useEffect(() => {
    // Register as a mailto protocol handler if browser supports it
    if (typeof window !== 'undefined' && 'registerProtocolHandler' in navigator) {
      try {
        // Register the mailto protocol handler
        // When a user clicks a mailto: link, it will be passed to our dedicated handler
        // which will:
        // 1. Parse the mailto URL to extract email, subject and body
        // 2. Create a draft with these values
        // 3. Redirect to the compose page with just the draft ID
        // This ensures we don't keep the email content in the URL
        navigator.registerProtocolHandler('mailto', `/mail/compose?to=%s`);
      } catch (error) {
        console.error('Failed to register protocol handler:', error);
      }
    }
  }, []);

  return (
      <div className="relative z-content flex h-full flex-col bg-transparent p-0">
        <TitlebarDragRegion className="absolute inset-x-0 top-0 z-chrome h-2" />
        <MailTabStrip />
        <DeleteForeverDialog />
        <ResizablePanelGroup
          ref={panelGroupRef}
          direction="horizontal"
          className="relative min-h-0 flex-1 overflow-hidden"
        >
          <ResizablePanel
            defaultSize={100}
            minSize={25}
            className={cn(
              'bg-list h-full min-w-0 overflow-hidden',
              // Desktop split view (classic shell): the list STAYS visible when
              // a thread opens; the thread renders in the sibling panel. Below
              // lg the full-screen overlay below covers the thread instead.
              !isDesktop && threadId && 'pointer-events-none absolute inset-0 z-behind opacity-0',
            )}
            inert={!isDesktop && !!threadId}
          >
            <div className="flex h-full w-full flex-col">
              <div
                className={cn(
                  'sticky top-0 z-sticky-raised px-5 pb-2.5 max-md:px-4',
                )}
              >
                {/* Below the sidebar breakpoint the sidebar's own 52px
                    title strip is hidden, so in the native macOS shell
                    this drag strip grows to clear the traffic lights. */}
                <TitlebarDragRegion
                  className={cn(
                    '-mx-5 w-auto transition-[height] duration-(--motion-duration-panel) ease-emayl',
                    needsTrafficLightInset ? 'h-9' : 'h-2',
                  )}
                />
                {!unified && mail.bulkSelected.length > 0 ? (
                  <div className="flex h-[43px] items-center gap-1">
                    <button
                      type="button"
                      aria-label={m['common.actions.exitSelectionModeEsc']()}
                      title={m['common.actions.exitSelectionModeEsc']()}
                      onClick={() => {
                        setMail({ ...mail, bulkSelected: [] });
                        setMassSelect(false);
                      }}
                      className={headerButton}
                    >
                      <X strokeWidth={1.8} />
                    </button>
                    <ZenBulkActions />
                  </div>
                ) : (
                  <div className="flex h-[43px] items-center gap-0.5">
                    <ZenNavigation />
                    <div className="mr-auto flex min-w-0 items-center gap-1">
                      <ComposeButton />
                    </div>
                    {!unified && !scheduled && (
                      <>
                        {/* The smart views menu is drawn here by SmartMail, which owns it. */}
                        <span ref={setSmartSlot} className="contents" />
                        <button
                          type="button"
                          aria-label={m['common.searchBar.search']()}
                          title={m['common.searchBar.search']()}
                          onClick={() => setIsCommandPaletteOpen('search')}
                          className={headerButton}
                        >
                          <Search strokeWidth={1.8} />
                        </button>
                        <FilterMenu
                          categories={hasCategories}
                          selecting={massSelect}
                          onSelect={() => setMassSelect((v) => !v)}
                        />
                      </>
                    )}
                  </div>
                )}
                {!unified && folder === FOLDERS.BIN && <EmptyTrash />}
                {!unified && (activeFilters.length > 0 || hasCategories) && (
                  <div className="flex flex-wrap gap-1.5 empty:hidden">
                    {hasCategories && <CategoryChips />}
                    {activeFilters.map((filter) => (
                      <FilterChip
                        key={filter.id}
                        label={filter.display}
                        onRemove={() => removeFilter(filter.id)}
                      />
                    ))}
                  </div>
                )}
              </div>

              <div className="relative z-raised flex min-h-0 flex-1 flex-col overflow-hidden pt-0">
                <OutboxPanel scheduled={scheduled} />
                {/* Stacks below the OutboxPanel section (z-sticky-raised):
                    the pane-enter transform makes this a stacking context
                    that painted over the outbox banner in Drafts. */}
                {!scheduled && <div className="pane-enter relative z-raised min-h-[136px] flex-1 overflow-hidden">
                  {unified ? (
                    <UnifiedInboxList isDesktop={isDesktop} />
                  ) : (
                    <SmartMail menuSlot={smartSlot}>
                      <MailList />
                    </SmartMail>
                  )}
                </div>}
              </div>
            </div>
          </ResizablePanel>

          <ResizableHandle
            className={cn(
              'hidden w-px shrink-0 bg-transparent',
              splitOpen && 'md:block',
            )}
          />

          {/* Always mounted (collapsed when no thread): conditional mounts
              crash react-resizable-panels' layout bookkeeping. */}
          <ResizablePanel
            ref={threadPanelRef}
            collapsible
            collapsedSize={0}
            className={cn(
              'bg-background relative z-sticky h-full min-w-0 overflow-hidden transition-opacity duration-(--motion-duration-panel) ease-emayl',
              closingThread && 'pointer-events-none opacity-0',
            )}
            minSize={30}
          >
            <div ref={readerRef} className="relative h-full flex-1">
              {/* A new key on close, so the empty pane does not keep the last mail. */}
              {isDesktop ? <ThreadDisplay key={threadVisible ? 'open' : 'empty'} /> : null}
            </div>
          </ResizablePanel>

          {/* Mobile / tablet single-pane Thread View */}
          {!isDesktop && threadVisible && (
            <div
              data-thread-exiting={closingThread ? 'true' : undefined}
              className={cn(
                'bg-panelLight dark:bg-panelDark absolute inset-0 z-overlay transition-[transform,opacity] duration-(--motion-duration-panel) ease-emayl',
                closingThread && 'pointer-events-none opacity-0 [transform:translateX(24px)]',
              )}
            >
              <div className="flex h-full flex-col">
                <div className="h-full overflow-y-auto outline-none">
                  <ThreadDisplay />
                </div>
              </div>
            </div>
          )}

        </ResizablePanelGroup>
        {/* Both self-gate on the "disable AI" setting; AISidebar also clears stale chat state.
            Mounted OUTSIDE the panel group: group children must be panels/handles only. */}
        {activeConnection?.id && aiEnabled ? (
          <Suspense fallback={null}>
            <AISidebar />
          </Suspense>
        ) : null}
        {activeConnection?.id && aiEnabled ? (
          <Suspense fallback={null}>
            <AIToggleButton />
          </Suspense>
        ) : null}
      </div>
  );
}

const headerButton =
  'flex size-9 shrink-0 items-center justify-center rounded-full outline-none transition-colors hover:bg-surface-hover focus-visible:ring-2 focus-visible:ring-ring data-[state=open]:bg-surface-hover [&_svg]:size-[18px]';

function FilterChip({ label, onRemove }: { label: string; onRemove: () => void }) {
  return (
    <button
      type="button"
      aria-label={m['common.composer.removeAttachment']({ name: label })}
      onClick={onRemove}
      className="bg-selected-row inline-flex h-7 max-w-full items-center gap-1.5 rounded-full px-3 text-sm"
    >
      <span className="truncate">{label}</span>
      <X strokeWidth={1.8} className="size-3.5 shrink-0" />
    </button>
  );
}

function useCategoryFilter() {
  const categories = useMailCategories();
  const defaultId = useDefaultCategoryId();
  const [category, setCategory] = useQueryState('category', { defaultValue: defaultId });
  const [, setSearchValue] = useSearchValue();
  const selected = parseCategoryIds(category);
  const toggle = (id: string) => {
    const next = toggleCategoryId(selected, id);
    setCategory(serializeCategoryIds(next));
    setSearchValue({
      value: buildCategorySearchValue(next, categories),
      highlight: '',
      folder: '',
    });
  };
  return { categories, defaultId, selected, toggle };
}

/** What the inbox is narrowed to, when it is narrowed. */
function CategoryChips() {
  const { categories, defaultId, selected, toggle } = useCategoryFilter();
  return categories
    .filter((item) => item.id !== defaultId && selected.includes(item.id))
    .map((item) => <FilterChip key={item.id} label={item.name} onRemove={() => toggle(item.id)} />);
}

function CategoryItems() {
  const { categories, selected, toggle } = useCategoryFilter();
  return categories.map((item) => (
    <DropdownMenuItem
      key={item.id}
      role="menuitemcheckbox"
      aria-checked={selected.includes(item.id)}
      onSelect={(event) => {
        event.preventDefault();
        toggle(item.id);
      }}
    >
      {item.icon}
      {item.name}
      {selected.includes(item.id) && <Check strokeWidth={1.8} className="ml-auto" />}
    </DropdownMenuItem>
  ));
}

function FilterMenu({
  categories,
  selecting,
  onSelect,
}: {
  categories: boolean;
  selecting: boolean;
  onSelect: () => void;
}) {
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger
        aria-label={m['common.mail.filter']()}
        title={m['common.mail.filter']()}
        className={headerButton}
      >
        <ListFilter strokeWidth={1.8} />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-56">
        {categories && <CategoryItems />}
        <DropdownMenuItem
          role="menuitemcheckbox"
          aria-checked={selecting}
          className={categories ? 'mt-2' : ''}
          onSelect={onSelect}
        >
          <ListChecks strokeWidth={1.8} />
          {m['common.mail.selectEmails']()}
          {selecting && <Check strokeWidth={1.8} className="ml-auto" />}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// Category icons stored on settings are names from this fixed set (the
// contract's category defaults).
const CATEGORY_ICONS: Record<string, LucideIcon> = {
  Lightning: Flag,
  Mail,
  User,
  Tag,
  Bell,
  ScanEye: MailOpen,
};

export const useMailCategories = () =>
  useCategorySettings().map((cat) => {
    const key = `common.mailCategories.${cat.id
      .split(' ')
      .map((w, i) => (i === 0 ? w.toLowerCase() : w))
      .join('')}` as keyof typeof m;
    const Icon = CATEGORY_ICONS[cat.icon ?? ''] ?? Tag;
    return {
      id: cat.id,
      name: typeof m[key] === 'function' ? (m[key] as () => string)() : cat.name,
      searchValue: cat.searchValue,
      icon: <Icon strokeWidth={1.8} />,
    };
  });
