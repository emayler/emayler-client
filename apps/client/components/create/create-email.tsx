import { signatureHtml } from '@/lib/mail-signature';
import { useActiveConnection } from '@/hooks/use-connections';
import { useEmailAliases } from '@/hooks/use-email-aliases';
import { cleanEmailAddresses } from '@/lib/email-utils';

import { useTRPC } from '@/providers/query-provider';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { startPendingSend } from '@/lib/pending-send';
import { rememberDraftAccount } from '@/lib/draft-account';
import { createPendingSendUi } from '@/lib/pending-send-ui';
import { invalidateOutboxQueries } from '@/hooks/use-outbox';
import { useSettings } from '@/hooks/use-settings';
import { useAnimations } from '@/hooks/use-animations';
import { useTrafficLightInset } from '@/hooks/use-traffic-light-inset';
import { cn } from '@/lib/utils';
import { EmailComposer } from './email-composer';
import { useSession } from '@/lib/auth-client';
import { serializeFiles } from '@/lib/schemas';
import { useDraft } from '@/hooks/use-drafts';
import { invalidateDraftDeletedQueries } from '@/hooks/draft-invalidation';
import { normalizeDraftAddresses } from '@/lib/draft-normalize';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useAtomValue, useSetAtom } from 'jotai';

import type { Attachment } from '@/types';
import type { ParsedDraft } from '@emayl/contract';
import { m } from '@/paraglide/messages';
import { Maximize2, Minimize2, Minus, PictureInPicture2, PanelRight, Trash2, X } from 'lucide-react';
import { composePane, composerSaveAndClose, useOpenComposer, type ComposeSeed } from '@/lib/compose-dock';
import { toast } from 'sonner';
import { createDraftLoadErrorGate, markDraftDiscarded } from '@/lib/discarded-drafts';
import './prosemirror.css';

export function CreateEmail({
  followUp,
  initialTo = '',
  initialSubject = '',
  initialBody = '',
  initialCc = '',
  initialBcc = '',
  draftId,
  minimized,
  exiting = false,
  onMinimize,
  onExit,
}: ComposeSeed & {
  minimized: boolean;
  exiting?: boolean;
  onMinimize: () => void;
  onExit: () => void;
}) {
  // In the reading pane this floats the window; anywhere else it makes it larger.
  const [expanded, setExpanded] = useState(false);
  const pane = useAtomValue(composePane);
  const needsTrafficLightInset = useTrafficLightInset();
  const [subject, setSubject] = useState(initialSubject);
  const [enterAnimating, setEnterAnimating] = useState(true);
  const animationsEnabled = useAnimations();
  const dockRef = useRef<HTMLElement | null>(null);
  const headerRestoreRef = useRef<HTMLButtonElement | null>(null);
  const lastFieldRef = useRef<HTMLElement | null>(null);
  const pendingRectRef = useRef<DOMRect | null>(null);
  const lastRectRef = useRef<DOMRect | null>(null);
  const dockState = minimized
    ? 'minimized'
    : pane
      ? expanded
        ? 'normal'
        : 'pane'
      : expanded
        ? 'expanded'
        : 'normal';
  const prevDockStateRef = useRef(dockState);
  const prevMinimizedRef = useRef(minimized);
  const { data: session } = useSession();

  const { data: aliases } = useEmailAliases();
  const { data: draft, isLoading: isDraftLoading, error: draftError } = useDraft(draftId ?? null);

  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const { mutateAsync: sendEmail } = useMutation(trpc.mail.send.mutationOptions());
  const { mutateAsync: undoSend } = useMutation(trpc.outbox.undoSend.mutationOptions());
  const openComposer = useOpenComposer();
  const closeRef = useRef<(() => Promise<void>) | null>(null);
  const discardRef = useRef<(() => void) | null>(null);
  const closeSucceededRef = useRef(false);
  const setComposerSaveAndClose = useSetAtom(composerSaveAndClose);
  const handleComposerClosed = () => {
    closeSucceededRef.current = true;
    onExit();
  };
  const saveAndCloseDraft = useCallback(async (): Promise<boolean> => {
    const close = closeRef.current;
    // The composer body has not mounted yet (loading/no draft edits): nothing to flush.
    if (!close) return true;
    closeSucceededRef.current = false;
    try {
      await close();
    } catch (error) {
      console.error('Failed to save draft:', error);
      closeSucceededRef.current = false;
    }
    if (!closeSucceededRef.current) {
      toast.error(m['common.composer.failedToSaveDraft']());
      return false;
    }
    return true;
  }, []);
  useEffect(() => {
    setComposerSaveAndClose({ handler: saveAndCloseDraft });
    return () => {
      setComposerSaveAndClose((current) =>
        current?.handler === saveAndCloseDraft ? null : current,
      );
    };
  }, [setComposerSaveAndClose, saveAndCloseDraft]);
  const { data: activeConnection } = useActiveConnection();
  const { data: settings, isLoading: settingsLoading } = useSettings();
  // One toast per draft id, and none for a draft the user just discarded: the composer still
  // observes it for a moment while it closes, and a retry of the (now missing) draft is not news.
  const [shouldToastLoadError] = useState(createDraftLoadErrorGate);
  useEffect(() => {
    if (!draftError || !shouldToastLoadError(draftId)) return;
    console.error('Error loading draft:', draftError);
    toast.error(m['common.composer.failedToLoadDraft']());
  }, [draftError, draftId, shouldToastLoadError]);

  const userEmail = activeConnection?.email || session?.user?.email || '';

  const handleSendEmail = async (data: {
    to: string[];
    cc?: string[];
    bcc?: string[];
    subject: string;
    message: string;
    attachments: File[];
    fromEmail?: string;
    draftId?: string | null;
    scheduleAt?: string;
  }) => {
    const fromEmail = data.fromEmail || aliases?.[0]?.email || userEmail;

    const emaylSignature = settings?.settings.emaylSignature
      ? `<p style="color: #666; font-size: 12px;">Sent via <a href="https://emayler.com/openmayl" style="color: #0066cc; text-decoration: none;">OpenMayl</a></p>`
      : '';

    // The account is captured now, at Send: switching mailboxes later cannot redirect it.
    const accountId = activeConnection?.id;
    if (!accountId) throw new Error('No active account to send from');
    const seconds = Number(settings?.settings.undoSeconds ?? 5);
    const sentDraftIds = [...new Set([data.draftId, draftId].filter((id): id is string => !!id))];

    // The engine persists the message as a held Outbox entry for the undo window and its worker
    // delivers it. A refusal rejects here, so the composer stays open with its content.
    const pending = await startPendingSend({
      accountId,
      seconds,
      scheduleAt: data.scheduleAt,
      payload: {
        to: data.to.map((email) => ({ email, name: email?.split('@')[0] || email })),
        cc: data.cc?.map((email) => ({ email, name: email?.split('@')[0] || email })),
        bcc: data.bcc?.map((email) => ({ email, name: email?.split('@')[0] || email })),
        subject: data.subject,
        ...(followUp && {
          threadId: followUp.threadId,
          replyToMessageId: followUp.replyToMessageId,
          headers: { 'In-Reply-To': followUp.inReplyTo ?? '', References: followUp.references ?? '' },
        }),
        message: data.message + signatureHtml(settings?.settings.personalSignature) + emaylSignature,
        attachments: await serializeFiles(data.attachments),
        fromEmail,
        // The composer saves right before sending and passes the fresh id; ours may be stale.
        draftId: data.draftId ?? draftId ?? undefined,
      },
      send: sendEmail,
      undo: undoSend,
      fetchOutbox: () =>
        queryClient.fetchQuery({
          ...trpc.outbox.list.queryOptions({ accountId }),
          staleTime: 0,
        }),
      ui: createPendingSendUi(),
      // mail.send consumes the source draft at queue time: drop cached
      // Drafts rows/counts so the sent draft does not linger in the
      // folder until a later refresh (native3 ghost row).
      onQueued: () => {
        sentDraftIds.forEach(markDraftDiscarded);
        void invalidateDraftDeletedQueries(queryClient, {
          lists: trpc.mail.listThreads.infiniteQueryKey(),
          counts: trpc.mail.count.queryKey(),
          draftLists: trpc.drafts.list.queryKey(),
          // The sent draft no longer exists: its cached payload is removed, never refetched.
          deleted: {
            ids: sentDraftIds,
            detailKey: (id) => trpc.drafts.get.queryKey({ id }),
            forThreadKey: (id) => trpc.drafts.forThread.queryKey({ threadId: id }),
          },
        });
        void invalidateOutboxQueries(queryClient, trpc, accountId);
      },
      // Undo: the engine restored the draft; reopen the composer on it (all content,
      // recipients, From and attachments come back with the draft).
      onUndone: (restoredDraftId) => {
        // The draft is back under the account it was sent from, even if another mailbox is
        // active now: keep opening and saving it there.
        rememberDraftAccount(restoredDraftId, accountId);
        void invalidateOutboxQueries(queryClient, trpc, accountId);
        openComposer({ draftId: restoredDraftId });
      },
      onFinished: () => {
        void invalidateOutboxQueries(queryClient, trpc, accountId);
      },
    });

    onExit();
    void pending.done;
  };

  // Process initial email addresses
  const processInitialEmails = (emailStr: string) => {
    if (!emailStr) return [];
    const cleanedAddresses = cleanEmailAddresses(emailStr);
    return cleanedAddresses || [];
  };

  // Contract ParsedDraft shape (drafts.get wire projection).
  const typedDraft = draft as ParsedDraft | undefined;

  const files = useMemo(() => {
    const base64ToFile = (base64: string, filename: string, mimeType: string): File | null => {
      try {
        const byteString = atob(base64);
        const byteArray = new Uint8Array(byteString.length);
        for (let i = 0; i < byteString.length; i++) {
          byteArray[i] = byteString.charCodeAt(i);
        }
        return new File([byteArray], filename, { type: mimeType });
      } catch (error) {
        console.error('Failed to convert base64 to file', error);
        return null;
      }
    };

    // convert the attachments into File[]
    return ((typedDraft?.attachments as Attachment[] | undefined) || [])
      .map((att: Attachment) => base64ToFile(att.body, att.filename, att.mimeType))
      .filter((file): file is File => file !== null);
  }, [typedDraft?.attachments]);

  // Clear the one-shot entrance marker once dock-enter has played so state
  // changes/restores never replay it.
  useEffect(() => {
    const el = dockRef.current;
    if (!animationsEnabled || !el) {
      setEnterAnimating(false);
      return;
    }
    let finished = false;
    const stop = () => {
      if (finished) return;
      finished = true;
      setEnterAnimating(false);
    };
    const onEnd = (event: AnimationEvent) => {
      if (event.target === el && event.animationName === 'dock-enter') stop();
    };
    el.addEventListener('animationend', onEnd);
    const timeout = setTimeout(stop, 320);
    return () => {
      el.removeEventListener('animationend', onEnd);
      clearTimeout(timeout);
    };
  }, [animationsEnabled]);

  // FLIP the dock between minimize/restore/expand geometry with a
  // transform/opacity animation so the size change never snaps in one frame.
  useLayoutEffect(() => {
    const el = dockRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const previousRect = pendingRectRef.current ?? lastRectRef.current;
    pendingRectRef.current = null;
    const previousState = prevDockStateRef.current;
    if (
      animationsEnabled &&
      previousRect &&
      previousState !== dockState &&
      rect.width > 0 &&
      rect.height > 0
    ) {
      const leftAnchored = document.documentElement.dataset.composeSide === 'left';
      const previousAnchor = leftAnchored ? previousRect.left : previousRect.right;
      const nextAnchor = leftAnchored ? rect.left : rect.right;
      const translateX = previousAnchor - nextAnchor;
      const translateY = previousRect.bottom - rect.bottom;
      const scaleX = previousRect.width / rect.width;
      const scaleY = previousRect.height / rect.height;
      const fromOpacity = previousState === 'minimized' ? 0.65 : 1;
      el.animate(
        [
          {
            transform: `translate(${translateX}px, ${translateY}px) scale(${scaleX}, ${scaleY})`,
            opacity: fromOpacity,
          },
          { transform: 'none', opacity: 1 },
        ],
        {
          id: previousState === 'minimized' ? 'dock-restore' : 'dock-resize',
          duration: 220,
          easing: 'cubic-bezier(0.22, 0.75, 0.25, 1)',
        },
      );
    }
    lastRectRef.current = rect;
    prevDockStateRef.current = dockState;
  });

  // Keep focus inside the dock while minimized and put it back on the field
  // (or editor) that had it when restoring.
  useLayoutEffect(() => {
    if (prevMinimizedRef.current === minimized) return;
    prevMinimizedRef.current = minimized;
    if (minimized) {
      const active = document.activeElement;
      if (!active || active === document.body) headerRestoreRef.current?.focus();
      return;
    }
    const lastField = lastFieldRef.current;
    if (lastField && lastField.isConnected) {
      lastField.focus();
      return;
    }
    const editor = dockRef.current?.querySelector<HTMLElement>(
      '.ProseMirror[contenteditable="true"], [contenteditable="true"]',
    );
    if (editor) {
      editor.focus();
      return;
    }
    dockRef.current
      ?.querySelector<HTMLElement>('input:not([type="hidden"]), textarea')
      ?.focus();
  }, [minimized]);

  const captureDockRect = () => {
    const rect = dockRef.current?.getBoundingClientRect();
    if (rect) pendingRectRef.current = rect;
  };

  const control =
    'text-muted-foreground hover:bg-accent hover:text-foreground inline-flex size-10 shrink-0 items-center justify-center rounded-full transition-colors';
  const title = subject.trim() || m['common.composer.newMessage']();
  const [ResizeIcon, resizeLabel] = pane
    ? expanded
      ? [PanelRight, m['common.composer.backToPane']()]
      : [PictureInPicture2, m['common.composer.smallWindow']()]
    : expanded
      ? [Minimize2, m['common.actions.restoreSize']()]
      : [Maximize2, m['common.actions.expandComposer']()];
  return (
    <section
      ref={dockRef}
      aria-label={m['common.composer.composeEmail']()}
      data-compose-dock={dockState}
      data-compose-enter={enterAnimating ? 'true' : undefined}
      data-compose-exiting={exiting ? 'true' : undefined}
      className="bg-background text-foreground fixed z-dock flex flex-col overflow-hidden"
      onFocusCapture={(event) => {
        const target = event.target as HTMLElement | null;
        if (!target || target.closest('header')) return;
        const field = target.closest<HTMLElement>(
          'input, textarea, select, [contenteditable="true"]',
        );
        if (field) lastFieldRef.current = field;
      }}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (
          event.key === 'Escape' &&
          event.target instanceof Element &&
          event.target.closest('header')
        ) {
          event.preventDefault();
          if (closeRef.current) void closeRef.current();
          else onExit();
        }
      }}
    >
      <header
        className={cn(
          'flex shrink-0 items-center gap-1',
          minimized ? 'h-12 pr-1.5 pl-2' : 'compose-gutter h-[60px]',
          !minimized && needsTrafficLightInset && 'mt-7',
        )}
      >
        {minimized ? (
          <button
            ref={headerRestoreRef}
            type="button"
            className="h-9 min-w-0 flex-1 truncate rounded-full px-3 text-left text-[15px] font-medium"
            onClick={() => {
              captureDockRect();
              onMinimize();
            }}
            aria-label={m['common.actions.restoreComposer']()}
            aria-expanded={false}
            title={title}
          >
            {title}
          </button>
        ) : (
          <>
            <h2 className="min-w-0 flex-1 truncate text-xl font-[650] tracking-[-0.025em]">
              {m['common.composer.newMessage']()}
            </h2>
            <button
              type="button"
              className={control}
              aria-label={m['common.composer.discardDraft']()}
              title={m['common.composer.discardDraft']()}
              onClick={() => (discardRef.current ? discardRef.current() : onExit())}
            >
              <Trash2 size={18} />
            </button>
            <button
              type="button"
              className={cn(control, 'max-md:hidden')}
              aria-label={resizeLabel}
              title={resizeLabel}
              onClick={() => {
                captureDockRect();
                setExpanded(!expanded);
              }}
            >
              <ResizeIcon size={18} />
            </button>
            <button
              type="button"
              className={control}
              aria-label={m['common.actions.minimizeComposer']()}
              title={m['common.actions.minimize']()}
              onClick={() => {
                captureDockRect();
                onMinimize();
              }}
            >
              <Minus size={19} />
            </button>
          </>
        )}
        <button
          type="button"
          className={cn(control, minimized ? 'size-9' : '-mr-2.5')}
          aria-label={m['common.actions.closeAndKeepDraft']()}
          title={m['common.actions.closeAndKeepDraft']()}
          onClick={() => (closeRef.current ? void closeRef.current() : onExit())}
        >
          <X size={19} />
        </button>
      </header>
      <div className={minimized ? 'hidden' : 'flex min-h-0 flex-1 flex-col'}>
        {isDraftLoading ? (
          <div role="status" className="m-auto text-sm">
            {m['common.composer.loadingDraft']()}
          </div>
        ) : draftId && !typedDraft ? (
          <div role="alert" className="m-auto text-sm">
            {m['common.composer.draftCouldNotLoad']()}
          </div>
        ) : (
          <EmailComposer
            // Remount when the prefill identity changes (draft loaded, or a
            // new mailto/compose-page navigation with different initial
            // values): react-hook-form only reads defaultValues at mount,
            // so reusing the instance would leak the previous subject/body.
            key={
              typedDraft?.id ||
              `new:${initialTo}|${initialSubject}|${initialBody}|${initialCc}|${initialBcc}`
            }
            className="compose-gutter flex-1 pb-5"
            draftThreading={followUp}
            standalone
            initialDraftId={draftId ?? undefined}
            onSubjectChange={setSubject}
            onSendEmail={handleSendEmail}
            initialFromEmail={typedDraft?.fromEmail}
            initialMessage={typedDraft?.content || initialBody}
            initialTo={
              typedDraft
                ? normalizeDraftAddresses(typedDraft.to)
                : processInitialEmails(initialTo)
            }
            initialCc={
              typedDraft
                ? normalizeDraftAddresses(typedDraft.cc)
                : processInitialEmails(initialCc)
            }
            initialBcc={
              typedDraft
                ? normalizeDraftAddresses(typedDraft.bcc)
                : processInitialEmails(initialBcc)
            }
            onClose={handleComposerClosed}
            closeRef={closeRef}
            discardRef={discardRef}
            initialAttachments={files}
            initialSubject={typedDraft?.subject || initialSubject}
            autofocus={false}
            settingsLoading={settingsLoading}
          />
        )}
      </div>
    </section>
  );
}
