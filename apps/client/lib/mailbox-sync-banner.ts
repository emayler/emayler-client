import { atom } from 'jotai';

/**
 * Whether the floating sync-status banner is currently visible. Written by
 * `MailboxSyncStatus` (components/mail/mailbox-sync-status.tsx) and read by
 * `MailList` so the scroll area can grow bottom padding only while the
 * banner overlays it. The banner itself is absolutely positioned and never
 * reserves layout space (replaces the permanent 39px placeholder row).
 */
export const mailboxSyncBannerVisibleAtom = atom(false);

/**
 * Bottom padding (px) added inside the mail list scroll area while the
 * banner is visible. The banner is ~42px tall and anchored 32px above the
 * panel bottom; the list footer below the scroll viewport is 16-24px tall,
 * so the banner overlaps the scroll viewport by at most ~58px. 72px lets
 * the last row scroll fully clear of the banner. Because the padding is
 * inside the scroll content, rows already on screen do not move.
 */
export const MAILBOX_SYNC_BANNER_SCROLL_PADDING_PX = 144;

export function shouldShowMailboxSyncBanner(input: {
  hasConnection: boolean;
  hasView: boolean;
  isError: boolean;
}): boolean {
  return input.hasConnection && (input.hasView || input.isError);
}

export function mailboxSyncBannerScrollPaddingPx(visible: boolean): number {
  return visible ? MAILBOX_SYNC_BANNER_SCROLL_PADDING_PX : 0;
}
