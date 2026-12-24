import type { ReactNode } from 'react';
import { Paperclip } from 'lucide-react';
import { m } from '@/paraglide/messages';
import { BimiAvatar } from '../ui/bimi-avatar';

/** Initials for a sender without a logo: the same quiet tints as the web app. */
const AVATAR_TINTS = [
  'bg-[#d9e6f5] text-[#235db1]',
  'bg-[#dcefe0] text-[#1c6b4a]',
  'bg-[#f7e6dc] text-[#9c4f2c]',
  'bg-[#fbeae8] text-[#b3271e]',
  'bg-[#ece5f7] text-[#6d3fc4]',
  'bg-[#e3eaf5] text-[#33548a]',
  'bg-[#f7e8ef] text-[#a63d63]',
  'bg-[#e6f0ee] text-[#2f6f63]',
] as const;

export function avatarFallbackClass(seed: string) {
  let hash = 0;
  for (let i = 0; i < seed.length; i++) hash = (hash * 31 + seed.charCodeAt(i)) >>> 0;
  return `rounded-full text-sm font-semibold ${AVATAR_TINTS[hash % AVATAR_TINTS.length]}`;
}

type RowProps = {
  unread: boolean;
  email: string;
  name: string;
  sender: ReactNode;
  subject: ReactNode;
  preview?: ReactNode;
  time?: string | null;
  date?: string | null;
  group?: ReactNode;
  metadata?: ReactNode;
  labels?: ReactNode;
  marker?: ReactNode;
  attached?: boolean;
  selected?: boolean;
  hoverActions?: boolean;
};

export function MailRowContent({
  unread,
  email,
  name,
  sender,
  subject,
  preview,
  time,
  date,
  group,
  metadata,
  labels,
  marker,
  attached,
  selected,
  hoverActions,
}: RowProps) {
  const fade = hoverActions
    ? 'transition-opacity group-hover:opacity-0 group-focus-within:opacity-0'
    : '';
  return (
    <span className="flex w-full min-w-0 items-center gap-2.5 pr-3 pl-2">
      {marker ?? (
        <span className="flex w-[18px] shrink-0 items-center justify-center">
          {unread && (
            <span
              role="img"
              aria-label={m['common.mailCategories.unread']()}
              className="size-[7px] rounded-full bg-[var(--mail-accent)]"
            />
          )}
        </span>
      )}
      <span data-mail-avatar="" className="shrink-0" aria-hidden>
        {group ? (
          <span className="flex size-[34px] shrink-0 items-center justify-center rounded-full bg-avatar">
            {group}
          </span>
        ) : (
          <BimiAvatar
            email={email}
            name={name}
            className="size-[34px] shrink-0 rounded-full"
            fallbackClassName={avatarFallbackClass(email)}
          />
        )}
      </span>
      <span
        className={
          'flex min-w-0 flex-1 flex-col gap-0.5 ' +
          (hoverActions ? 'group-hover:pr-32 group-focus-within:pr-32' : '')
        }
      >
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="min-w-0 truncate text-[15px] leading-5 font-semibold tracking-[-0.01em]">
            {sender}
          </span>
          {metadata}
          {date && (
            <time
              dateTime={time || undefined}
              className={
                'text-muted-foreground ml-auto shrink-0 pl-2 text-sm whitespace-nowrap tabular-nums ' +
                fade
              }
            >
              {date}
            </time>
          )}
        </span>
        <span className="flex min-w-0 items-center gap-2 text-sm leading-5">
          <span
            className={
              'min-w-0 truncate ' +
              (selected
                ? 'text-[var(--mail-accent)]'
                : 'text-muted-foreground @min-[420px]:text-foreground/85')
            }
          >
            {subject}
          </span>
          {preview && (
            <span
              data-mail-preview=""
              className="text-muted-foreground hidden min-w-0 flex-1 truncate @min-[420px]:block"
            >
              <span aria-hidden>· </span>
              {preview}
            </span>
          )}
          {(labels || attached) && (
            <span className={'ml-auto flex shrink-0 items-center gap-2 ' + fade}>
              {labels}
              {attached && (
                <Paperclip
                  strokeWidth={1.8}
                  className="text-muted-foreground size-3.5 shrink-0"
                  aria-label={m['common.mail.attachment']()}
                />
              )}
            </span>
          )}
        </span>
      </span>
    </span>
  );
}
