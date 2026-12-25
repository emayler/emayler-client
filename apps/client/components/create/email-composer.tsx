import { autosaveDelay } from '@/lib/autosave-backoff';
import { preferredSender, senderProblem } from '@/lib/sender';
import { useSmartMail } from '@/hooks/use-smart-mail';
import { Proofread, type ReviewGate } from './proofread';
import { ComposerAI } from '@/components/mail/quick-ai';
import { cleanSubjectLine, contextFor, draftFields, textDoc } from '@/lib/local-ai';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { RecipientField } from './recipient-field';
import { SenderPicker } from './sender-picker';

import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import {
  Baseline,
  ChevronDown,
  Clock,
  Forward,
  Folder,
  Paperclip,
  PenLine,
  Reply,
  ReplyAll,
  Send,
  Trash2,
  TriangleAlert,
  X,
} from 'lucide-react';
import { SnoozeDialog } from '@/components/mail/snooze-dialog';
import { maxAttachmentBytes, splitByLimit, totalAttachmentBytes } from '@/lib/attachment-limits';
import { shouldWarnMissingAttachment } from '@/lib/attachment-reminder';
import { schedulePresets } from '@/lib/schedule-send';
import { useMailTimezone } from '@/lib/timezones';
import { ImageCompressionSettings } from './image-compression-settings';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { isLikelyNoReply, type ReplyMode } from '@/lib/reply';
import { createSendGuard, persistedDraftId, runWithSendGuard } from '@/lib/compose-send-guard';
import { draftAccountInput } from '@/lib/draft-account';
import { shouldSeedEditorContent } from '@/lib/compose-editor-seed';
import { useEmailAliases } from '@/hooks/use-email-aliases';
import type { ImageQuality } from '@/lib/image-compression';
import useComposeEditor from '@/hooks/use-compose-editor';
import { compressImages } from '@/lib/image-compression';
import { gitHubEmojis } from '@tiptap/extension-emoji';
import { zodResolver } from '@hookform/resolvers/zod';
import { invalidateDraftDeletedQueries } from '@/hooks/draft-invalidation';
import { removeDraftsFromThreadCache, upsertDraftInThreadCache } from '@/lib/draft-cache';
import { markDraftDiscarded, unmarkDraftDiscarded } from '@/lib/discarded-drafts';
import { useTRPC } from '@/providers/query-provider';
import { useSettings } from '@/hooks/use-settings';

import { cn, formatDateTime, formatFileSize } from '@/lib/utils';
import { useThread } from '@/hooks/use-threads';
import { serializeFiles } from '@/lib/schemas';
import { EditorContent } from '@tiptap/react';
import { useForm } from 'react-hook-form';
import { Button } from '../ui/button';
import { useQueryState } from 'nuqs';
import { Toolbar } from './toolbar';
import { toast } from 'sonner';
import { deriveDraftStatus } from '@/lib/draft-status';
import { m } from '@/paraglide/messages';
import { z } from 'zod';
const shortcodeRegex = /:([a-zA-Z0-9_+-]+):/g;
// Keep in sync with the FileHandler allowedMimeTypes in use-compose-editor.
const INLINE_IMAGE_TYPES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);

const attachmentKeys = new WeakMap<File, string>();
let nextAttachmentKey = 0;
const getAttachmentKey = (file: File) => {
  let key = attachmentKeys.get(file);
  if (!key) {
    key = `attachment-${nextAttachmentKey++}`;
    attachmentKeys.set(file, key);
  }
  return key;
};
import { attempt, linkUntil, upload } from '@/components/files/actions';
import { PickDialog } from '@/components/files/dialogs';
import { linkTo, openEntry, useDrives, type Drive } from '@/lib/files';
import { TemplateButton } from './template-button';

interface EmailComposerProps {
  initialTo?: string[];
  initialCc?: string[];
  initialBcc?: string[];
  initialSubject?: string;
  initialMessage?: string;
  initialAttachments?: File[];
  /** Pre-selected From address (e.g. the alias the replied-to message was sent to). */
  initialFromEmail?: string;
  /**
   * Recipient/subject suggestions for replies. Re-applied whenever `key` changes after mount
   * (e.g. switching Reply -> Reply all) without touching the message body.
   */
  prefill?: {
    key: string;
    to: string[];
    cc: string[];
    subject: string;
    fromEmail?: string;
  };
  replyContext?: ReplyContext;
  /** Resume this existing draft (e.g. one found in the thread) instead of creating a new one. */
  initialDraftId?: string;
  standalone?: boolean;
  onSubjectChange?: (subject: string) => void;
  /** Saved with every draft so it's a real reply (threaded, and matchable when reopened). */
  draftThreading?: {
    threadId?: string;
    inReplyTo?: string;
    references?: string;
    replyToMessageId?: string;
    isForward?: boolean;
  };
  /** Attachments of the original message that a forward will carry over. */
  forwardedAttachments?: { key: string; filename: string; size: number }[];
  onRemoveForwardedAttachment?: (key: string) => void;
  /** email (lowercase) -> display name, so chips show "Ann Smith" instead of the raw address. */
  displayNames?: Map<string, string>;
  onSendEmail: (data: {
    to: string[];
    cc?: string[];
    bcc?: string[];
    subject: string;
    message: string;
    attachments: File[];
    fromEmail?: string;
    draftId?: string | null;
    /** Send later: ISO 8601 time chosen from the schedule menu. */
    scheduleAt?: string;
  }) => Promise<void>;
  onClose?: () => void;
  closeRef?: React.RefObject<(() => Promise<void>) | null>;
  discardRef?: React.RefObject<(() => void) | null>;
  className?: string;
  autofocus?: boolean;
  settingsLoading?: boolean;
  editorClassName?: string;
}

export interface ReplyContext {
  mode: ReplyMode;
  senderName?: string;
  senderEmail?: string;
  subject?: string;
  canReplyAll: boolean;
  onModeChange: (mode: ReplyMode) => void;
}

const schema = z.object({
  to: z.array(z.string().email()).min(1),
  subject: z.string().min(1),
  message: z.string().min(1),
  attachments: z.array(z.any()).optional(),
  headers: z.any().optional(),
  cc: z.array(z.string().email()).optional(),
  bcc: z.array(z.string().email()).optional(),
  threadId: z.string().optional(),
  fromEmail: z.string().optional(),
});

export function EmailComposer({
  initialTo = [],
  initialCc = [],
  initialBcc = [],
  initialSubject = '',
  initialMessage = '',
  initialAttachments = [],
  initialFromEmail,
  prefill,
  replyContext,
  displayNames,
  initialDraftId,
  standalone = false,
  onSubjectChange,
  draftThreading,
  forwardedAttachments,
  onRemoveForwardedAttachment,
  onSendEmail,
  onClose,
  closeRef,
  discardRef,
  className,
  autofocus = false,
  settingsLoading = false,
  editorClassName,
}: EmailComposerProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const smart = useSmartMail();
  const proofGate = useRef<ReviewGate|null>(null);
  const [personalize, setPersonalize] = useState(false);
  const useStyle = smart.get('style') === 'auto' || (smart.get('style') === 'manual' && personalize);
  // Snapshot by text, not HTML: TipTap can re-serialize identical content
  // (attribute order, empty marks) between the AI request and its result,
  // and that must not read as "the draft changed".
  const aiSnapshot = useRef({ text: '', subject: '', to: '' });
  const queryClient = useQueryClient();
  const [saveFailed, setSaveFailed] = useState(false);
  const [saveFailures, setSaveFailures] = useState(0);
  const [lastSavedAt, setLastSavedAt] = useState<number | null>(null);
  const [online, setOnline] = useState(() => (typeof navigator === 'undefined' ? true : navigator.onLine));
  useEffect(() => {
    const up = () => setOnline(true);
    const down = () => setOnline(false);
    window.addEventListener('online', up);
    window.addEventListener('offline', down);
    return () => {
      window.removeEventListener('online', up);
      window.removeEventListener('offline', down);
    };
  }, []);
  const [showDiscardConfirmation, setShowDiscardConfirmation] = useState(false);
  const { data: aliases, refetch: refreshAliases, isError: senderError, isFetched: sendersLoaded } = useEmailAliases();
  const [choosingAlias, setChoosingAlias] = useState(false);
  const choosingAliasRef = useRef(false);
  const { data: settings } = useSettings();
  const [showCc, setShowCc] = useState(initialCc.length > 0);
  const [showBcc, setShowBcc] = useState(initialBcc.length > 0);
  const [isLoading, setIsLoading] = useState(false);
  const [isSavingDraft, setIsSavingDraft] = useState(false);
  const [hasUnsavedChanges, setHasUnsavedChanges] = useState(false);
  const draftStatus = deriveDraftStatus({
    isSaving: isSavingDraft,
    saveFailed,
    lastSavedAt,
    hasUnsavedChanges,
    online,
  });
  const fileInputRef = useRef<HTMLInputElement>(null);
  const toInputRef = useRef<HTMLInputElement>(null);
  const [readerThread] = useQueryState('threadId');
  const threadId = standalone ? null : readerThread;
  const { data: emailData } = useThread(threadId ?? null);
  const [readerDraft, setReaderDraft] = useQueryState('draftId');
  const draftId = standalone ? null : readerDraft;
  const setDraftId = useCallback((id: string | null) => {
    if (!standalone) void setReaderDraft(id);
  }, [standalone, setReaderDraft]);
  const [showLeaveConfirmation, setShowLeaveConfirmation] = useState(false);
  const [showAttachmentWarning, setShowAttachmentWarning] = useState(false);
  const [originalAttachments, setOriginalAttachments] = useState<File[]>(initialAttachments);
  const [imageQuality, setImageQuality] = useState<ImageQuality>(
    settings?.settings?.imageCompression || 'medium',
  );
  const [readerReply] = useQueryState('activeReplyId');
  const activeReplyId = standalone ? null : readerReply;
  const [toggleToolbar, setToggleToolbar] = useState(false);
  const [showRecipients, setShowRecipients] = useState(false);
  const form = useForm<z.infer<typeof schema>>({
    resolver: zodResolver(schema),
    defaultValues: {
      to: initialTo,
      cc: initialCc,
      bcc: initialBcc,
      subject: initialSubject,
      message: initialMessage,
      attachments: initialAttachments,
      fromEmail:
        initialFromEmail ||
        preferredSender(settings?.settings?.defaultEmailAlias, aliases),
    },
  });
  const { watch, setValue, getValues } = form;

  // Refs used by long-lived callbacks (editor keymaps, document listeners, unmount cleanup)
  // so they always see current values instead of the first render's.
  const draftIdRef = useRef<string | null>(draftId ?? initialDraftId ?? null);
  // The id the composer was opened under (a synced server copy's row id, when editing one).
  const openedDraftIdRef = useRef<string | null>(draftId ?? initialDraftId ?? null);
  useEffect(() => {
    // Reflect a resumed draft in the URL so the rest of the app (and a reload) sees it.
    if (!standalone && initialDraftId && !draftId) void setDraftId(initialDraftId);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    if (draftId) draftIdRef.current = draftId;
  }, [draftId]);
  const hasUnsavedChangesRef = useRef(false);
  useEffect(() => {
    hasUnsavedChangesRef.current = hasUnsavedChanges;
  }, [hasUnsavedChanges]);
  const savingRef = useRef<Promise<string | null> | null>(null);
  // Synchronous send lock: isLoading state flushes only after a render, so two
  // Cmd+Enter presses in the same tick would both pass it. Claimed before any
  // await in proceedWithSend; released when the send settles (see guard lib).
  const [sendGuard] = useState(createSendGuard);
  // Set once a send has been dispatched (mail.send has consumed the
  // source draft at queue time). Any later save — the unmount flush
  // while the dock exits, or a pending autosave timer — would
  // resurrect the consumed draft row and its server copy (native4:
  // an SMTP-queued fresh compose left its draft behind). Reset only
  // if the dispatch itself throws before enqueueing.
  const sendDispatchedRef = useRef(false);
  const saveDraftRef = useRef<() => Promise<string | null>>(async () => null);
  const handleCloseRef = useRef<() => Promise<void>>(async () => {});
  const mountedRef = useRef(true);
  const discardedRef = useRef(false);
  const saveErrorShownRef = useRef(false);
  const processAndSetAttachments = useCallback(
    async (filesToProcess: File[], quality: ImageQuality, showToast: boolean = false) => {
      if (filesToProcess.length === 0) {
        setValue('attachments', [], { shouldDirty: true });
        return;
      }

      try {
        const compressedFiles = await compressImages(filesToProcess, {
          quality,
          maxWidth: 1920,
          maxHeight: 1080,
        });

        if (compressedFiles.length !== filesToProcess.length) {
          setValue('attachments', filesToProcess, { shouldDirty: true });
          setHasUnsavedChanges(true);
          if (showToast) {
            toast.error(m['common.composer.imageCompressionFailed']());
          }
          return;
        }

        setValue('attachments', compressedFiles, { shouldDirty: true });
        setHasUnsavedChanges(true);

        if (showToast && quality !== 'original') {
          let totalOriginalSize = 0;
          let totalCompressedSize = 0;

          const imageFilesExist = filesToProcess.some((f) => f.type.startsWith('image/'));

          if (imageFilesExist) {
            filesToProcess.forEach((originalFile, index) => {
              if (originalFile.type.startsWith('image/') && compressedFiles[index]) {
                totalOriginalSize += originalFile.size;
                totalCompressedSize += compressedFiles[index].size;
              }
            });

            if (totalOriginalSize > totalCompressedSize) {
              const savings = (
                ((totalOriginalSize - totalCompressedSize) / totalOriginalSize) *
                100
              ).toFixed(1);
              if (parseFloat(savings) > 0.1) {
                toast.success(m['common.composer.imagesCompressed']({ percent: savings }));
              }
            }
          }
        }
      } catch (error) {
        console.error('Error compressing images:', error);
        setValue('attachments', filesToProcess, { shouldDirty: true });
        setHasUnsavedChanges(true);
        if (showToast) {
          toast.error(m['common.composer.imageCompressionFailed']());
        }
      }
    },
    [setValue],
  );

  // Schedule chosen before the "no attachment" reminder, kept for its "Send anyway".
  const pendingScheduleRef = useRef<string | undefined>(undefined);
  const [showScheduleDialog, setShowScheduleDialog] = useState(false);
  const mailTimezone = useMailTimezone();

  const trpc = useTRPC();
  const { mutateAsync: createDraft } = useMutation(trpc.drafts.create.mutationOptions());
  const { mutateAsync: deleteDraft } = useMutation(trpc.drafts.delete.mutationOptions());
  useEffect(() => {
    if (standalone && toInputRef.current) {
      toInputRef.current.focus();
    }
  }, [standalone]);

  // Reply prefill: the initial values arrive through useForm defaults. When the key changes
  // later (Reply -> Reply all, or a different message), swap recipients/subject but keep the
  // body. Deliberately NOT keyed on the thread data, so a background refetch can never wipe
  // what the user has typed.
  const appliedPrefillKey = useRef(prefill?.key);
  useEffect(() => {
    if (!prefill || appliedPrefillKey.current === prefill.key) return;
    appliedPrefillKey.current = prefill.key;
    setValue('to', prefill.to);
    setValue('cc', prefill.cc);
    setValue('subject', prefill.subject);
    if (prefill.fromEmail && !getValues('fromEmail')) setValue('fromEmail', prefill.fromEmail);
    setShowCc(prefill.cc.length > 0);
    setHasUnsavedChanges(true);
  }, [prefill, setValue]);

  // keep fromEmail in sync when settings or aliases load afterwards, unless the caller chose one
  // (replies pick the alias the original was addressed to) or the user already picked one.
  useEffect(() => {
    if (initialFromEmail) return;
    const preferred = preferredSender(settings?.settings?.defaultEmailAlias, aliases);
    const current = form.getValues('fromEmail');
    if (preferred && !current) {
      form.setValue('fromEmail', preferred, { shouldDirty: false });
    }
  }, [settings?.settings?.defaultEmailAlias, aliases, initialFromEmail]);

  const toEmails = watch('to');
  const ccEmails = watch('cc');
  const bccEmails = watch('bcc');
  const subjectInput = watch('subject');
  useEffect(() => {
    onSubjectChange?.(subjectInput ?? '');
  }, [onSubjectChange, subjectInput]);
  const attachments = watch('attachments');
  const fromEmail = watch('fromEmail');
  const senderIssue = senderError
    ? m['common.composer.senderLoadFailed']()
    : senderProblem(fromEmail || '', aliases);
  const senderBlocked = !sendersLoaded || !!senderIssue;

  const drives = (useDrives().data ?? []).filter((d) => !d.approve);
  const linkDrive = drives.find((d) => d.links);
  const [picking, setPicking] = useState(false);
  // A mail must not leave before the link it was given is in it.
  const [linking, setLinking] = useState(0);
  const addLinkRef = useRef<(drive: Drive, name: string, id: () => Promise<string | null>) => Promise<void>>(async () => {});

  const handleAttachment = useCallback(
    async (incoming: File[]) => {
      if (incoming && incoming.length > 0) {
        // Refuse files that would take the message past the provider's size limit, now rather
        // than at send time.
        const limit = maxAttachmentBytes(getValues().fromEmail);
        const { fits: newFiles, rejected, total } = splitByLimit(
          [...originalAttachments, ...(forwardedAttachments ?? [])],
          incoming,
          limit,
        );
        for (const file of rejected) {
          toast.error(
            m['common.composer.attachmentTooLarge']({
              name: file.name,
              total: formatFileSize(total),
              limit: formatFileSize(limit),
            }),
            linkDrive && {
              duration: 20_000,
              action: {
                label: m['common.files.sendLink'](),
                onClick: () => void addLinkRef.current(linkDrive, file.name, () => upload(queryClient, linkDrive, null, file)),
              },
            },
          );
        }
        if (newFiles.length === 0) return;
        const newOriginals = [...originalAttachments, ...newFiles];
        setOriginalAttachments(newOriginals);
        await processAndSetAttachments(newOriginals, imageQuality, true);
      }
    },
    [originalAttachments, processAndSetAttachments, imageQuality, getValues, forwardedAttachments, linkDrive, queryClient],
  );

  const removeAttachment = async (index: number) => {
    const newOriginals = originalAttachments.filter((_, i) => i !== index);
    setOriginalAttachments(newOriginals);
    await processAndSetAttachments(newOriginals, imageQuality);
    setHasUnsavedChanges(true);
  };

  // The editor is created once, so its keyboard handlers must go through a ref; otherwise
  // Cmd+Enter would run the first render's handleSend (stale Cc/Bcc visibility, stale draft id).
  const handleSendRef = useRef<() => Promise<void>>(async () => {});

  const editor = useComposeEditor({
    initialValue: initialMessage,
    isReadOnly: isLoading,
    onLengthChange: () => setHasUnsavedChanges(true),
    onModEnter: () => {
      void handleSendRef.current();
      return true;
    },
    onAttachmentsChange: async (files) => {
      await handleAttachment(files);
    },
    placeholder: replyContext
      ? m['common.composer.editorPlaceholderReply']()
      : m['common.composer.editorPlaceholderNew'](),
    autofocus,
  });

  // A draft (or restored content) can arrive after the editor was created. Fill it in as long
  // as the user hasn't started typing.
  const seededMessage = useRef(initialMessage);
  useEffect(() => {
    if (!editor || !shouldSeedEditorContent(seededMessage.current, initialMessage, editor.getText()))
      return;
    seededMessage.current = initialMessage;
    editor.commands.setContent(initialMessage, false);
    editor.commands.focus('end');
  }, [editor, initialMessage]);

  // Add effect to focus editor when component mounts
  useEffect(() => {
    if (autofocus && editor) {
      const timeoutId = setTimeout(() => {
        editor.commands.focus('end');
      }, 100);
      return () => clearTimeout(timeoutId);
    }
  }, [editor, autofocus]);

  // Prevent browser navigation/refresh when there's unsaved content
  useEffect(() => {
    if (!editor) return;

    const handleBeforeUnload = (e: BeforeUnloadEvent) => {
      if (hasUnsavedChangesRef.current || savingRef.current) {
        e.preventDefault();
        e.returnValue = ''; // Required for Chrome
      }
    };

    window.addEventListener('beforeunload', handleBeforeUnload);
    return () => window.removeEventListener('beforeunload', handleBeforeUnload);
  }, [editor]);

  // Escape closes the composer (keeping the draft) - but only when focus is inside it, so it
  // doesn't hijack Escape for the rest of the app.
  useEffect(() => {
    if (!editor) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.isComposing) return;
      if (!rootRef.current?.contains(document.activeElement)) return;
      // Let open popovers/menus/dialogs handle their own Escape (but a dialog that merely
      // contains this composer, like the compose modal, doesn't count).
      if (document.querySelector('[role="menu"], [role="listbox"]')) return;
      const dialogs = Array.from(
        document.querySelectorAll('[role="dialog"], [role="alertdialog"]'),
      );
      if (dialogs.some((d) => !d.contains(rootRef.current))) return;
      e.preventDefault();
      e.stopPropagation();
      void handleCloseRef.current();
    };

    document.addEventListener('keydown', handleKeyDown, true); // Use capture phase
    return () => document.removeEventListener('keydown', handleKeyDown, true);
  }, [editor]);

  const proceedWithSend = async (scheduleAt?: string) => {
    // Central lock for every entry point (Send button, Cmd+Enter via
    // handleSend, and the attachment-warning "Send Anyway"): claimed
    // synchronously, released on success, failure, or early return.
    await runWithSendGuard(sendGuard, async () => {
      try {
        if (isLoading) return;

        const values = getValues();

        if (choosingAliasRef.current) {
          toast.error(m['common.composer.finishChoosingFrom']());
          return;
        }
        const issue = senderProblem(values.fromEmail || '', aliases);
        if (senderError || !sendersLoaded || issue) {
          toast.error(senderError || !sendersLoaded ? m['common.composer.checkFromAddress']() : issue);
          return;
        }
        // Validate recipient field
        if (!values.to || values.to.length === 0) {
          toast.error(m['common.composer.addRecipient']());
          return;
        }
        if (!editor.getText().trim() && !(values.attachments?.length ?? 0)) {
          toast.error(m['common.composer.messageEmpty']());
          return;
        }

        const attachedBytes =
          totalAttachmentBytes(values.attachments ?? []) +
          totalAttachmentBytes(forwardedAttachments ?? []);
        const attachmentLimit = maxAttachmentBytes(values.fromEmail);
        if (attachedBytes > attachmentLimit) {
          toast.error(
            m['common.composer.attachmentsOverLimit']({
              total: formatFileSize(attachedBytes),
              limit: formatFileSize(attachmentLimit),
            }),
          );
          return;
        }

        if (proofGate.current && !proofGate.current()) return;
        setIsLoading(true);
        // Save draft before sending, we want to send drafts instead of sending new emails.
        // Use the id it returns: the draftId captured by the parent's closure may be stale.
        // Force the persist: seeded-but-never-saved content (e.g. a restored undo-send,
        // a mailto body, a fresh reply) must still land in a draft first. Without a
        // valid persisted id the backend dedupe/cleanup keys off nothing and a double
        // submit enqueues twice — so abort (keeping the composer open for a retry)
        // rather than sending with a null/stale id.
        const savedDraftId = persistedDraftId(await flushDraft({ force: true }));
        if (!savedDraftId) {
          toast.error(m['common.composer.failedToSaveDraftNotSent']());
          return;
        }

        if (!mountedRef.current) return;
        sendDispatchedRef.current = true;
        await onSendEmail({
          to: values.to,
          cc: showCc ? values.cc : undefined,
          bcc: showBcc ? values.bcc : undefined,
          subject: values.subject,
          message: editor.getHTML(),
          attachments: values.attachments || [],
          fromEmail: values.fromEmail,
          draftId: savedDraftId,
          ...(scheduleAt ? { scheduleAt } : {}),
        });
        setHasUnsavedChanges(false);
        hasUnsavedChangesRef.current = false;
        editor.commands.clearContent(false);
        form.reset();
      } catch (error) {
        // Dispatch failed before enqueueing: the draft was not
        // consumed, so autosave may resume (the Rust side also
        // refuses to resurrect a draft with a live send entry).
        sendDispatchedRef.current = false;
        console.error('Error sending email:', error);
        toast.error(m['common.composer.failedToSendEmail']());
      } finally {
        setIsLoading(false);
      }
    });
  };

  const handleSend = async (scheduleAt?: string) => {
    // In-flight send: ignore further Cmd+Enter/clicks (incl. the attachment warning).
    // A link or file on its way has to be in the mail first.
    if (sendGuard.held || linking > 0) return;
    const values = getValues();

    if (
      shouldWarnMissingAttachment(
        editor.getHTML(),
        values.attachments?.length ?? 0,
        forwardedAttachments?.length ?? 0,
      )
    ) {
      pendingScheduleRef.current = scheduleAt;
      setShowAttachmentWarning(true);
      return;
    }

    await proceedWithSend(scheduleAt);
  };

  const saveDraft = useCallback(async (options?: { force?: boolean }): Promise<string | null> => {
    // A dispatched send already consumed this draft (mail.send
    // deletes the row at queue time): never write it back. The
    // pre-send flush runs before the flag is set, so blocking every
    // save here — autosave, unmount flush, close flush — is safe.
    if (sendDispatchedRef.current) return draftIdRef.current;
    const force = options?.force ?? false;
    // Serialize saves so a send never races an in-flight autosave (which used to make
    // Cmd+Enter silently do nothing, or create a second draft).
    if (savingRef.current) await savingRef.current.catch(() => null);
    if (!hasUnsavedChangesRef.current) {
      // Pre-send (force): a clean-but-never-persisted composer (seeded body, restored
      // undo-send) has no draft id yet — fall through and persist it. An existing id
      // with no edits is already saved, so keep returning it without rewriting.
      if (draftIdRef.current || !force) return draftIdRef.current;
    }
    const values = getValues();
    const messageText = editor.getText();
    const html = editor.getHTML();

    // Don't create a new draft for content that is exactly what we were seeded with.
    // (Pre-send force bypasses this: sending seeded content still needs a persisted
    // draft id for the backend's dedupe/cleanup, e.g. re-sending after an undo.)
    if (!standalone && !force && !draftIdRef.current && values.fromEmail === initialFromEmail && initialMessage.trim() && html === initialMessage.trim()) {
      return null;
    }
    // Save whenever there is any content worth keeping (audit R3 P1-3):
    // subject-less drafts with a body (or recipients) must persist —
    // the old all-three-fields gate silently dropped them on close.
    if (
      !messageText.trim().length &&
      !values.subject.trim().length &&
      !values.to.length &&
      !values.cc?.length &&
      !values.bcc?.length &&
      !values.attachments?.length
    ) {
      return draftIdRef.current;
    }

    hasUnsavedChangesRef.current = false;
    setHasUnsavedChanges(false);

    const run = (async () => {
      setIsSavingDraft(true);
      // The id this save was made under. When the composer was opened from a synced server
      // copy it is that copy's row id, and the save hands back the draft's own durable id.
      const requestedId = draftIdRef.current;
      try {
        const response = await createDraft({
          to: values.to.join(', '),
          cc: values.cc?.join(', '),
          bcc: values.bcc?.join(', '),
          subject: values.subject,
          message: html,
          attachments: await serializeFiles(values.attachments ?? []),
          id: draftIdRef.current,
          threadId: threadId ? threadId : null,
          fromEmail: values.fromEmail ? values.fromEmail : null,
          ...draftThreading,
          // A draft restored by undo-send saves under the account it was sent from.
          ...draftAccountInput(draftIdRef.current),
        });

        // The backend refuses to resurrect a draft whose send is queued
        // (`saved: false`): publish nothing as saved and keep the edits dirty.
        if ((response as { saved?: boolean } | undefined)?.saved === false) {
          hasUnsavedChangesRef.current = true;
          // Re-arm autosave with backoff so a queued send doesn't make us hammer the backend.
          if (mountedRef.current) {
            setSaveFailures((n) => n + 1);
            setHasUnsavedChanges(true);
          }
          return null;
        }
        const id = response?.id ?? draftIdRef.current ?? null;
        const isNewDraft = !!id && id !== draftIdRef.current;
        if (isNewDraft) {
          draftIdRef.current = id;
          // Never write into the URL after unmount: it would leak into the next composer.
          if (mountedRef.current) void setDraftId(id);
        }
        if (id) {
          // Publish the just-saved subject/body/recipients into the
          // draft cache immediately. Drafts-folder rows read
          // drafts.get (1h staleTime): without this they kept showing
          // the first autosave's empty subject / stale preview until a
          // folder refresh happened to refetch them.
          queryClient.setQueryData(
            trpc.drafts.get.queryKey({ id }),
            (old: Record<string, unknown> | undefined) => ({
              ...old,
              id,
              to: values.to,
              cc: values.cc ?? [],
              bcc: values.bcc ?? [],
              subject: values.subject,
              content: html,
              fromEmail: values.fromEmail || (old?.fromEmail as string | undefined),
            }),
          );
          void queryClient.invalidateQueries({
            queryKey: trpc.drafts.get.queryKey({ id }),
            refetchType: 'none',
          });
          void queryClient.invalidateQueries({ queryKey: trpc.drafts.list.queryKey() });
          void queryClient.invalidateQueries({ queryKey: trpc.mail.count.queryKey() });
          // Show the saved draft in its thread right now (one card, replacing the server copy it
          // was opened from) instead of after the thread refetch; the refetch below reconciles.
          const saveThreadId = threadId ?? draftThreading?.threadId;
          if (saveThreadId) {
            upsertDraftInThreadCache(
              queryClient,
              {
                thread: trpc.mail.get.queryKey({ id: saveThreadId }),
                forThread: trpc.drafts.forThread.queryKey({ threadId: saveThreadId }),
              },
              {
                id,
                replacesId: requestedId && requestedId !== id ? requestedId : null,
                threadId: saveThreadId,
                subject: values.subject,
                to: values.to,
                cc: values.cc,
                bcc: values.bcc,
                html,
                fromEmail: values.fromEmail,
                inReplyTo: draftThreading?.inReplyTo,
                references: draftThreading?.references,
                receivedOn: new Date().toISOString(),
              },
            );
          }
          if (isNewDraft) {
            // A brand-new row must appear in the Drafts folder without
            // waiting for a manual refresh. Edits to an existing draft
            // only update its cached payload above (rows subscribe to
            // that), so typing doesn't refetch the whole list per save.
            void queryClient.invalidateQueries({
              queryKey: trpc.mail.listThreads.infiniteQueryKey(),
            });
            // The Drafts row resolves via drafts.forThread(threadId =
            // the new draft's own id); drop any cached empty resolution
            // so the row opens instead of showing "Draft unavailable".
            void queryClient.invalidateQueries({
              queryKey: trpc.drafts.forThread.queryKey({ threadId: id }),
            });
            const threadingThreadId = threadId ?? draftThreading?.threadId;
            if (threadingThreadId) {
              void queryClient.invalidateQueries({
                queryKey: trpc.drafts.forThread.queryKey({ threadId: threadingThreadId }),
              });
              void queryClient.invalidateQueries({
                queryKey: trpc.mail.get.queryKey({ id: threadingThreadId }),
              });
            }
          }
        }
        saveErrorShownRef.current = false;
        if (mountedRef.current) { setSaveFailed(false); setSaveFailures(0); setLastSavedAt(Date.now()); }
        return id;
      } catch (error) {
        if (mountedRef.current) setSaveFailed(true);
        console.error('Error saving draft:', error);
        // Pre-send (force) failures are surfaced by the send path ("email not sent");
        // autosave failures toast here, once per failure episode.
        if (!force && !saveErrorShownRef.current) {
          toast.error(m['common.composer.failedToSaveDraft']());
          saveErrorShownRef.current = true;
        }
        // Keep it dirty so the next autosave retries instead of silently dropping changes.
        hasUnsavedChangesRef.current = true;
        if (mountedRef.current) {
          setSaveFailures((n) => n + 1);
          setHasUnsavedChanges(true);
        }
        // Null, not the stale id: nothing new was persisted, callers (send/close)
        // must not treat the previous draft as containing the current edits.
        return null;
      } finally {
        if (mountedRef.current) setIsSavingDraft(false);
        savingRef.current = null;
      }
    })();
    savingRef.current = run;
    return run;
  }, [
    getValues,
    editor,
    initialMessage,
    standalone,
    threadId,
    createDraft,
    setDraftId,
    queryClient,
    trpc,
    draftThreading,
  ]);

  const flushDraft = saveDraft;

  // Closing keeps the work: save the draft and go. Only ask when we couldn't save anything
  // (e.g. no recipient yet), because then closing really would lose the text.
  const handleClose = async () => {
    if (sendGuard.held || isLoading) return;
    const values = getValues();
    const hasContent = editor?.getText()?.trim() || (closeRef &&
      (values.subject.trim() || values.to.length || values.cc?.length || values.bcc?.length || values.attachments?.length));
    if (!hasContent) {
      onClose?.();
      return;
    }
    const id = await flushDraft({ force: !!closeRef });
    if (id) {
      toast(m['common.composer.draftSaved']());
      onClose?.();
    } else {
      setShowLeaveConfirmation(true);
    }
  };

  const confirmLeave = () => {
    setShowLeaveConfirmation(false);
    hasUnsavedChangesRef.current = false;
    discardedRef.current = true;
    onClose?.();
  };

  const cancelLeave = () => {
    setShowLeaveConfirmation(false);
  };

  const discardDraft = async () => {
    setShowDiscardConfirmation(false);
    discardedRef.current = true;
    hasUnsavedChangesRef.current = false;
    setHasUnsavedChanges(false);
    if (savingRef.current) await savingRef.current.catch(() => null);
    const id = draftIdRef.current;
    if (id) {
      // Every id this draft is known by: the one it was opened under (a synced server copy's
      // row id) and the durable local one a save returned.
      const ids = [
        ...new Set(
          [id, draftId, initialDraftId, openedDraftIdRef.current].filter((v): v is string => !!v),
        ),
      ];
      const discardThreadId = threadId ?? draftThreading?.threadId;
      const threadKeys = discardThreadId
        ? {
            thread: trpc.mail.get.queryKey({ id: discardThreadId }),
            forThread: trpc.drafts.forThread.queryKey({ threadId: discardThreadId }),
          }
        : null;
      // Nothing may fetch a draft we are deleting, and its card leaves the thread at once.
      ids.forEach(markDraftDiscarded);
      if (threadKeys) removeDraftsFromThreadCache(queryClient, threadKeys, ids);
      try {
        await deleteDraft({ id, ...draftAccountInput(id) });
        // Same refresh a successful send does (Drafts list + folder counts); the deleted
        // draft's own cached payload is removed rather than refetched (it no longer exists).
        void invalidateDraftDeletedQueries(queryClient, {
          lists: trpc.mail.listThreads.infiniteQueryKey(),
          counts: trpc.mail.count.queryKey(),
          draftLists: trpc.drafts.list.queryKey(),
          draftDetails: trpc.drafts.get.queryKey(),
          deleted: {
            ids,
            detailKey: (draft) => trpc.drafts.get.queryKey({ id: draft }),
            forThreadKey: (draft) => trpc.drafts.forThread.queryKey({ threadId: draft }),
          },
        });
        if (discardThreadId) {
          void queryClient.invalidateQueries({
            queryKey: trpc.mail.get.queryKey({ id: discardThreadId }),
          });
          void queryClient.invalidateQueries({
            queryKey: trpc.drafts.forThread.queryKey({ threadId: discardThreadId }),
          });
        }
      } catch (error) {
        console.error('Failed to delete draft:', error);
        // Not deleted: the draft is still there, so bring its card back and keep the composer.
        ids.forEach(unmarkDraftDiscarded);
        if (discardThreadId) {
          void queryClient.invalidateQueries({
            queryKey: trpc.mail.get.queryKey({ id: discardThreadId }),
          });
          void queryClient.invalidateQueries({
            queryKey: trpc.drafts.forThread.queryKey({ threadId: discardThreadId }),
          });
        }
        discardedRef.current = false;
        hasUnsavedChangesRef.current = true;
        setHasUnsavedChanges(true);
        toast.error(m['common.composer.deleteDraftFailed']());
        return;
      }
    }
    if (mountedRef.current) void setDraftId(null);
    toast(m['common.composer.draftDiscarded']());
    onClose?.();
  };

  const requestDiscard = () => {
    const hasContent = editor?.getText()?.trim().length > 0;
    if (hasContent || draftIdRef.current || hasUnsavedChangesRef.current || savingRef.current) setShowDiscardConfirmation(true);
    else onClose?.();
  };

  // Keep long-lived callbacks pointed at the latest closures (assigned after commit, not render).
  useLayoutEffect(() => {
    handleSendRef.current = handleSend;
    saveDraftRef.current = saveDraft;
    handleCloseRef.current = handleClose;
    if (closeRef) closeRef.current = handleClose;
    if (discardRef) discardRef.current = requestDiscard;
  });

  // Navigating away (closing the thread, switching threads) unmounts us without going through
  // handleClose. Flush whatever hasn't been autosaved yet instead of dropping it.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (hasUnsavedChangesRef.current && !discardedRef.current) {
        void saveDraftRef.current();
      }
    };
  }, []);

  useEffect(() => {
    if (!hasUnsavedChanges) return;

    const autoSaveTimer = setTimeout(() => {
      void saveDraft();
    }, autosaveDelay(saveFailures));

    return () => clearTimeout(autoSaveTimer);
  }, [hasUnsavedChanges, saveDraft, saveFailures]);

  // Only attach files pasted into this composer (it used to grab pastes anywhere on the page).
  // Images pasted into the editor itself are inlined by the editor, so leave those alone.
  useEffect(() => {
    const handlePasteFiles = (event: ClipboardEvent) => {
      const clipboardData = event.clipboardData;
      if (!clipboardData || !clipboardData.files.length) return;
      const target = event.target as Node | null;
      if (!target || !rootRef.current?.contains(target)) return;

      const pastedFiles = Array.from(clipboardData.files);
      const inEditor = !!editor?.view.dom.contains(target);
      if (inEditor && pastedFiles.every((f) => INLINE_IMAGE_TYPES.has(f.type))) return;

      event.preventDefault();
      void handleAttachment(pastedFiles);
      toast.success(m['common.composer.filesAttached']({ count: pastedFiles.length }));
    };

    document.addEventListener('paste', handlePasteFiles);
    return () => {
      document.removeEventListener('paste', handlePasteFiles);
    };
  }, [handleAttachment, editor]);


  const handleQualityChange = async (newQuality: ImageQuality) => {
    setImageQuality(newQuality);
    await processAndSetAttachments(originalAttachments, newQuality, true);
  };

  const replaceEmojiShortcodes = (text: string): string => {
    if (!text.trim().length || !text.includes(':')) return text;
    return text.replace(shortcodeRegex, (match, shortcode): string => {
      const emoji = gitHubEmojis.find(
        (e) => e.shortcodes.includes(shortcode) || e.name === shortcode,
      );
      return emoji?.emoji ?? match;
    });
  };

  const labelFor = (email: string) =>
    email.match(/^"?(.*?)"?\s*<[^>]+>$/)?.[1] || displayNames?.get(email.toLowerCase()) || email;
  const noReplyRecipients = (toEmails ?? []).filter((email) => isLikelyNoReply(email));
  const status = (
    <span
      className="text-muted-foreground shrink-0 text-sm whitespace-nowrap @max-[520px]/composer:sr-only"
      aria-live="polite"
    >
      {draftStatus === 'failed' ? (
        <button type="button" className="text-destructive underline" onClick={() => void flushDraft({ force: true })}>
          {m['common.composer.draftSaveFailedRetry']()}
        </button>
      ) : draftStatus === 'saving' ? (
        m['common.composer.savingDraft']()
      ) : draftStatus === 'synced' ? (
        m['common.composer.draftSynced']()
      ) : draftStatus === 'offline' ? (
        m['common.composer.draftWaitingForConnection']()
      ) : draftStatus === 'savedLocal' ? (
        m['common.composer.draftSavedOnThisMac']()
      ) : (
        ''
      )}
    </span>
  );
  addLinkRef.current = async (drive, name, id) => {
    setLinking((n) => n + 1);
    await attempt(async () => {
      const file = await id();
      if (!file || editor.isDestroyed) return;
      const { url, expires_at } = await linkTo(drive, file);
      if (editor.isDestroyed) return;
      editor.chain().focus().insertContent([
        { type: 'text', text: name, marks: [{ type: 'link', attrs: { href: url } }] },
        { type: 'text', text: ' ' },
      ]).run();
      toast.success(m['common.files.linkAdded'](), { description: linkUntil(expires_at) });
    });
    setLinking((n) => n - 1);
  };
  const mode = replyContext?.mode;
  const modeLabel =
    mode === 'forward'
      ? m['common.composer.forward']()
      : mode === 'replyAll'
        ? m['common.composer.replyAll']()
        : m['common.composer.reply']();
  const setPeople = (field: 'to' | 'cc' | 'bcc') => (emails: string[]) => {
    setValue(field, emails);
    setHasUnsavedChanges(true);
  };
  const sendBlocked = isLoading || settingsLoading || choosingAlias || senderBlocked || linking > 0;
  const ready = toEmails.length > 0;
  // Answering one person, the headline already says who: the address row waits for a click.
  const addressed = !replyContext || mode !== 'reply' || showRecipients || toEmails.length !== 1;

  return (
    <div
      ref={rootRef}
      data-composer=""
      onDragOver={(event) => {
        // Only files; text/links dragged around the editor keep their own behavior.
        if (!event.dataTransfer.types.includes('Files')) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = 'copy';
      }}
      onDrop={(event) => {
        const files = Array.from(event.dataTransfer.files ?? []);
        if (!files.length) return;
        // The editor inlines dropped images at the caret itself.
        const inEditor = !!editor?.view.dom.contains(event.target as Node);
        if (inEditor && files.every((f) => INLINE_IMAGE_TYPES.has(f.type))) return;
        event.preventDefault();
        void handleAttachment(files);
        toast.success(m['common.composer.filesAttached']({ count: files.length }));
      }}
      className={cn(
        '@container/composer relative flex w-full flex-col',
        replyContext ? 'max-h-[min(520px,70dvh)] gap-1' : 'min-h-0',
        className,
      )}
    >
      {replyContext ? (
        <div className="flex h-10 shrink-0 items-center gap-2">
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                className="hover:bg-accent -ml-2 flex h-8 shrink-0 items-center gap-1 rounded-full px-2 text-[15px] font-semibold"
                aria-label={m['common.composer.changeReplyType']({ mode: modeLabel })}
              >
                {modeLabel}
                <ChevronDown className="text-muted-foreground size-3.5" />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start">
              <DropdownMenuItem onClick={() => replyContext.onModeChange('reply')}>
                <Reply /> {m['common.composer.reply']()}
              </DropdownMenuItem>
              {replyContext.canReplyAll ? (
                <DropdownMenuItem onClick={() => replyContext.onModeChange('replyAll')}>
                  <ReplyAll /> {m['common.composer.replyAll']()}
                </DropdownMenuItem>
              ) : null}
              <DropdownMenuItem onClick={() => replyContext.onModeChange('forward')}>
                <Forward /> {m['common.composer.forward']()}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          {!addressed ? (
            <button
              type="button"
              title={toEmails[0]}
              aria-label={m['common.composer.editToRecipients']()}
              className="text-muted-foreground hover:text-foreground min-w-0 truncate text-[15px]"
              onClick={() => setShowRecipients(true)}
            >
              {labelFor(toEmails[0]!)}
            </button>
          ) : null}
          <span className="ml-auto" />
          {status}
          <button
            type="button"
            className={iconButton}
            onClick={requestDiscard}
            disabled={isLoading}
            aria-label={m['common.composer.discardDraft']()}
            title={m['common.composer.discardDraft']()}
          >
            <Trash2 className="size-[18px]" />
          </button>
          <button
            type="button"
            className={cn(iconButton, '-mr-2')}
            onClick={() => void handleClose()}
            aria-label={m['common.composer.closeAndKeepDraft']()}
            title={m['common.composer.closeDraftKeptEsc']()}
          >
            <X className="size-[18px]" />
          </button>
        </div>
      ) : null}

      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
        <SenderPicker
          aliases={aliases}
          problem={sendersLoaded ? senderIssue : null}
          canRetry={senderError || (sendersLoaded && !aliases.length)}
          recipientDomain={toEmails?.[0]?.split('@')[1]?.replace(/>$/, '')}
          value={fromEmail || ''}
          disabled={isLoading}
          refresh={refreshAliases}
          pending={choosingAlias}
          onPending={(pending) => {
            choosingAliasRef.current = pending;
            setChoosingAlias(pending);
          }}
          onSelect={(address) => {
            setValue('fromEmail', address, { shouldDirty: true });
            hasUnsavedChangesRef.current = true;
            setHasUnsavedChanges(true);
          }}
        />
        {addressed ? (
          <div className="shrink-0 space-y-1">
            <RecipientField
              id="to"
              label={m['common.mailDisplay.to']()}
              value={toEmails}
              onChange={setPeople('to')}
              labelFor={labelFor}
              inputRef={toInputRef}
            >
              <span className="flex shrink-0 gap-3 pl-3">
                {(
                  [
                    ['cc', m['common.mailDisplay.cc'](), showCc, setShowCc],
                    ['bcc', m['common.mailDisplay.bcc'](), showBcc, setShowBcc],
                  ] as const
                ).map(([id, label, shown, show]) => (
                  <button
                    key={id}
                    type="button"
                    aria-expanded={shown}
                    aria-controls={`composer-${id}`}
                    className={cn(
                      'h-9 text-[15px]',
                      shown ? 'font-semibold' : 'text-muted-foreground hover:text-foreground',
                    )}
                    onClick={() => show(!shown)}
                  >
                    {label}
                  </button>
                ))}
              </span>
            </RecipientField>
            {showCc && (
              <RecipientField
                id="cc"
                label={m['common.mailDisplay.cc']()}
                value={ccEmails ?? []}
                onChange={setPeople('cc')}
                labelFor={labelFor}
              />
            )}
            {showBcc && (
              <RecipientField
                id="bcc"
                label={m['common.mailDisplay.bcc']()}
                value={bccEmails ?? []}
                onChange={setPeople('bcc')}
                labelFor={labelFor}
              />
            )}
          </div>
        ) : null}

        {noReplyRecipients.length > 0 ? (
          <p className="text-warning flex shrink-0 items-start gap-2 py-1 text-sm">
            <TriangleAlert className="mt-0.5 size-4 shrink-0" />
            {noReplyRecipients.length === 1
              ? m['common.composer.noReplySingular']({ address: noReplyRecipients[0] })
              : m['common.composer.noReplyPlural']({ count: noReplyRecipients.length })}
          </p>
        ) : null}

        {!activeReplyId || mode === 'forward' ? (
          <input
            aria-label={m['common.composer.subject']()}
            className={cn(
              'placeholder:text-muted-foreground h-9 w-full shrink-0 bg-transparent text-[17px] font-semibold outline-none placeholder:font-normal',
              !replyContext && 'border-border mt-2 h-12 border-b pb-2',
            )}
            placeholder={m['common.composer.subject']()}
            value={subjectInput}
            onChange={(e) => {
              const value = replaceEmojiShortcodes(e.target.value);
              setValue('subject', value);
              setHasUnsavedChanges(true);
            }}
          />
        ) : null}

        <div className="ai-sweep" aria-hidden="true" />
        <div className={cn('w-full flex-1', replyContext ? 'pt-1' : 'min-h-[150px] pt-5', editorClassName)}>
          <EditorContent editor={editor} className="h-full w-full max-w-full overflow-x-auto" />
        </div>

        {forwardedAttachments?.length || attachments?.length ? (
          <div className="shrink-0 pt-3">
            <ul className="flex flex-wrap gap-2" aria-label={m['common.composer.attachments']()}>
              {forwardedAttachments?.map((file) => (
                <FileChip
                  key={file.key}
                  name={file.filename}
                  size={file.size}
                  removeLabel={m['common.composer.dontForward']({ filename: file.filename })}
                  onRemove={
                    onRemoveForwardedAttachment && (() => onRemoveForwardedAttachment(file.key))
                  }
                />
              ))}
              {attachments?.map((file: File, index: number) => (
                <FileChip
                  key={getAttachmentKey(file)}
                  name={file.name}
                  size={file.size}
                  image={file.type.startsWith('image/') ? file : undefined}
                  removeLabel={m['common.composer.removeAttachment']({ name: file.name })}
                  onRemove={() =>
                    void removeAttachment(index).catch((error) => {
                      console.error('Failed to remove attachment:', error);
                      toast.error(m['common.composer.failedToRemoveAttachment']());
                    })
                  }
                />
              ))}
            </ul>
            {attachments?.some((file: File) => file.type.startsWith('image/')) ? (
              <ImageCompressionSettings
                quality={imageQuality}
                onQualityChange={(quality) => void handleQualityChange(quality)}
              />
            ) : null}
          </div>
        ) : null}
      </div>

      {/* Tools and Send */}
      <div className="relative flex shrink-0 flex-col gap-2 pt-3">
        {toggleToolbar && <Toolbar editor={editor} />}
        <div className="flex items-center gap-2">
          <div className="-ml-2 flex min-w-0 flex-1 flex-wrap items-center gap-0.5">
            <button
              type="button"
              className={cn(iconButton, toggleToolbar && 'bg-accent text-foreground')}
              aria-pressed={toggleToolbar}
              aria-label={m['common.composer.formattingOptions']()}
              title={m['common.composer.formattingOptions']()}
              onClick={() => setToggleToolbar(!toggleToolbar)}
            >
              <Baseline className="size-[18px]" />
            </button>
            <button
              type="button"
              className={iconButton}
              title={m['common.composer.attachFiles']()}
              aria-label={m['common.composer.attachFiles']()}
              onClick={() => fileInputRef.current?.click()}
            >
              <Paperclip className="size-[18px]" />
            </button>
            {drives.length > 0 && (
              <button
                type="button"
                className={iconButton}
                title={m['common.files.attachFrom']()}
                aria-label={m['common.files.attachFrom']()}
                onClick={() => setPicking(true)}
              >
                <Folder className="size-[18px]" />
              </button>
            )}
            {picking && drives.length > 0 && (
              <PickDialog
                title={m['common.files.attachFrom']()}
                drives={drives}
                onClose={() => setPicking(false)}
                actions={(drive, entry) => (
                  <>
                    {drive.links && (
                      <Button variant="secondary" disabled={!entry?.mine} onClick={() => {
                        setPicking(false);
                        void addLinkRef.current(drive, entry!.name, async () => entry!.id);
                      }}>{m['common.files.sendLink']()}</Button>
                    )}
                    <Button disabled={!entry} onClick={() => {
                      setPicking(false);
                      setLinking((n) => n + 1);
                      void attempt(async () => handleAttachment([await openEntry(drive, entry!)])).then(() => setLinking((n) => n - 1));
                    }}>{m['common.files.attach']()}</Button>
                  </>
                )}
              />
            )}
            <TemplateButton
              editor={editor}
              subject={subjectInput}
              setSubject={(value) => {
                setValue('subject', value);
                hasUnsavedChangesRef.current = true;
                setHasUnsavedChanges(true);
              }}
              to={toEmails}
              cc={ccEmails ?? []}
              bcc={bccEmails ?? []}
              setRecipients={(field, val) => {
                setValue(field, val);
                if (field === 'cc') setShowCc(true);
                if (field === 'bcc') setShowBcc(true);
                hasUnsavedChangesRef.current = true;
                setHasUnsavedChanges(true);
              }}
            />
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <button
                  type="button"
                  className={iconButton}
                  title={m['common.composer.scheduleSend']()}
                  aria-label={m['common.composer.scheduleSend']()}
                  disabled={sendBlocked}
                >
                  <Clock className="size-[18px]" />
                </button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start">
                {schedulePresets(new Date(), mailTimezone).map((preset) => (
                  <DropdownMenuItem
                    key={preset.id}
                    onSelect={() => void handleSend(preset.at.toISOString())}
                  >
                    {preset.id === 'tomorrowMorning' ? m['common.composer.scheduleTomorrowMorning']() : m['common.composer.scheduleMondayMorning']()} · {formatDateTime(preset.at)}
                  </DropdownMenuItem>
                ))}
                <DropdownMenuItem onSelect={() => setShowScheduleDialog(true)}>
                  {m['common.composer.scheduleCustom']()}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
            <SnoozeDialog
              open={showScheduleDialog}
              onOpenChange={setShowScheduleDialog}
              title={m['common.composer.scheduleSend']()}
              description={m['common.composer.scheduleDescription']()}
              confirmLabel={m['common.composer.scheduleConfirm']()}
              onConfirm={(at) => void handleSend(at.toISOString())}
            />
            {smart.get('proof') !== 'off' && (
              <Proofread key={smart.account + smart.scope} onDevice={smart.scope === 'apple'} gate={proofGate} automatic={smart.get('proof') === 'auto'} disabled={isLoading}
                read={() => {
                  const values = getValues();
                  return {
                    subject: values.subject, body: editor.getText(),
                    attachments: (values.attachments?.length ?? 0) + (forwardedAttachments?.length ?? 0),
                    recipients: values.to.map(address => displayNames?.get(address.toLowerCase()) || address.split('@')[0]).map(name=>name.split('<')[0].trim()),
                  };
                }}
              />
            )}
            {smart.style && smart.get('style') === 'manual' && (
              <button type="button" aria-label={m['common.composer.myStyle']()} aria-pressed={personalize} title={m['common.composer.myStyleTitle']()}
                className={cn(iconButton, personalize && 'bg-accent text-foreground')}
                onClick={() => setPersonalize(!personalize)}>
                <PenLine className="size-[18px]" />
              </button>
            )}
            <ComposerAI
              guidance={useStyle ? smart.style : ''}
              key={JSON.stringify([threadId,activeReplyId,replyContext?.mode])}
              replyId={replyContext && replyContext.mode !== 'forward' ? activeReplyId ?? undefined : undefined}
              hasDraft={!editor.isEmpty}
              disabled={isLoading}
              context={(draftOnly) => {
                aiSnapshot.current = {
                  text: editor.getText(),
                  subject: getValues('subject'),
                  to: JSON.stringify(getValues('to')),
                };
                const draft = editor.getText();
                if (!replyContext || draftOnly) return draft;
                const original = emailData?.messages.find((message) => message.id === activeReplyId);
                return [original && 'Original email\n' + contextFor([original]), draft && 'My draft\n' + draft]
                  .filter(Boolean).join('\n\n');
              }}
              onApply={(text, subject) => {
                if (isLoading || sendGuard.held || discardedRef.current || editor.isDestroyed || aiSnapshot.current.text !== editor.getText() ||
                  aiSnapshot.current.subject !== getValues('subject') ||
                  aiSnapshot.current.to !== JSON.stringify(getValues('to'))) return false;
                const to = getValues('to');
                const recipient = to.length === 1 ? labelFor(to[0]) : undefined;
                // The sign-off carries the display name of the account the mail goes out from.
                const from = getValues('fromEmail')?.toLowerCase();
                const senderName = aliases?.find((a) => a.email.toLowerCase() === from)?.name?.trim() || undefined;
                const fields = subject
                  ? { subject: cleanSubjectLine(text) || undefined, body: undefined }
                  : draftFields(text, getValues('subject'), !!replyContext || !!draftThreading?.replyToMessageId, recipient, senderName);
                if (fields.subject) setValue('subject', fields.subject, { shouldDirty: true });
                if (fields.body) editor.chain().setContent(textDoc(fields.body), true).focus('end').run();
                if (!fields.subject && !fields.body) return true;
                hasUnsavedChangesRef.current = true;
                setHasUnsavedChanges(true);
                return true;
              }}
            />
            <input
              type="file"
              className="hidden"
              multiple
              ref={fileInputRef}
              onChange={(event) => {
                const files = Array.from(event.target.files ?? []);
                // Picking the same file again after removing it must still fire a change.
                event.target.value = '';
                if (files.length) void handleAttachment(files);
              }}
            />
          </div>
          {!replyContext && status}
          <Button
            title={m['common.composer.sendShortcut']()}
            variant={ready ? 'default' : 'secondary'}
            className="h-9 shrink-0 rounded-full px-4 text-[15px]"
            onClick={() => void handleSend()}
            disabled={sendBlocked}
          >
            <Send /> {m['common.composer.send']()}
          </Button>
        </div>
      </div>

      <Dialog open={showLeaveConfirmation} onOpenChange={setShowLeaveConfirmation}>
        <DialogContent className="sm:max-w-[425px]">
          <DialogHeader>
            <DialogTitle>{m['common.composer.closeWithoutSaving']()}</DialogTitle>
            <DialogDescription>
              {m['common.composer.leaveDescription']()}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter className="mt-2">
            <Button variant="outline" onClick={cancelLeave}>
              {m['common.composer.keepWriting']()}
            </Button>
            <Button variant="destructive" onClick={confirmLeave}>
              {m['common.composer.closeAndLose']()}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={showDiscardConfirmation} onOpenChange={setShowDiscardConfirmation}>
        <DialogContent className="sm:max-w-[425px]">
          <DialogHeader>
            <DialogTitle>{m['common.composer.discardThisDraft']()}</DialogTitle>
            <DialogDescription>
              {m['common.composer.discardDescription']()}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter className="mt-2">
            <Button variant="outline" onClick={() => setShowDiscardConfirmation(false)}>
              {m['common.actions.cancel']()}
            </Button>
            <Button variant="destructive" onClick={() => void discardDraft()}>
              {m['common.composer.discard']()}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={showAttachmentWarning} onOpenChange={setShowAttachmentWarning}>
        <DialogContent className="sm:max-w-[425px]">
          <DialogHeader>
            <DialogTitle>{m['common.composer.attachmentWarning']()}</DialogTitle>
            <DialogDescription>{m['common.composer.attachmentWarningDescription']()}</DialogDescription>
          </DialogHeader>
          <DialogFooter className="mt-2">
            <Button
              variant="outline"
              onClick={() => {
                setShowAttachmentWarning(false);
              }}
            >
              {m['common.composer.attachmentRecheck']()}
            </Button>
            <Button
              onClick={() => {
                setShowAttachmentWarning(false);
                void proceedWithSend(pendingScheduleRef.current);
              }}
            >
              {m['common.composer.attachmentSendAnyway']()}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}

const iconButton =
  'text-muted-foreground hover:bg-accent hover:text-foreground inline-flex size-9 shrink-0 items-center justify-center rounded-full transition-colors disabled:opacity-40';

function FileChip({
  name,
  size,
  image,
  removeLabel,
  onRemove,
}: {
  name: string;
  size: number;
  image?: File;
  removeLabel: string;
  onRemove?: () => void;
}) {
  const [preview, setPreview] = useState<string>();
  useEffect(() => {
    if (!image) return;
    const url = URL.createObjectURL(image);
    setPreview(url);
    return () => URL.revokeObjectURL(url);
  }, [image]);
  return (
    <li title={name} className="bg-muted flex h-[50px] max-w-[330px] min-w-0 items-center gap-3 rounded-xl py-1.5 pr-1.5 pl-3">
      {preview ? <img src={preview} alt="" className="-ml-1 size-9 shrink-0 rounded-lg object-cover" /> : null}
      <span className="min-w-0 flex-1">
        <span className="block truncate text-sm font-semibold">{name}</span>
        <span className="text-muted-foreground block text-sm leading-tight">{formatFileSize(size)}</span>
      </span>
      {onRemove ? (
        <button type="button" className={cn(iconButton, 'size-8')} aria-label={removeLabel} onClick={onRemove}>
          <X className="size-4" />
        </button>
      ) : null}
    </li>
  );
}
