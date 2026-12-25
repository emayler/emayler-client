import { saveBlob } from '@/lib/save-blob';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import { useQueryState } from 'nuqs';
import { useParams } from 'react-router';
import { toast } from 'sonner';
import {
  ArrowDown,
  CopyIcon,
  Download,
  FileCode,
  Ellipsis,
  FileText,
  FolderInput,
  Forward,
  HardDriveDownload,
  Printer,
  Reply,
  ReplyAll,
} from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '../ui/dropdown-menu';
import { Popover, PopoverContent, PopoverTrigger } from '../ui/popover';
import { BimiAvatar } from '../ui/bimi-avatar';
import { InvitationCard, splitInvite } from '@/components/calendar/answer';
import { MailContent } from './mail-content';
import { avatarFallbackClass } from './mail-row-content';
import { loadReplyComposer } from './thread-draft-card';
import { useActiveConnection } from '@/hooks/use-connections';
import { useAttachmentLoader, useAttachments } from '@/hooks/use-attachments';
import {
  decodeBase64ToBytes,
  resolveAttachmentBody,
  type ThreadAttachment,
} from '@/lib/attachments';
import { useQueryClient } from '@tanstack/react-query';
import { upload } from '@/components/files/actions';
import { PickDialog } from '@/components/files/dialogs';
import { Button } from '@/components/ui/button';
import { useDrives } from '@/lib/files';
import { useOriginalEmail } from './original-email';
import { buildPrintDocument, printHtmlDocument } from '@/lib/sandboxed-email';
import { cleanHtml } from '@/lib/email-utils';
import { mailPreview } from '@/lib/mail-preview';
import { useMailTimezone } from '@/lib/timezones';
import { formatClock, formatDateTimeFull, listTime } from '@/lib/utils';
import { m } from '@/paraglide/messages';
import { getLocale } from '@/paraglide/runtime';
import type { Attachment, ParsedMessage, Sender } from '@/types';

export const formatFileSize = (size: number) => {
  const sizeInMB = (size / (1024 * 1024)).toFixed(2);
  return sizeInMB === '0.00' ? '' : `${sizeInMB} MB`;
};

const personName = (person?: Sender | null) => person?.name?.trim() || person?.email || '';

const formatPeople = (people?: Sender[] | null) =>
  (people ?? [])
    .map((person) =>
      person.name?.trim() && person.name !== person.email
        ? `${person.name.trim()} <${person.email}>`
        : person.email,
    )
    .join(', ');

const attachmentBlob = (attachment: Pick<Attachment, 'body' | 'mimeType'>) => {
  if (!attachment.body) throw new Error('Attachment data not found');
  return new Blob([decodeBase64ToBytes(attachment.body)], { type: attachment.mimeType });
};

const downloadFailed = (error: unknown) => {
  console.error('Error downloading attachment:', error);
  toast.error(m['common.mailDisplay.failedToDownloadAttachment']());
};

const downloadAttachment = (attachment: Attachment) => {
  try {
    saveBlob(attachmentBlob(attachment), attachment.filename);
  } catch (error) {
    downloadFailed(error);
  }
};

/** All or nothing: a zip that quietly misses a file is worse than an error. */
const downloadAll = async (subject: string, attachments: Attachment[]) => {
  try {
    const zip = new (await import('jszip')).default();
    const used = new Set<string>();
    for (const attachment of attachments) {
      let name = attachment.filename;
      for (let n = 2; used.has(name); n++) name = `${n}-${attachment.filename}`;
      used.add(name);
      zip.file(name, await attachmentBlob(attachment).arrayBuffer(), { date: new Date() });
    }
    saveBlob(
      await zip.generateAsync({ type: 'blob', compression: 'DEFLATE' }),
      `attachments-${subject || 'email'}.zip`,
    );
  } catch (error) {
    downloadFailed(error);
  }
};

const PREVIEW_TYPES = /^image\/(png|jpe?g|gif|webp)$/i;

function AttachmentTile({ attachment }: { attachment: Attachment }) {
  const [preview, setPreview] = useState<string | null>(null);
  useEffect(() => {
    if (!attachment.body || !PREVIEW_TYPES.test(attachment.mimeType)) return;
    let url: string;
    try {
      url = window.URL.createObjectURL(attachmentBlob(attachment));
    } catch {
      return;
    }
    setPreview(url);
    return () => window.URL.revokeObjectURL(url);
  }, [attachment]);
  const [open, setOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const queries = useQueryClient();
  const drives = (useDrives().data ?? []).filter((d) => !d.approve);
  const extension = attachment.filename.includes('.') ? attachment.filename.split('.').pop() : '';
  return (
    <div className="group/file relative w-40">
      <button
        type="button"
        title={attachment.filename}
        aria-label={m['common.mailDisplay.openAttachment']({ filename: attachment.filename })}
        className="block w-full rounded-xl text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
        // Pictures open here. The app never opens other files itself, so those are saved.
        onClick={() => (preview ? setOpen(true) : downloadAttachment(attachment))}
      >
        <span className="bg-muted flex h-[100px] w-full items-center justify-center overflow-hidden rounded-xl transition-colors group-hover/file:bg-accent">
          {preview ? (
            <img src={preview} alt="" className="size-full object-cover" />
          ) : (
            <span className="text-muted-foreground flex flex-col items-center gap-1.5 text-sm uppercase">
              <FileText strokeWidth={1.6} className="size-6" />
              {extension?.slice(0, 5)}
            </span>
          )}
        </span>
        <span className="mt-2.5 block truncate text-sm font-medium">{attachment.filename}</span>
        {formatFileSize(attachment.size) && (
          <span className="text-muted-foreground block text-sm">
            {formatFileSize(attachment.size)}
          </span>
        )}
      </button>
      <button
        type="button"
        title={m['common.mailDisplay.downloadAttachment']({ filename: attachment.filename })}
        aria-label={m['common.mailDisplay.downloadAttachment']({ filename: attachment.filename })}
        onClick={() => downloadAttachment(attachment)}
        className="bg-background absolute top-2 right-2 flex size-8 items-center justify-center rounded-full opacity-0 shadow-(--shadow-pop) transition-opacity outline-none group-hover/file:opacity-100 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:opacity-100"
      >
        <Download strokeWidth={1.8} className="size-4" />
      </button>
      {drives.length > 0 && (
        <button
          type="button"
          title={m['common.files.saveTo']()}
          aria-label={`${m['common.files.saveTo']()}: ${attachment.filename}`}
          onClick={() => setSaving(true)}
          className="bg-background absolute top-2 right-12 flex size-8 items-center justify-center rounded-full opacity-0 shadow-(--shadow-pop) transition-opacity outline-none group-hover/file:opacity-100 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:opacity-100"
        >
          <FolderInput strokeWidth={1.8} className="size-4" />
        </button>
      )}
      {saving && drives.length > 0 && (
        <PickDialog
          title={m['common.files.saveTo']()}
          drives={drives}
          folders
          onClose={() => setSaving(false)}
          actions={(drive, _, folder) => (
            <Button onClick={() => {
              setSaving(false);
              try {
                const file = new File([attachmentBlob(attachment)], attachment.filename.replace(/[/\\]/g, ' '), { type: attachment.mimeType });
                void upload(queries, drive, folder, file);
              } catch (error) {
                downloadFailed(error);
              }
            }}>{m['common.files.saveHere']()}</Button>
          )}
        />
      )}
      {preview && (
        <Dialog open={open} onOpenChange={setOpen}>
          <DialogContent className="flex w-auto max-w-[min(90vw,1100px)] flex-col gap-4 p-4">
            <DialogTitle className="truncate pr-6 text-[15px]">{attachment.filename}</DialogTitle>
            <img
              src={preview}
              alt={attachment.filename}
              className="max-h-[78vh] min-h-0 rounded-xl object-contain"
            />
          </DialogContent>
        </Dialog>
      )}
    </div>
  );
}

/** Every file in a longer conversation, wherever it was sent. */
export function ThreadAttachments({ attachments }: { attachments: ThreadAttachment[] }) {
  const loadAttachment = useAttachmentLoader();
  if (!attachments.length) return null;

  const handleDownload = async (attachment: ThreadAttachment) => {
    try {
      // mail.get ships metadata only; fetch the body on demand.
      const body = await resolveAttachmentBody(loadAttachment, attachment.messageId, attachment);
      saveBlob(attachmentBlob({ ...attachment, body }), attachment.filename);
    } catch (error) {
      downloadFailed(error);
    }
  };

  return (
    <div className="mb-4 flex flex-wrap gap-1.5" role="group" aria-label={m['common.mailDisplay.threadAttachments']()}>
      {attachments.map((attachment) => (
        <button
          key={`${attachment.messageId}-${attachment.attachmentId}-${attachment.filename}`}
          type="button"
          title={attachment.filename}
          aria-label={m['common.mailDisplay.downloadAttachment']({ filename: attachment.filename })}
          onClick={() => void handleDownload(attachment)}
          className="bg-muted hover:bg-accent inline-flex h-8 max-w-56 items-center gap-2 rounded-full px-3 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <FileText strokeWidth={1.8} className="text-muted-foreground size-4 shrink-0" />
          <span className="truncate">{attachment.filename}</span>
        </button>
      ))}
    </div>
  );
}

function DetailRow({ label, people, text }: { label: string; people?: Sender[]; text?: string }) {
  if (!people?.length && !text) return null;
  const copy = async (email: string) => {
    try {
      await navigator.clipboard.writeText(email);
      toast.success(m['common.mailDisplay.emailCopiedToClipboard']());
    } catch (error) {
      console.error('Could not copy the address:', error);
    }
  };
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0 space-y-1.5">
        {text}
        {people?.map((person) => (
          <span key={person.email} className="group/person flex items-start gap-1.5">
            <span className="min-w-0 [overflow-wrap:anywhere] select-text">
              {person.name && person.name !== person.email && (
                <span className="block font-medium">{person.name}</span>
              )}
              {person.email}
            </span>
            <button
              type="button"
              aria-label={`${m['pages.assistant.copy']()} ${person.email}`}
              onClick={() => void copy(person.email)}
              className="text-muted-foreground hover:text-foreground rounded opacity-0 outline-none group-hover/person:opacity-100 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <CopyIcon className="size-4" />
            </button>
          </span>
        ))}
      </dd>
    </>
  );
}

const asPeople = (value: unknown): Sender[] =>
  typeof value === 'string' && value ? [{ email: value } as Sender] : [];

type Props = {
  emailData: ParsedMessage;
  /** The newest message of the conversation: open when the conversation opens. */
  latest: boolean;
};

const MailDisplay = ({ emailData, latest }: Props) => {
  useMailTimezone();
  const [activeReplyId, setActiveReplyId] = useQueryState('activeReplyId');
  const [, setMode] = useQueryState('mode');
  const [open, setOpen] = useState(() => latest || activeReplyId === emailData.id);
  // The body (sanitize request and frame) is only mounted once a message is first opened.
  const { data: received } = useAttachments(open ? emailData.id : '');
  const { invite, files: attachments } = useMemo(() => splitInvite(received ?? []), [received]);
  const { folder } = useParams<{ folder: string }>();
  const { data: activeConnection } = useActiveConnection();
  const account = emailData.connectionId ?? activeConnection?.id;

  // The message being answered is always open.
  useEffect(() => {
    if (activeReplyId === emailData.id) setOpen(true);
  }, [activeReplyId, emailData.id]);

  const answer = useCallback(
    (mode: 'reply' | 'replyAll' | 'forward') => {
      void setMode(mode);
      void setActiveReplyId(emailData.id);
    },
    [emailData.id, setMode, setActiveReplyId],
  );

  const recipients = useMemo(
    () => [...(emailData.to ?? []), ...(emailData.cc ?? []), ...(emailData.bcc ?? [])],
    [emailData],
  );
  const only = recipients.length === 1 ? recipients[0] : undefined;
  const toMe =
    folder !== 'sent' &&
    !!only &&
    only.email.toLowerCase() === activeConnection?.email?.toLowerCase();
  const recipientText = toMe
    ? m['common.mail.toMe']()
    : `${m['common.mailDisplay.to']()}: ${recipients.slice(0, 3).map(personName).join(', ')}${
        recipients.length > 3
          ? `, ${m['common.mail.others']({ count: recipients.length - 3 })}`
          : ''
      }`;

  const original = useOriginalEmail();
  const printMail = async () => {
    try {
      await printHtmlDocument(
        buildPrintDocument({
          title: m['common.mailDisplay.printEmailTitle']({
            subject: emailData.subject || m['common.threadDisplay.noSubject'](),
          }),
          messages: [printableMessage({ ...emailData, attachments })],
        }),
      );
    } catch (error) {
      console.error('Error printing email:', error);
      toast.error(m['common.mailDisplay.failedToPrintEmail']());
    }
  };

  const sender = personName(emailData.sender) || m['common.mailDisplay.unknownPerson']();
  const time = emailData.receivedOn ? listTime(emailData.receivedOn, getLocale()) : '';
  const clock = emailData.receivedOn ? formatClock(emailData.receivedOn) : '';
  const avatar = (
    <BimiAvatar
      email={emailData.sender?.email}
      name={sender}
      className="size-[43px] shrink-0 rounded-full"
      fallbackClassName={avatarFallbackClass(emailData.sender?.email ?? '')}
    />
  );
  const when = (
    <time
      dateTime={emailData.receivedOn || undefined}
      title={formatDateTimeFull(emailData.receivedOn)}
      className="text-muted-foreground shrink-0 text-sm tabular-nums"
    >
      {/* An open message says exactly when; a closed one keeps the list's short form. */}
      {open && time !== clock ? `${time}, ${clock}` : time}
    </time>
  );

  if (!open) {
    const preview = mailPreview(emailData).text || recipientText;
    return (
      <button
        type="button"
        id={`mail-${emailData.id}`}
        aria-expanded={false}
        onClick={() => setOpen(true)}
        className="group/message flex w-full items-center gap-[15px] rounded-xl py-2.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span aria-hidden className="opacity-80 transition-opacity group-hover/message:opacity-100">
          {avatar}
        </span>
        <span className="min-w-0 flex-1">
          <span className="block truncate text-[15px] font-semibold tracking-[-0.01em]">
            {sender}
          </span>
          <span className="text-muted-foreground mt-0.5 block truncate text-sm">{preview}</span>
        </span>
        {when}
      </button>
    );
  }

  return (
    <article id={`mail-${emailData.id}`} aria-label={sender}>
      <header className="mt-2 mb-[30px] flex items-center gap-[15px]">
        {avatar}
        <div className="min-w-0 flex-1">
          {latest ? (
            <p className="truncate text-[15px] font-semibold tracking-[-0.01em]">{sender}</p>
          ) : (
            <button
              type="button"
              aria-expanded
              onClick={() => setOpen(false)}
              className="block max-w-full truncate rounded text-left text-[15px] font-semibold tracking-[-0.01em] outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              {sender}
            </button>
          )}
          <Popover>
            <PopoverTrigger
              title={m['common.mailDisplay.details']()}
              className="text-muted-foreground hover:text-foreground mt-0.5 flex max-w-full items-center gap-0.5 rounded text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <span className="truncate">{recipientText}</span>
              <ArrowDown strokeWidth={1.8} className="size-3.5 shrink-0" />
            </PopoverTrigger>
            <PopoverContent align="start" className="w-[min(420px,90vw)] p-5 text-sm">
              <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-5 gap-y-3">
                <DetailRow
                  label={m['common.mailDisplay.from']()}
                  people={emailData.sender ? [emailData.sender] : []}
                />
                <DetailRow label={m['common.mailDisplay.to']()} people={emailData.to ?? []} />
                <DetailRow label={m['common.mailDisplay.cc']()} people={emailData.cc ?? []} />
                <DetailRow label={m['common.mailDisplay.bcc']()} people={emailData.bcc ?? []} />
                <DetailRow
                  label={m['common.mailDisplay.replyTo']()}
                  people={asPeople(emailData.replyTo)}
                />
                <DetailRow
                  label={m['common.mailDisplay.date']()}
                  text={formatDateTimeFull(emailData.receivedOn)}
                />
              </dl>
            </PopoverContent>
          </Popover>
        </div>
        {when}
        <DropdownMenu>
          <DropdownMenuTrigger
            aria-label={m['common.threadDisplay.moreActions']()}
            onPointerEnter={() => void loadReplyComposer()}
            className="text-muted-foreground hover:bg-surface-hover hover:text-foreground -mr-2 -ml-2 flex size-9 shrink-0 items-center justify-center rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Ellipsis strokeWidth={1.8} className="size-[18px]" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuItem onSelect={() => answer('reply')}>
              <Reply strokeWidth={1.8} />
              {m['common.mail.reply']()}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => answer('replyAll')}>
              <ReplyAll strokeWidth={1.8} />
              {m['common.mail.replyAll']()}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => answer('forward')}>
              <Forward strokeWidth={1.8} />
              {m['common.mail.forward']()}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => void printMail()}>
              <Printer strokeWidth={1.8} />
              {m['common.mailDisplay.print']()}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => void original.save(emailData.subject, [emailData])}>
              <Download strokeWidth={1.8} />
              {m['common.mail.saveEmail']()}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => void original.show(emailData)}>
              <FileCode strokeWidth={1.8} />
              {m['common.mail.showOriginal']()}
            </DropdownMenuItem>
            {attachments.length > 1 && (
              <DropdownMenuItem
                onSelect={() => void downloadAll(emailData.subject, attachments)}
              >
                <HardDriveDownload strokeWidth={1.8} />
                {m['common.mailDisplay.downloadAllAttachments']()}
              </DropdownMenuItem>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
      </header>

      {original.dialog}
      {invite && account && <InvitationCard account={account} invite={invite} />}
      {emailData.decodedBody && (
        <MailContent
          id={emailData.id}
          threadId={emailData.threadId}
          html={emailData.decodedBody}
          senderEmail={emailData.sender?.email ?? ''}
        />
      )}
      {attachments.length > 0 && (
        <div className="flex flex-wrap gap-x-5 gap-y-6 pt-10 pb-3">
          {attachments.map((attachment) => (
            <AttachmentTile
              key={`${attachment.filename}-${attachment.attachmentId}`}
              attachment={attachment}
            />
          ))}
        </div>
      )}
    </article>
  );
};

/** One message for the print document (lib/sandboxed-email.ts escapes the text). */
export const printableMessage = (message: ParsedMessage) => ({
  subject: message.subject || m['common.threadDisplay.noSubject'](),
  tags: message.tags?.map((tag) => tag.name) ?? [],
  fromText: message.sender ? formatPeople([message.sender]) : '',
  toText: formatPeople(message.to),
  ccText: formatPeople(message.cc),
  bccText: formatPeople(message.bcc),
  dateText: formatDateTimeFull(message.receivedOn),
  bodyHtml: cleanHtml(message.processedHtml || message.decodedBody || ''),
  attachments: (message.attachments ?? []).map((attachment) => ({
    filename: attachment.filename,
    sizeText: formatFileSize(attachment.size) || undefined,
  })),
});

export default memo(MailDisplay);
