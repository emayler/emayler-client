import {
  MAILBOX_SYNC_BANNER_SCROLL_PADDING_PX,
  mailboxSyncBannerScrollPaddingPx,
  shouldShowMailboxSyncBanner,
} from './mailbox-sync-banner';
import { describe, expect, it } from 'vitest';

describe('shouldShowMailboxSyncBanner', () => {
  it('hides the banner (and reserves no space) in the normal idle case', () => {
    expect(
      shouldShowMailboxSyncBanner({ hasConnection: true, hasView: false, isError: false }),
    ).toBe(false);
    expect(
      shouldShowMailboxSyncBanner({ hasConnection: false, hasView: false, isError: false }),
    ).toBe(false);
  });

  it('shows the banner for an active sync view or a status error', () => {
    expect(
      shouldShowMailboxSyncBanner({ hasConnection: true, hasView: true, isError: false }),
    ).toBe(true);
    expect(
      shouldShowMailboxSyncBanner({ hasConnection: true, hasView: false, isError: true }),
    ).toBe(true);
  });

  it('never shows the banner without an active connection', () => {
    expect(
      shouldShowMailboxSyncBanner({ hasConnection: false, hasView: true, isError: true }),
    ).toBe(false);
  });
});

describe('mailboxSyncBannerScrollPaddingPx', () => {
  it('adds scroll-area bottom padding only while the banner is visible', () => {
    expect(mailboxSyncBannerScrollPaddingPx(true)).toBe(MAILBOX_SYNC_BANNER_SCROLL_PADDING_PX);
    // Covers the banner (~42px) anchored 32px above the panel bottom minus
    // the 16-24px list footer, i.e. at most ~58px of scroll-viewport overlap.
    expect(MAILBOX_SYNC_BANNER_SCROLL_PADDING_PX).toBeGreaterThanOrEqual(58);
    expect(mailboxSyncBannerScrollPaddingPx(false)).toBe(0);
  });
});
