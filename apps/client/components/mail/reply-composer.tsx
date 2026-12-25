import { m } from '@/paraglide/messages';
import { signatureHtml } from '@/lib/mail-signature';
import { formatDateTime } from '@/lib/utils';
import { ReplyLoading } from './quick-ai';
import {
  buildForwardedOriginal,
  buildNameDirectory,
  buildQuotedOriginal,
  buildReplyRecipients,
  buildReplySubject,
  isInlineAttachment,
  isReplyMode,
  parseAddressList,
  pickFromAddress,
  pickResumableDraft,
  stripQuotedOriginal,
  toSender,
  type ReplyMode,
} from '@/lib/reply';
import { useActiveConnection } from '@/hooks/use-connections';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { runPendingSend } from '@/lib/pending-send';
import { rememberDraftAccount } from '@/lib/draft-account';
import { createPendingSendUi } from '@/lib/pending-send-ui';
import { invalidateOutboxQueries } from '@/hooks/use-outbox';
import { useEmailAliases } from '@/hooks/use-email-aliases';
import { EmailComposer } from '../create/email-composer';
import { useTRPC } from '@/providers/query-provider';
import { useEffect, useMemo, useState } from 'react';
import { useSettings } from '@/hooks/use-settings';
import { Button } from '@/components/ui/button';
import { useThread } from '@/hooks/use-threads';
import { serializeFiles } from '@/lib/schemas';
import { useDraft } from '@/hooks/use-drafts';
import type { ParsedMessage } from '@/types';
import { parseAsString, useQueryState, useQueryStates } from 'nuqs';
import { removeDraftsFromThreadCache } from '@/lib/draft-cache';
import { markDraftDiscarded } from '@/lib/discarded-drafts';
import { invalidateDraftDeletedQueries } from '@/hooks/draft-invalidation';

/** Bound the wait for thread draft metadata. Sender selection always waits for local aliases. */
const ALIAS_WAIT_MS = 1500;

/** Content of a reply whose send was undone or failed, so reopening the composer restores it. */
interface RestoreStash {
  to: string[];
  cc: string[];
  bcc: string[];
  subject: string;
  message: string;
  attachments: File[];
  fromEmail?: string;
  draftId?: string | null;
  removedForwardKeys: string[];
}
const restoreStash = new Map<string, RestoreStash>();

const draftAttachmentsToFiles = (
  attachments: { filename: string; mimeType: string; body: string }[] | undefined,
): File[] =>
  (attachments ?? []).flatMap((att) => {
    if (!att.body) return [];
    try {
      const bytes = Uint8Array.from(atob(att.body), (c) => c.charCodeAt(0));
      return [new File([bytes], att.filename, { type: att.mimeType })];
    } catch (error) {
      console.error('Failed to restore draft attachment', att.filename, error);
      return [];
    }
  });

const addressesOf = (value: string | string[] | undefined | null): string[] => {
  if (!value) return [];
  const list = Array.isArray(value) ? value : [value];
  return list.flatMap((entry) => parseAddressList(entry).map((s) => s.email));
};

interface ReplyComposeProps {
  messageId?: string;
}

export default function ReplyCompose({ messageId }: ReplyComposeProps) {
  const [mode] = useQueryState('mode');
  const [draftId, setDraftId] = useQueryState('draftId');
  const [threadId] = useQueryState('threadId');
  const { data: emailData, drafts } = useThread(threadId);
  const aliasesQuery = useEmailAliases();
  const trpc = useTRPC();

  const replyMode = isReplyMode(mode) ? mode : null;
  const replyToMessage =
    (messageId && emailData?.messages.find((msg) => msg.id === messageId)) || emailData?.latest;

  // If the thread already has a draft for this reply, resume it instead of starting a second
  // one. Thread messages only carry the draft's *message* id, so ask the server for draft ids.
  const resumable =
    !draftId && replyMode && replyToMessage
      ? pickResumableDraft(
          drafts as ParsedMessage[],
          replyToMessage,
          replyMode,
          replyToMessage.id === emailData?.latest?.id,
        )
      : undefined;
  const threadDraftsQuery = useQuery(
    trpc.drafts.forThread.queryOptions(
      { threadId: threadId ?? '' },
      { enabled: !!threadId && !!resumable, staleTime: 30_000 },
    ),
  );
  const resumeDraftId = resumable
    ? threadDraftsQuery.data?.find((d) => d.messageId === resumable.id)?.draftId
    : undefined;
  // Load the full draft (including attachment contents) for both an explicit draftId and a
  // resumed one; thread messages only have attachment metadata, and autosaving without the
  // files would strip them from the draft.
  const draftQuery = useDraft(draftId ?? resumeDraftId ?? null);

  // Wait (briefly) for aliases so reply-all can strip every one of your own addresses, and for
  // an existing draft so we open it instead of a blank reply. Once shown, never unmount again
  // just because a query refetches - that's what used to wipe text mid-typing.
  const [aliasWaitOver, setAliasWaitOver] = useState(false);
  useEffect(() => {
    const t = setTimeout(() => setAliasWaitOver(true), ALIAS_WAIT_MS);
    return () => clearTimeout(t);
  }, []);
  const aliasesReady = aliasesQuery.isFetched && !aliasesQuery.isError;
  const draftReady = !(draftId ?? resumeDraftId) || !draftQuery.isLoading;
  const threadDraftsReady =
    !resumable || threadDraftsQuery.isFetched || threadDraftsQuery.isError || aliasWaitOver;
  const ready = !!replyMode && !!replyToMessage && aliasesReady && draftReady && threadDraftsReady;
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (ready) setShown(true);
  }, [ready]);

  if (!replyMode || !emailData || !replyToMessage) return null;
  if (aliasesQuery.isError && !shown) {
    return (
      <div role="alert" className="flex items-center justify-between gap-2 p-3 text-sm">
        {m['common.composer.addressCheckFailed']()}
        <Button type="button" size="xs" onClick={() => void aliasesQuery.refetch()}>{m['common.actions.retry']()}</Button>
      </div>
    );
  }
  // Never open a blank composer on top of an existing draft id: the first autosave would
  // overwrite the draft with the empty reply.
  if (draftId && draftQuery.isError && !shown) {
    return (
      <div className="flex items-center justify-between gap-3 bg-muted rounded-2xl px-4 py-3 text-sm">
        <span className="text-subtle">{m['common.composer.draftCouldNotLoad']()}</span>
        <div className="flex gap-2">
          <Button size="xs" variant="secondary" onClick={() => void draftQuery.refetch()}>
            {m['common.actions.retry']()}
          </Button>
          <Button size="xs" variant="ghost" onClick={() => void setDraftId(null)}>
            {m['common.composer.startNewReply']()}
          </Button>
        </div>
      </div>
    );
  }
  if (!ready && !shown) {
    return (
      <div className={replyMode === 'forward' ? 'min-h-[378px] w-full' : 'min-h-[309px] w-full'}>
        <ReplyLoading />
      </div>
    );
  }

  return (
    <ReplyComposerBody
      mode={replyMode}
      replyToMessage={replyToMessage}
      threadMessages={emailData.messages}
      draft={draftId || resumeDraftId ? draftQuery.data : undefined}
      // Only resume when we know the draft's id; otherwise editing it would fork a duplicate.
      // If the full draft couldn't be loaded, only fall back to the thread copy when it has no
      // attachments (that copy has no file contents, so saving it would drop them).
      resume={
        resumable && resumeDraftId && (draftQuery.data || !resumable.attachments?.length)
          ? { draftId: resumeDraftId, message: resumable }
          : undefined
      }
    />
  );
}

function ReplyComposerBody({
  mode,
  replyToMessage,
  threadMessages,
  draft,
  resume,
}: {
  mode: ReplyMode;
  replyToMessage: ParsedMessage;
  threadMessages: ParsedMessage[];
  draft?: {
    fromEmail?: string;
    to?: string[];
    cc?: string[];
    bcc?: string[];
    subject?: string;
    content?: string;
    attachments?: { filename: string; mimeType: string; body: string }[];
  };
  resume?: { draftId: string; message: ParsedMessage };
}) {
  const [, setMode] = useQueryState('mode');
  const [, setDraftId] = useQueryState('draftId');
  const [threadId, setThreadId] = useQueryState('threadId');
  const [, setActiveReplyId] = useQueryState('activeReplyId');
  const [, setComposerState] = useQueryStates({
    mode: parseAsString,
    draftId: parseAsString,
    activeReplyId: parseAsString,
  });
  const { refetch } = useThread(threadId);
  const { data: aliases } = useEmailAliases();
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const { mutateAsync: sendEmail } = useMutation(trpc.mail.send.mutationOptions());
  const { mutateAsync: undoSend } = useMutation(trpc.outbox.undoSend.mutationOptions());
  const { data: activeConnection } = useActiveConnection();
  const { data: settings, isLoading: settingsLoading } = useSettings();

  const ownAddresses = useMemo(
    () =>
      [activeConnection?.email, ...(aliases ?? []).map((a) => a.email)].filter(
        (e): e is string => !!e,
      ),
    [activeConnection?.email, aliases],
  );
  const names = useMemo(() => buildNameDirectory(threadMessages), [threadMessages]);

  // Recipients/subject for the current mode. Keyed on the message *id* so a background refetch
  // (new object, same message) never resets what the user has edited.
  const replyToId = replyToMessage.id;
  const prefill = useMemo(() => {
    const { to, cc } = buildReplyRecipients(replyToMessage, mode, ownAddresses);
    return {
      key: `${mode}:${replyToId}`,
      to: to.map((r) => r.email),
      cc: cc.map((r) => r.email),
      subject: buildReplySubject(replyToMessage.subject, mode),
      fromEmail: pickFromAddress(replyToMessage, aliases),
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode, replyToId, ownAddresses, aliases]);

  const canReplyAll = useMemo(() => {
    const { to, cc } = buildReplyRecipients(replyToMessage, 'replyAll', ownAddresses);
    return to.length + cc.length > 1;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [replyToId, ownAddresses]);

  // Snapshot the starting content once, at mount. Priority: content restored from an undone/
  // failed send > the open draft > a fresh reply.
  const [initial] = useState(() => {
    const stash = restoreStash.get(replyToId);
    if (stash) {
      restoreStash.delete(replyToId);
      return {
        ...stash,
        fromEmail: stash.fromEmail ?? prefill.fromEmail,
        draftId: stash.draftId ?? undefined,
      };
    }
    if (draft) {
      return {
        to: addressesOf(draft.to),
        cc: addressesOf(draft.cc),
        bcc: addressesOf(draft.bcc),
        subject: draft.subject || prefill.subject,
        message: stripQuotedOriginal(draft.content ?? ''),
        attachments: draftAttachmentsToFiles(draft.attachments),
        fromEmail: draft.fromEmail || prefill.fromEmail,
        draftId: resume?.draftId as string | undefined,
        removedForwardKeys: [] as string[],
      };
    }
    if (resume) {
      const d = resume.message;
      return {
        to: (d.to ?? []).map((r) => r.email),
        cc: (d.cc ?? []).map((r) => r.email),
        bcc: (d.bcc ?? []).map((r) => r.email),
        subject: d.subject || prefill.subject,
        message: stripQuotedOriginal(d.decodedBody ?? ''),
        attachments: [] as File[],
        fromEmail: d.sender?.email || prefill.fromEmail,
        draftId: resume.draftId as string | undefined,
        removedForwardKeys: [] as string[],
      };
    }
    return {
      to: prefill.to,
      cc: prefill.cc,
      bcc: [] as string[],
      subject: prefill.subject,
      message: '',
      attachments: [] as File[],
      fromEmail: prefill.fromEmail,
      draftId: undefined as string | undefined,
      removedForwardKeys: [] as string[],
    };
  });

  // Forwards carry the original's attachments (inline images are already in the body).
  // The user can drop any of them before sending.
  const [removedForwardKeys, setRemovedForwardKeys] = useState<string[]>(
    initial.removedForwardKeys,
  );
  const originalAttachments = useMemo(
    () =>
      (replyToMessage.attachments ?? [])
        .filter((a) => a.filename && !isInlineAttachment(a))
        .map((a, i) => ({
          key: `${i}:${a.filename}:${a.size}`,
          filename: a.filename,
          size: a.size,
        })),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [replyToId],
  );
  const forwardedAttachments =
    mode === 'forward'
      ? originalAttachments.filter((a) => !removedForwardKeys.includes(a.key))
      : [];

  const draftThreading = useMemo(
    () => ({
      inReplyTo: replyToMessage.messageId || undefined,
      references:
        [...(replyToMessage.references?.split(/\s+/) ?? []), replyToMessage.messageId]
          .filter(Boolean)
          .join(' ') || undefined,
      replyToMessageId: replyToMessage.id,
      isForward: mode === 'forward',
    }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [replyToId, mode],
  );

  const close = () => {
    void setComposerState({ mode: null, draftId: null, activeReplyId: null });
  };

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
    if (!activeConnection?.email) return;

    // Capture everything now; the composer unmounts before the delayed send runs.
    const original = replyToMessage;
    const sendMode = mode;
    const sendThreadId = threadId;
    const fromEmail =
      data.fromEmail || pickFromAddress(original, aliases) || activeConnection.email;

    const emaylSignature = settings?.settings.emaylSignature
      ? `<p style="color: #666; font-size: 12px;">Sent via <a href="https://emayler.com/openmayl" style="color: #0066cc; text-decoration: none;">OpenMayl</a></p>`
      : '';
    const originalDate = original.receivedOn
      ? formatDateTime(original.receivedOn)
      : '';
    const originalHtml =
      sendMode === 'forward'
        ? buildForwardedOriginal({
            sender: original.sender,
            date: originalDate,
            subject: original.subject,
            to: original.to,
            cc: original.cc,
            body: original.decodedBody,
          })
        : buildQuotedOriginal({
            sender: original.sender,
            date: originalDate,
            body: original.decodedBody,
          });

    const stash: RestoreStash = {
      to: data.to,
      cc: data.cc ?? [],
      bcc: data.bcc ?? [],
      subject: data.subject,
      message: data.message,
      attachments: data.attachments,
      fromEmail: data.fromEmail,
      draftId: data.draftId,
      removedForwardKeys,
    };
    const reopen = (draftIdOverride?: string) => {
      restoreStash.set(original.id, stash);
      if (sendThreadId) void setThreadId(sendThreadId);
      void setMode(sendMode);
      void setActiveReplyId(original.id);
      void setDraftId(draftIdOverride ?? data.draftId ?? null);
    };

    const payload = {
      to: data.to.map((email) => toSender(email, names)),
      cc: data.cc?.map((email) => toSender(email, names)),
      bcc: data.bcc?.map((email) => toSender(email, names)),
      subject: data.subject,
      message: data.message + signatureHtml(settings?.settings.personalSignature) + emaylSignature,
      attachments: await serializeFiles(data.attachments),
      fromEmail,
      draftId: data.draftId ?? undefined,
      headers: {
        'In-Reply-To': original.messageId ?? '',
        References: [
          ...(original.references ? original.references.split(/\s+/) : []),
          original.messageId,
        ]
          .filter(Boolean)
          .join(' '),
      },
      threadId: original.threadId,
      isForward: sendMode === 'forward',
      originalMessage: originalHtml,
      replyToMessageId: original.id,
      forwardAttachments:
        sendMode === 'forward'
          ? forwardedAttachments.map(({ filename, size }) => ({ filename, size }))
          : undefined,
    };

    // Close right away. The engine holds the message in Outbox for the undo window and its
    // worker sends it; the toast is only a view. The account is captured here, at Send.
    close();
    const accountId = activeConnection.id;
    const seconds = Number(settings?.settings.undoSeconds ?? 5);
    const sentThreadId = original.threadId ?? sendThreadId;
    const sentDraftIds = [data.draftId, resume?.draftId, resume?.message.id].filter(
      (id): id is string => !!id,
    );
    void runPendingSend({
      accountId,
      seconds,
      scheduleAt: data.scheduleAt,
      payload,
      send: sendEmail,
      undo: undoSend,
      fetchOutbox: () =>
        queryClient.fetchQuery({
          ...trpc.outbox.list.queryOptions({ accountId }),
          staleTime: 0,
        }),
      ui: createPendingSendUi(reopen),
      // mail.send consumed the draft (every copy) when it queued the message: take its card
      // out of the thread now rather than after delivery is confirmed.
      onQueued: () => {
        if (sentThreadId && sentDraftIds.length) {
          sentDraftIds.forEach(markDraftDiscarded);
          removeDraftsFromThreadCache(
            queryClient,
            {
              thread: trpc.mail.get.queryKey({ id: sentThreadId }),
              forThread: trpc.drafts.forThread.queryKey({ threadId: sentThreadId }),
            },
            sentDraftIds,
          );
          void invalidateDraftDeletedQueries(queryClient, {
            lists: trpc.mail.listThreads.infiniteQueryKey(),
            counts: trpc.mail.count.queryKey(),
            draftLists: trpc.drafts.list.queryKey(),
            deleted: {
              ids: sentDraftIds,
              detailKey: (id) => trpc.drafts.get.queryKey({ id }),
              forThreadKey: (id) => trpc.drafts.forThread.queryKey({ threadId: id }),
            },
          });
          void queryClient.invalidateQueries({ queryKey: trpc.mail.get.queryKey({ id: sentThreadId }) });
          void queryClient.invalidateQueries({
            queryKey: trpc.drafts.forThread.queryKey({ threadId: sentThreadId }),
          });
        }
        void invalidateOutboxQueries(queryClient, trpc, accountId);
      },
      // Undo: the engine restored the draft (content, recipients, From, attachments); reopen the
      // composer on it, preferring the in-memory stash that still holds the original files.
      onUndone: (restoredDraftId) => {
        // Pin the restored draft to the account it was sent from (the active one may differ now).
        rememberDraftAccount(restoredDraftId, accountId);
        void invalidateOutboxQueries(queryClient, trpc, accountId);
        void queryClient.invalidateQueries({ queryKey: trpc.mail.get.queryKey({ id: sentThreadId ?? '' }) });
        stash.draftId = restoredDraftId;
        reopen(restoredDraftId);
      },
      onFinished: () => {
        void invalidateOutboxQueries(queryClient, trpc, accountId);
        void refetch();
      },
    });
  };

  // Header text: who this goes to (for forwards: whose message it is).
  const sender = replyToMessage.sender;
  const headline = (() => {
    if (mode === 'forward') return { name: sender?.name || sender?.email, email: sender?.email };
    const recipients = [...prefill.to, ...prefill.cc];
    const first = recipients[0];
    if (!first) return { name: undefined, email: undefined };
    const name = names.get(first.toLowerCase()) || first;
    return {
      name: recipients.length > 1 ? `${name} +${recipients.length - 1}` : name,
      email: recipients.join(', '),
    };
  })();

  return (
    <EmailComposer
      editorClassName="min-h-[96px]"
      className="bg-popover border border-(--glass-border) rounded-[22px] px-4 pt-1.5 pb-3 shadow-(--shadow-pop)"
      onSendEmail={handleSendEmail}
      onClose={close}
      initialMessage={initial.message}
      initialTo={initial.to}
      initialCc={initial.cc}
      initialBcc={initial.bcc}
      initialSubject={initial.subject}
      initialAttachments={initial.attachments}
      initialFromEmail={initial.fromEmail}
      prefill={prefill}
      displayNames={names}
      initialDraftId={initial.draftId}
      draftThreading={draftThreading}
      forwardedAttachments={forwardedAttachments}
      onRemoveForwardedAttachment={(key) => setRemovedForwardKeys((keys) => [...keys, key])}
      replyContext={{
        mode,
        senderName: headline.name,
        senderEmail: headline.email,
        subject: replyToMessage.subject,
        canReplyAll: canReplyAll || mode === 'replyAll',
        onModeChange: (next) => void setMode(next),
      }}
      autofocus={true}
      settingsLoading={settingsLoading}
    />
  );
}
