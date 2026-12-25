import { scrollBehavior } from '@/lib/motion-preference';
import { QuickReply, ReplyIntent, ReplyLoading, ThreadAI } from './quick-ai';
import { contextFor } from '@/lib/local-ai';
import {
  Archive,
  Ban,
  ArrowLeft,
  ChevronLeft,
  ChevronRight,
  Ellipsis,
  Flag,
  Forward,
  Inbox,
  MailX,
  Download,
  Printer,
  ReplyAll,
  ShieldAlert,
  Sparkles,
  Star,
  Trash2,
  type LucideIcon,
} from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { TitlebarDragRegion } from '@/components/ui/titlebar-drag-region';

import {
  lazy,
  memo,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  type ComponentProps,
} from 'react';
import { focusedIndexAtom, mailNavigationCommandAtom } from '@/hooks/use-mail-navigation';
import { useOptimisticThreadState } from '@/components/mail/optimistic-thread-state';
import { useOptimisticActions } from '@/hooks/use-optimistic-actions';
import { useHotkeys } from 'react-hotkeys-hook';

import { loadReplyComposer, ThreadDraftCard, useThreadDraftTimeline } from './thread-draft-card';
import { useConfirmDeleteForever } from '@/lib/permanent-delete';
import { type ThreadDestination } from '@/lib/thread-actions';
import { useActiveConnection } from '@/hooks/use-connections';
import { handleUnsubscribe } from '@/lib/email-utils.client';
import { useThread, useThreads } from '@/hooks/use-threads';
import { useAISidebar } from '@/components/ui/ai-sidebar-hooks';
import { ScrollArea } from '@/components/ui/scroll-area';
import { getMailLoadState } from '@/lib/mail-load-state';
import type { ParsedMessage } from '@/types';
import type { ThreadAttachment } from '@/lib/attachments';
import { useAiEnabled } from '@/hooks/use-ai-enabled';
import { MailDisplaySkeleton } from './mail-skeleton';
import { MailLoadError } from './mail-load-error';
import { useTrafficLightInset } from '@/hooks/use-traffic-light-inset';
import { buildPrintDocument, printHtmlDocument } from '@/lib/sandboxed-email';
import { useParams } from 'react-router';

import { NotesPanel } from './note-panel';
import { useOriginalEmail } from './original-email';
import { cn, FOLDERS } from '@/lib/utils';
import { useMine } from '@/components/calendar/answer';
import { settingsProblem, useBlockSender } from '@/lib/mail-settings';
import { m } from '@/paraglide/messages';
import MailDisplay, { printableMessage, ThreadAttachments } from './mail-display';
import { RenderLabels } from './render-labels';
import { useThreadLabels } from '@/hooks/use-labels';
import { Wordmark } from '@/components/ui/wordmark';

import { ensureThreadOpenStarted, markThreadDataReady } from '@/lib/perf';
import { parseAsString, useQueryState, useQueryStates } from 'nuqs';
import { useAtom } from 'jotai';
import { toast } from 'sonner';

// Reply composer pulls in the full email composer (tiptap); load it only when replying.
const LazyReplyCompose = lazy(loadReplyComposer);
// Reserve the mounted composer's height while its chunk loads so opening Reply
// doesn't jump from 160px to 329px (309px composer + 20px container padding).
// Forward adds the Subject and Forwarding rows (69px), so reserve 378px there.
const ReplyComposeFallback = ({ mode }: { mode?: string | null }) => (
  <div
    className={
      mode === 'forward'
        ? 'min-h-[378px] w-full'
        : 'min-h-[309px] w-full'
    }
  >
    <ReplyLoading />
  </div>
);
const ReplyCompose = (props: { messageId?: string }) => {
  const [mode] = useQueryState('mode');
  return (
    <Suspense fallback={<ReplyComposeFallback mode={mode} />}>
      <LazyReplyCompose {...props} />
    </Suspense>
  );
};

const toolButton =
  'flex h-[33px] w-9 shrink-0 items-center justify-center rounded-full outline-none transition-colors hover:bg-surface-hover focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-35 aria-expanded:bg-surface-hover [&_svg]:size-[18px]';

function ToolButton({
  icon: Icon,
  label,
  className,
  iconClassName,
  ...props
}: { icon: LucideIcon; label: string; iconClassName?: string } & ComponentProps<'button'>) {
  return (
    <button type="button" aria-label={label} title={label} className={cn(toolButton, className)} {...props}>
      <Icon strokeWidth={1.8} className={iconClassName} />
    </button>
  );
}

/** Gmail-style categories a mail can carry, said in words beside its labels. */
const CATEGORY_NAMES: Record<string, () => string> = {
  important: m['common.mailCategories.important'],
  promotions: m['common.mailCategories.promotions'],
  personal: m['common.mailCategories.personal'],
  updates: m['common.mailCategories.updates'],
  work: m['common.mailCategories.work'],
  forums: m['common.mailCategories.forums'],
};

function LabelLine({ tags, starred }: { tags: ParsedMessage['tags']; starred: boolean }) {
  const { labels } = useThreadLabels(tags?.map((tag) => tag.id) ?? []);
  const categories = [
    ...new Set(
      (tags ?? [])
        .map((tag) => CATEGORY_NAMES[tag.name.toLowerCase().replace(/^category_/, '')]?.())
        .filter(Boolean),
    ),
  ];
  if (!labels.length && !categories.length && !starred) return null;
  return (
    <div className="text-muted-foreground mb-5 flex flex-wrap items-center gap-3 text-sm">
      {starred && (
        <Star
          aria-label={m['common.mailCategories.starred']()}
          className="size-4 fill-(--mail-accent) text-(--mail-accent)"
        />
      )}
      <RenderLabels labels={labels} count={labels.length} />
      {categories.map((name) => (
        <span key={name}>{name}</span>
      ))}
    </div>
  );
}

export function ThreadDisplay() {
  // The thread renders as a full-window overlay below 1024px (mail.tsx),
  // so in the native macOS shell its header needs the traffic-light
  // inset at the same widths; in split view it starts right of the
  // sidebar and the inset never applies.
  const needsTrafficLightInset = useTrafficLightInset('(max-width: 1023px)');
  const { toggleOpen: toggleAISidebar } = useAISidebar();
  const aiEnabled = useAiEnabled();
  const params = useParams<{ folder: string }>();

  const folder = params?.folder ?? 'inbox';
  const [urlId] = useQueryState('threadId');
  // Keep the last opened thread painted while the panel/overlay plays its
  // exit animation after the URL clears threadId (M-09).
  const [lastUrlId, setLastUrlId] = useState<string | null>(urlId);
  if (urlId && urlId !== lastUrlId) setLastUrlId(urlId);
  const id = urlId ?? lastUrlId;
  const {
    data: emailData,
    isLoading,
    isPending,
    isFetching,
    isError,
    refetch: refetchThread,
    drafts,
  } = useThread(id ?? null);
  const loadState = getMailLoadState({
    hasData: !!emailData?.messages.length || !!drafts.length,
    isPending,
    isFetching,
    isError,
  });
  const draftTimeline = useThreadDraftTimeline(
    id ?? null,
    emailData?.messages,
    drafts as ParsedMessage[],
  );
  const hasThreadData = !!emailData && !isLoading;

  // Perf: covers deep links / back-forward where no click started the measurement.
  useLayoutEffect(() => {
    ensureThreadOpenStarted(id);
  }, [id]);
  useEffect(() => {
    if (id && hasThreadData) markThreadDataReady(id);
  }, [id, hasThreadData]);
  // Warm the lazy reply composer as soon as a thread opens so Reply finds the chunk ready.
  useEffect(() => {
    if (!id) return;
    void loadReplyComposer();
  }, [id]);
  const [, items] = useThreads();

  // Collect all attachments from all messages in the thread. Carry the owning
  // message id so the aggregate download can fetch bodies on demand.
  const allThreadAttachments = useMemo(() => {
    if (!emailData?.messages) return [];
    return emailData.messages.reduce<ThreadAttachment[]>((acc, message) => {
      if (message.attachments && message.attachments.length > 0) {
        acc.push(
          ...message.attachments.map((attachment) => ({
            ...attachment,
            messageId: message.id,
          })),
        );
      }
      return acc;
    }, []);
  }, [emailData?.messages]);

  const [mode, setMode] = useQueryState('mode');
  const [activeReplyId, setActiveReplyId] = useQueryState('activeReplyId');
  // Batched navigation state: prev/next/close clear reply+draft state and
  // switch threads in ONE url commit instead of four sequential setter
  // calls (the sequential updates triggered the startTransition storm).
  const [, setNavState] = useQueryStates({
    threadId: parseAsString,
    mode: parseAsString,
    activeReplyId: parseAsString,
    draftId: parseAsString,
  });

  const [, setFocusedIndex] = useAtom(focusedIndexAtom);
  const currentIndex = items.findIndex((item) => item.id === id);
  const [navigationCommand, setNavigationCommand] = useAtom(mailNavigationCommandAtom);
  const [isCommandPaletteOpen] = useQueryState('isCommandPaletteOpen');

  // Get optimistic state for this thread
  const optimisticState = useOptimisticThreadState(id ?? '');
  const isStarred =
    optimisticState.optimisticStarred ??
    emailData?.latest?.tags?.some((tag) => tag.name === 'STARRED') ??
    false;
  const isImportant =
    optimisticState.optimisticImportant ??
    emailData?.latest?.tags?.some((tag) => tag.name === 'IMPORTANT') ??
    false;

  const handlePrevious = useCallback(() => {
    if (!id || currentIndex <= 0) return;
    if (currentIndex > 0) {
      const prevThread = items[currentIndex - 1];
      if (prevThread) {
        // Clear draft and reply state when navigating to previous thread
        void setNavState({
          mode: null,
          activeReplyId: null,
          draftId: null,
          threadId: prevThread.id,
        });
        setFocusedIndex(currentIndex - 1);
      }
    }
  }, [
    items,
    id,
    currentIndex,
    setNavState,
    setFocusedIndex,
  ]);

  const handleNext = useCallback(() => {
    if (!id || currentIndex < 0 || currentIndex >= items.length - 1) {
      void setNavState({ threadId: null, mode: null, activeReplyId: null, draftId: null });
      return;
    }
    if (currentIndex < items.length - 1) {
      const nextIndex = currentIndex + 1;
      const nextThread = items[nextIndex];
      if (nextThread) {
        void setNavState({
          mode: null,
          activeReplyId: null,
          draftId: null,
          threadId: nextThread.id,
        });
        setFocusedIndex(nextIndex);
      }
    }
  }, [
    items,
    id,
    currentIndex,
    setNavState,
    setFocusedIndex,
  ]);

  const { data: activeConnection } = useActiveConnection();
  const block = useBlockSender(activeConnection?.id);
  const mine = useMine(activeConnection?.id ?? '');
  // The newest message that came from someone else.
  const blockable = emailData?.messages.findLast((message) => message.sender?.email && !message.isDraft && !mine.all.has(message.sender.email.toLowerCase()))?.sender.email;
  const handleUnsubscribeProcess = () => {
    if (!emailData?.latest || !activeConnection) return;
    toast.promise(handleUnsubscribe({ emailData: emailData.latest, account: activeConnection.id }), {
      success: (how) =>
        how === 'opened'
          ? m['common.mailDisplay.unsubscribeOpenSiteDescription']()
          : m['common.threadDisplay.unsubscribedSuccess'](),
      error: m['common.threadDisplay.failedToUnsubscribeToast'](),
    });
  };

  const isInArchive = folder === FOLDERS.ARCHIVE;
  const isInSpam = folder === FOLDERS.SPAM;
  const isInBin = folder === FOLDERS.BIN;
  const handleClose = useCallback(() => {
    void setNavState({ threadId: null, mode: null, activeReplyId: null, draftId: null });
  }, [setNavState]);

  useEffect(() => {
    if (!navigationCommand) return;
    if (navigationCommand === 'next') handleNext();
    else handlePrevious();
    setNavigationCommand(null);
  }, [navigationCommand, handleNext, handlePrevious, setNavigationCommand]);

  const threadHotkeysEnabled = !!id && !isCommandPaletteOpen;
  // A clicked mail row is a role="option" element; react-hotkeys-hook filters
  // hotkeys inside form-like roles unless the role is explicitly allowed (FE-03).
  const hotkeyOptions = {
    scopes: ['thread-display'],
    enabled: threadHotkeysEnabled,
    enableOnFormTags: ['option'] as const,
  };
  // Keyboard next (j / ArrowDown) stays on the last thread instead of
  // closing the pane like the Next button and move actions do at the
  // boundary (mail-list j/k clamp the same way). Key names must be the
  // mapped KeyboardEvent.code values: react-hotkeys-hook matches
  // 'arrowdown', and bare 'down'/'up' bindings never fire at all.
  const handleNextFromKeyboard = useCallback(() => {
    if (!id || currentIndex < 0 || currentIndex >= items.length - 1) return;
    handleNext();
  }, [handleNext, id, currentIndex]);

  useHotkeys('escape', handleClose, {
    ...hotkeyOptions,
    // An open menu or dialog has already used this key press to close itself.
    ignoreEventWhen: (event) => event.defaultPrevented,
  });
  useHotkeys('arrowup', handlePrevious, {
    ...hotkeyOptions,
    preventDefault: true,
  });
  useHotkeys('arrowdown', handleNextFromKeyboard, {
    ...hotkeyOptions,
    preventDefault: true,
  });
  useHotkeys('j', handleNextFromKeyboard, {
    ...hotkeyOptions,
    preventDefault: true,
  });
  useHotkeys('k', handlePrevious, {
    ...hotkeyOptions,
    preventDefault: true,
  });

  const { optimisticMoveThreadsTo, optimisticDeleteForever } = useOptimisticActions();
  const confirmDeleteForever = useConfirmDeleteForever();

  const moveThreadTo = useCallback(
    async (destination: ThreadDestination) => {
      if (!id) return;

      void setNavState({ mode: null, activeReplyId: null, draftId: null });

      optimisticMoveThreadsTo([id], folder, destination);
      handleNext();
    },
    [id, folder, optimisticMoveThreadsTo, handleNext, setNavState],
  );

  const blockSender = async () => {
    if (!block || !blockable) return;
    try {
      await block(blockable);
      if (!isInBin) await moveThreadTo('bin');
      toast.success(m['common.mail.senderBlocked']({ address: blockable }));
    } catch (error) {
      toast.error(settingsProblem(error));
    }
  };

  const deleteForever = useCallback(() => {
    if (!id) return;
    void confirmDeleteForever(1).then((accepted) => {
      if (!accepted) return;
      void setNavState({ mode: null, activeReplyId: null, draftId: null });
      optimisticDeleteForever([id]);
      handleNext();
    });
  }, [id, confirmDeleteForever, optimisticDeleteForever, handleNext, setNavState]);

  const { optimisticToggleStar, optimisticToggleImportant } = useOptimisticActions();

  const handleToggleStar = useCallback(async () => {
    if (!emailData || !id) return;

    const newStarredState = !isStarred;
    optimisticToggleStar([id], newStarredState);
  }, [emailData, id, isStarred, optimisticToggleStar]);

  // Printing shares the escaped-metadata/sanitized-body builder in
  // lib/sandboxed-email.ts; see docs/SECURITY_MODEL.md.
  const original = useOriginalEmail();
  const printThread = async () => {
    try {
      await printHtmlDocument(
        buildPrintDocument({
          title: m['common.threadDisplay.printThreadTitle']({
            subject: emailData?.latest?.subject || m['common.threadDisplay.noSubject'](),
          }),
          messages: (emailData?.messages ?? []).map(printableMessage),
        }),
      );
    } catch (error) {
      console.error('Error printing thread:', error);
      toast.error(m['common.threadDisplay.failedToPrintThread']());
    }
  };

  // Scroll to the active reply composer when it's opened
  useEffect(() => {
    if (mode && activeReplyId) {
      const timeout = setTimeout(() => {
        // Inline composers (replying to an older message) live inside the list: bring them into
        // view. The docked composer for the latest message sits below the list, so instead
        // scroll the message being answered to the bottom, right above it.
        const inline = document.querySelector(`[data-inline-reply="${CSS.escape(activeReplyId)}"]`);
        const target = inline ?? document.getElementById(`thread-message-${activeReplyId}`);
        target?.scrollIntoView({ behavior: scrollBehavior(), block: inline ? 'nearest' : 'end' });
      }, 100); // Short delay to ensure the component is rendered
      return () => clearTimeout(timeout);
    }
  }, [mode, activeReplyId]);

  const latest = emailData?.messages.at(-1);
  const gutter = 'px-[clamp(20px,5vw,75px)]';
  // Below the split view the thread covers the list, so it needs a way back.
  const back = (
    <ToolButton
      icon={ArrowLeft}
      label={m['common.actions.close']()}
      onClick={handleClose}
      className="-ml-2 lg:hidden"
    />
  );
  const answer = (next: 'reply' | 'replyAll' | 'forward') => {
    void setMode(next);
    void setActiveReplyId(latest?.id ?? '');
  };

  return (
    <div
      className={cn(
        'bg-background relative flex h-full flex-col overflow-hidden',
        needsTrafficLightInset ? 'pt-9' : 'pt-2',
      )}
    >
      {!id ? (
        <div className="flex h-full flex-col items-center justify-center gap-5 px-6 text-center">
          <Wordmark className="h-11 w-auto opacity-25" />
          <p className="text-muted-foreground text-[15px]">
            {m['common.threadDisplay.chooseEmail']()}
          </p>
          {aiEnabled && (
            <button
              type="button"
              onClick={toggleAISidebar}
              className="bg-muted hover:bg-accent inline-flex h-10 items-center gap-2 rounded-full px-4 text-sm font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Sparkles strokeWidth={1.8} className="size-4" />
              {m['common.threadDisplay.chat']()}
            </button>
          )}
        </div>
      ) : loadState === 'error' || loadState === 'unavailable' ? (
        <div className={cn('flex min-h-0 flex-1 flex-col', gutter)}>
          <div className="flex h-[43px] items-center">{back}</div>
          <div className="flex flex-1 flex-col justify-center">
            <MailLoadError
              unavailable={loadState === 'unavailable'}
              onRetry={() => void refetchThread()}
            />
          </div>
        </div>
      ) : loadState === 'loading' || !emailData ? (
        <div className={cn('min-h-0 flex-1 overflow-hidden', gutter)}>
          <div className="flex h-[43px] items-center">{back}</div>
          <MailDisplaySkeleton />
        </div>
      ) : (
        <>
          <ThreadAI key={id} context={() => contextFor(emailData.messages)}>
            {(aiButton) => (
              <div className={cn('relative flex shrink-0 items-start gap-4 pb-3', gutter)}>
                <TitlebarDragRegion className="absolute inset-0" />
                <div className="relative flex min-w-0 flex-1 items-start gap-1">
                  {back}
                  <h1
                    title={emailData.latest?.subject}
                    className="line-clamp-4 min-w-0 py-2 text-xl leading-[1.3] font-[650] tracking-[-0.025em] [overflow-wrap:anywhere] select-text"
                  >
                    {emailData.latest?.subject || m['common.threadDisplay.noSubject']()}
                  </h1>
                </div>
                <div className="relative flex h-[43px] shrink-0 items-center gap-2">
                  {aiButton}
                  {/* The tools wait behind the dots until the pointer comes near. */}
                  <div className="relative h-[43px] w-[54px] [@media(hover:none)]:w-auto">
                    <div className="group/tools bg-background absolute top-0 right-0 flex h-[43px] items-center rounded-full border border-(--glass-border) px-2 shadow-(--shadow-pop) [@media(hover:none)]:static">
                      <div className="flex max-w-0 overflow-hidden opacity-0 transition-[max-width,opacity] delay-150 duration-(--motion-duration-panel) ease-emayl group-hover/tools:max-w-48 group-hover/tools:opacity-100 group-hover/tools:delay-0 group-has-[:focus-visible]/tools:max-w-48 group-has-[:focus-visible]/tools:opacity-100 group-has-[[aria-expanded=true]]/tools:max-w-48 group-has-[[aria-expanded=true]]/tools:opacity-100 [@media(hover:none)]:max-w-none [@media(hover:none)]:opacity-100">
                        <NotesPanel threadId={id} className={toolButton} />
                        <ToolButton
                          icon={Star}
                          label={
                            isStarred
                              ? m['common.threadDisplay.unstar']()
                              : m['common.threadDisplay.star']()
                          }
                          aria-pressed={isStarred}
                          onClick={handleToggleStar}
                          iconClassName={
                            isStarred ? 'fill-(--mail-accent) text-(--mail-accent)' : undefined
                          }
                        />
                        {!isInArchive && !isInBin && (
                          <ToolButton
                            icon={Archive}
                            label={m['common.threadDisplay.archive']()}
                            onClick={() => moveThreadTo('archive')}
                          />
                        )}
                        <ToolButton
                          icon={Trash2}
                          label={
                            isInBin
                              ? m['common.mail.deleteFromBin']()
                              : m['common.mail.moveToBin']()
                          }
                          onClick={() => (isInBin ? deleteForever() : moveThreadTo('bin'))}
                        />
                      </div>
                      <DropdownMenu>
                        <DropdownMenuTrigger
                          aria-label={m['common.threadDisplay.moreActions']()}
                          className={toolButton}
                        >
                          <Ellipsis strokeWidth={1.8} />
                        </DropdownMenuTrigger>
                        <DropdownMenuContent align="end">
                          {(isInSpam || isInArchive || isInBin) && (
                            <DropdownMenuItem onSelect={() => moveThreadTo('inbox')}>
                              <Inbox strokeWidth={1.8} />
                              {m['common.mail.moveToInbox']()}
                            </DropdownMenuItem>
                          )}
                          <DropdownMenuItem
                            onSelect={() => optimisticToggleImportant([id], !isImportant)}
                          >
                            <Flag strokeWidth={1.8} />
                            {isImportant
                              ? m['common.mail.removeFromImportant']()
                              : m['common.mail.markAsImportant']()}
                          </DropdownMenuItem>
                          <DropdownMenuItem onSelect={() => void printThread()}>
                            <Printer strokeWidth={1.8} />
                            {m['common.threadDisplay.printThread']()}
                          </DropdownMenuItem>
                          <DropdownMenuItem
                            onSelect={() =>
                              void original.save(
                                emailData.latest?.subject ?? '',
                                emailData.messages.filter((message) => !message.isDraft),
                              )
                            }
                          >
                            <Download strokeWidth={1.8} />
                            {m['common.mail.saveConversation']()}
                          </DropdownMenuItem>
                          {!isInSpam && !isInBin && (
                            <DropdownMenuItem onSelect={() => moveThreadTo('spam')}>
                              <ShieldAlert strokeWidth={1.8} />
                              {m['common.threadDisplay.moveToSpam']()}
                            </DropdownMenuItem>
                          )}
                          {block && blockable && (
                            <DropdownMenuItem onSelect={() => void blockSender()}>
                              <Ban strokeWidth={1.8} />
                              {m['common.mail.blockSender']()}
                            </DropdownMenuItem>
                          )}
                          {(emailData.latest?.listUnsubscribe ||
                            emailData.latest?.listUnsubscribePost) && (
                            <DropdownMenuItem onSelect={handleUnsubscribeProcess}>
                              <MailX strokeWidth={1.8} />
                              {m['common.mailDisplay.unsubscribe']()}
                            </DropdownMenuItem>
                          )}
                        </DropdownMenuContent>
                      </DropdownMenu>
                    </div>
                  </div>
                  <div className="text-muted-foreground -mr-2 flex max-sm:hidden">
                    <ToolButton
                      icon={ChevronLeft}
                      label={m['common.threadDisplay.previousEmail']()}
                      onClick={handlePrevious}
                      disabled={currentIndex <= 0}
                    />
                    <ToolButton
                      icon={ChevronRight}
                      label={m['common.threadDisplay.nextEmail']()}
                      onClick={handleNext}
                      disabled={currentIndex >= items.length - 1}
                    />
                  </div>
                </div>
              </div>
            )}
          </ThreadAI>
          <div data-thread-reader="" className="relative flex min-h-0 w-full min-w-0 flex-1 flex-col">
            <ReplyIntent key={id} active={activeReplyId}>
              <MessageList
                messages={emailData.messages}
                starred={isStarred}
                allThreadAttachments={allThreadAttachments}
                mode={mode || undefined}
                activeReplyId={activeReplyId || undefined}
                threadId={id ?? ''}
                {...draftTimeline}
              />
              {mode && activeReplyId && activeReplyId === latest?.id ? (
                <div
                  className={cn('reply-enter flex max-h-[60%] min-h-0 shrink-0 flex-col pt-2 pb-3', gutter)}
                  id={`reply-composer-${activeReplyId}`}
                >
                  <div className="flex min-h-0 max-w-[720px] flex-col">
                    <ReplyCompose messageId={activeReplyId} />
                  </div>
                </div>
              ) : (
                latest &&
                !mode &&
                !isInBin && (
                  <div className={cn('shrink-0 pt-2.5 pb-[11px]', gutter)}>
                    <div className="bg-muted flex h-11 max-w-[720px] items-center rounded-[22px] pr-1.5">
                      <button
                        type="button"
                        onPointerEnter={() => void loadReplyComposer()}
                        onClick={() => answer('reply')}
                        className="text-muted-foreground hover:text-foreground h-full min-w-0 flex-1 truncate rounded-[22px] pl-[18px] text-left text-[15px] font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        {m['common.mail.replyToPerson']({
                          name: latest.sender?.name?.trim().split(/\s+/)[0] || latest.sender?.email || '',
                        })}
                      </button>
                      <QuickReply id={latest.id} open={() => answer('reply')} />
                      <ToolButton
                        icon={ReplyAll}
                        label={m['common.mail.replyAll']()}
                        onClick={() => answer('replyAll')}
                        className="text-muted-foreground"
                      />
                      <ToolButton
                        icon={Forward}
                        label={m['common.mail.forward']()}
                        onClick={() => answer('forward')}
                        className="text-muted-foreground"
                      />
                    </div>
                  </div>
                )
              )}
            </ReplyIntent>
          </div>
        </>
      )}
    </div>
  );
}

interface MessageListProps {
  messages: ParsedMessage[];
  starred: boolean;
  allThreadAttachments: ThreadAttachment[];
  mode?: string;
  activeReplyId?: string;
  threadId: string;
  draftsByAnchor: Map<string, ParsedMessage[]>;
  draftIds: Map<string, string>;
  draftIdsLoading: boolean;
}

// Memoized: ThreadDisplay re-renders for toolbar/list state (star toggles,
// sync-driven list refetches via useThreads) that does not change the
// messages; without this, every such render re-created every MailDisplay.
const MessageList = memo(function MessageList({
  messages,
  starred,
  allThreadAttachments,
  mode,
  activeReplyId,
  threadId,
  draftsByAnchor,
  draftIds,
  draftIdsLoading,
}: MessageListProps) {
  return (
    <ScrollArea className="reader-enter min-h-0 flex-1" type="auto">
      <div className="px-[clamp(20px,5vw,75px)] pb-6">
        <div className="max-w-[720px]">
          <LabelLine tags={messages[0]?.tags ?? []} starred={starred} />
          {messages.length > 1 && <ThreadAttachments attachments={allThreadAttachments} />}
          {messages.map((message, index) => {
            const isLastMessage = index === messages.length - 1;
            return (
              <div key={message.id} id={`thread-message-${message.id}`} className="mb-3">
                <MailDisplay emailData={message} latest={isLastMessage} />
                {draftsByAnchor.get(message.id)?.map((draft) => (
                  <ThreadDraftCard
                    key={draft.id}
                    draft={draft}
                    draftId={draftIds.get(draft.id)}
                    draftIdsLoading={draftIdsLoading}
                    anchorMessageId={message.id}
                    threadId={threadId}
                  />
                ))}
                {mode && activeReplyId === message.id && !isLastMessage && (
                  <div
                    className="reply-enter py-2"
                    id={`reply-composer-${message.id}`}
                    data-inline-reply={message.id}
                  >
                    <ReplyCompose messageId={message.id} />
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </div>
    </ScrollArea>
  );
});
