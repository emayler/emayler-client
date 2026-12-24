import type { ComposeSeed } from '@/lib/compose-dock';

/** What the native shell hands over after it validated a mailto: link. */
export type MailtoDraft = {
  to: string[];
  cc: string[];
  bcc: string[];
  subject: string;
  body: string;
};

const escapeHtml = (text: string) =>
  text
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll('\n', '<br>');

/**
 * Turns a validated mailto: draft into a composer seed. The body is plain
 * text from an outside link, so it is escaped before the editor sees it as
 * HTML. The seed only pre-fills a composer; it never sends.
 */
export function mailtoComposeSeed(draft: MailtoDraft): ComposeSeed {
  return {
    initialTo: draft.to.join(', '),
    initialCc: draft.cc.join(', '),
    initialBcc: draft.bcc.join(', '),
    initialSubject: draft.subject,
    initialBody: draft.body ? `<p>${escapeHtml(draft.body)}</p>` : '',
  };
}

/** Dock badge policy: unread inbox count, off when the user turned counts or new-mail alerts off. */
export function dockBadgeCount(input: {
  inboxUnread: number | undefined;
  folderCounts: boolean | undefined;
  newMailNotifications: 'none' | 'important' | 'all' | undefined;
}): number {
  if (input.folderCounts === false || input.newMailNotifications === 'none') return 0;
  const count = input.inboxUnread ?? 0;
  return Number.isFinite(count) && count > 0 ? Math.floor(count) : 0;
}
