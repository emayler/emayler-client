import { describe, expect, it } from 'vitest';
import { dockBadgeCount, mailtoComposeSeed } from './mailto-seed';

describe('mailtoComposeSeed', () => {
  it('fills the composer fields', () => {
    expect(
      mailtoComposeSeed({ to: ['a@example.com', 'b@example.com'], cc: ['c@example.com'], bcc: [], subject: 'Hi', body: 'One\nTwo' }),
    ).toEqual({
      initialTo: 'a@example.com, b@example.com',
      initialCc: 'c@example.com',
      initialBcc: '',
      initialSubject: 'Hi',
      initialBody: '<p>One<br>Two</p>',
    });
  });

  it('escapes markup in the body so an outside link cannot inject HTML', () => {
    const seed = mailtoComposeSeed({ to: [], cc: [], bcc: [], subject: '', body: '<img src=x onerror="alert(1)">&' });
    expect(seed.initialBody).toBe('<p>&lt;img src=x onerror=&quot;alert(1)&quot;&gt;&amp;</p>');
    expect(seed.initialBody).not.toContain('<img');
  });

  it('leaves the body empty when the link has none', () => {
    expect(mailtoComposeSeed({ to: [], cc: [], bcc: [], subject: '', body: '' }).initialBody).toBe('');
  });
});

describe('dockBadgeCount', () => {
  it('shows the unread inbox count', () => {
    expect(dockBadgeCount({ inboxUnread: 12, folderCounts: true, newMailNotifications: 'all' })).toBe(12);
    expect(dockBadgeCount({ inboxUnread: 3, folderCounts: undefined, newMailNotifications: undefined })).toBe(3);
  });
  it('clears when counts or new-mail notifications are off, or nothing is unread', () => {
    expect(dockBadgeCount({ inboxUnread: 12, folderCounts: false, newMailNotifications: 'all' })).toBe(0);
    expect(dockBadgeCount({ inboxUnread: 12, folderCounts: true, newMailNotifications: 'none' })).toBe(0);
    expect(dockBadgeCount({ inboxUnread: 0, folderCounts: true, newMailNotifications: 'all' })).toBe(0);
    expect(dockBadgeCount({ inboxUnread: undefined, folderCounts: true, newMailNotifications: 'all' })).toBe(0);
    expect(dockBadgeCount({ inboxUnread: Number.NaN, folderCounts: true, newMailNotifications: 'all' })).toBe(0);
  });
});
