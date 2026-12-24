import type { IGetThreadResponse } from '@emayl/contract';
import type { ParsedMessage } from '@emayl/contract';

const user = { name: 'Robin Hale', email: 'robin@example.com' };

// Dates below are written as if today were 9 December 2026, then moved to today.
const SHIFT = Math.floor((Date.now() - Date.parse('2026-12-09T00:00:00.000Z')) / 86_400_000) * 86_400_000;

function message(partial: Partial<ParsedMessage> & Pick<ParsedMessage, 'id' | 'subject' | 'sender' | 'receivedOn'>): ParsedMessage {
  return {
    title: partial.subject,
    tags: [],
    to: [],
    cc: null,
    bcc: null,
    tls: true,
    unread: false,
    body: partial.decodedBody ?? '',
    processedHtml: partial.decodedBody ?? '',
    blobUrl: '',
    ...partial,
    receivedOn: new Date(Date.parse(partial.receivedOn) + SHIFT).toISOString(),
  };
}

const html = (lines: string[]) => lines.map((line) => '<p>' + line + '</p>').join('');

export interface MockConnection {
  id: string;
  email: string;
  name: string | null;
  picture: string | null;
  createdAt: Date;
  providerId: string;
}

export const mockConnections: MockConnection[] = [
  {
    id: 'conn-personal',
    email: 'robin@example.com',
    name: 'Robin Hale',
    picture: null,
    createdAt: new Date('2026-11-01T09:00:00.000Z'),
    providerId: 'imap',
  },
  {
    id: 'conn-work',
    email: 'robin@work.example.com',
    name: 'Robin Hale (Work)',
    picture: null,
    createdAt: new Date('2026-11-02T09:00:00.000Z'),
    providerId: 'imap',
  },
];

export const mockLabels = [
  { id: 'INBOX', name: 'INBOX', type: 'system' },
  { id: 'SENT', name: 'SENT', type: 'system' },
  { id: 'DRAFT', name: 'DRAFT', type: 'system' },
  { id: 'SPAM', name: 'SPAM', type: 'system' },
  { id: 'TRASH', name: 'TRASH', type: 'system' },
  { id: 'IMPORTANT', name: 'IMPORTANT', type: 'system' },
  { id: 'STARRED', name: 'STARRED', type: 'system' },
  { id: 'UNREAD', name: 'UNREAD', type: 'system' },
  { id: 'label-design', name: 'Design', color: { backgroundColor: '#DBEAFE', textColor: '#1E40AF' }, type: 'user' },
  { id: 'label-finance', name: 'Finance', color: { backgroundColor: '#DCFCE7', textColor: '#166534' }, type: 'user' },
  { id: 'label-travel', name: 'Travel', color: { backgroundColor: '#FEF3C7', textColor: '#92400E' }, type: 'user' },
];

type Folder = 'inbox' | 'sent' | 'draft' | 'spam' | 'bin' | 'archive' | 'snoozed';

export const mockThreadFolders: Record<string, Folder> = {
  'thread-design-review': 'inbox',
  'thread-github': 'inbox',
  'thread-meeting-notes': 'inbox',
  'thread-receipt': 'inbox',
  'thread-lena': 'inbox',
  'thread-print': 'inbox',
  'thread-noor': 'inbox',
  'thread-train': 'inbox',
  'thread-tomas': 'inbox',
  'thread-library': 'inbox',
  'thread-q3-plan': 'sent',
  'thread-client-followup': 'sent',
  'thread-draft-reply': 'inbox',
  'thread-snoozed-reminder': 'snoozed',
  'thread-spam-prize': 'spam',
  'thread-archive-trip': 'archive',
};

export const mockThreadConnections: Record<string, string> = {
  'thread-design-review': 'conn-personal',
  'thread-github': 'conn-personal',
  'thread-meeting-notes': 'conn-work',
  'thread-receipt': 'conn-personal',
  'thread-lena': 'conn-personal',
  'thread-print': 'conn-personal',
  'thread-noor': 'conn-personal',
  'thread-train': 'conn-personal',
  'thread-tomas': 'conn-personal',
  'thread-library': 'conn-personal',
  'thread-q3-plan': 'conn-personal',
  'thread-client-followup': 'conn-personal',
  'thread-draft-reply': 'conn-personal',
  'thread-snoozed-reminder': 'conn-personal',
  'thread-spam-prize': 'conn-personal',
  'thread-archive-trip': 'conn-personal',
};

const sarah = { name: 'Sarah Chen', email: 'sarah@studio.example.com' };
const alex = { name: 'Alex Rivera', email: 'alex@work.example.com' };

// Next Tuesday at two, so it never looks out of date.
const inviteDay = (() => {
  const d = new Date();
  d.setDate(d.getDate() + ((9 - d.getDay()) % 7 || 7));
  return `${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, '0')}${String(d.getDate()).padStart(2, '0')}`;
})();
const invite = [
  'BEGIN:VCALENDAR', 'VERSION:2.0', 'METHOD:REQUEST', 'BEGIN:VEVENT', 'UID:launch-walkthrough@example.com', 'SEQUENCE:0', 'DTSTAMP:20261201T000000Z',
  'SUMMARY:Launch walkthrough', `DTSTART:${inviteDay}T140000`, `DTEND:${inviteDay}T150000`, 'LOCATION:Studio\\, 2nd floor',
  'ORGANIZER;CN=Priya Nair:mailto:priya@work.example.com', 'ATTENDEE;CN=Priya Nair;PARTSTAT=ACCEPTED:mailto:priya@work.example.com',
  `ATTENDEE;RSVP=TRUE;PARTSTAT=NEEDS-ACTION:mailto:${user.email}`, 'END:VEVENT', 'END:VCALENDAR', '',
].join('\r\n');

export const mockThreads: IGetThreadResponse[] = [
  {
    messages: [
      message({
        id: 'msg-lena-1',
        threadId: 'thread-lena',
        subject: 'Saturday hike',
        sender: { name: 'Lena Fischer', email: 'lena@example.org' },
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }],
        receivedOn: '2026-12-09T07:45:00.000Z',
        decodedBody: html(['The forecast finally looks good. Shall we take the ridge path and be back before dark?', 'I can drive. There is room for four.']),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-print-1',
        threadId: 'thread-print',
        subject: 'Your proofs are ready',
        sender: { name: 'Marlow Print', email: 'hello@marlow.example.com' },
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }, { id: 'label-design', name: 'Design', type: 'user' }],
        receivedOn: '2026-12-08T14:12:00.000Z',
        decodedBody: html(['The proofs for the winter catalogue are ready. Reply with changes by Friday to keep your delivery date.']),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [{ id: 'label-design', name: 'Design' }],
  },
  {
    messages: [
      message({
        id: 'msg-noor-1',
        threadId: 'thread-noor',
        subject: 'Dinner on Friday?',
        sender: { name: 'Noor Haddad', email: 'noor@example.org' },
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }],
        receivedOn: '2026-12-08T10:30:00.000Z',
        decodedBody: html(['Table for four at seven, and I promised them you would choose the wine.']),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-train-1',
        threadId: 'thread-train',
        subject: 'Your tickets to Lisbon',
        sender: { name: 'Northline Rail', email: 'tickets@northline.example.com' },
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }, { id: 'label-travel', name: 'Travel', type: 'user' }],
        receivedOn: '2026-12-07T18:05:00.000Z',
        decodedBody: html(['Your seats are confirmed. Show this message on your phone when you board.']),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [{ id: 'label-travel', name: 'Travel' }],
  },
  {
    messages: [
      message({
        id: 'msg-tomas-1',
        threadId: 'thread-tomas',
        subject: 'Photos from the workshop',
        sender: { name: 'Tomas Lind', email: 'tomas@studio.example.com' },
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }],
        receivedOn: '2026-12-06T16:20:00.000Z',
        decodedBody: html(['I picked the best thirty. The ones by the window came out really well.']),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-library-1',
        threadId: 'thread-library',
        subject: 'Two books are due soon',
        sender: { name: 'City Library', email: 'desk@library.example.org' },
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }],
        receivedOn: '2026-12-06T09:00:00.000Z',
        decodedBody: html(['Two of your loans are due next week. You can renew them online.']),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-invite-1',
        threadId: 'thread-invite',
        subject: 'Invitation: Launch walkthrough',
        sender: { name: 'Priya Nair', email: 'priya@work.example.com' },
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }],
        receivedOn: '2026-12-09T08:20:00.000Z',
        unread: false,
        decodedBody: html(['A short walk through the launch page before it goes out.']),
        attachments: [
          { attachmentId: 'att-invite', filename: 'attachment-3', mimeType: 'text/calendar', size: invite.length, body: btoa(invite), headers: [] },
        ],
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-design-1',
        threadId: 'thread-design-review',
        subject: 'Design review: onboarding flow',
        sender: sarah,
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }, { id: 'label-design', name: 'Design', type: 'user' }],
        receivedOn: '2026-12-09T15:24:00.000Z',
        unread: true,
        decodedBody: html([
          'Hi Robin, I left comments on the new onboarding screens. The second step still asks for information we already collect on step one.',
          'Could we drop the workspace-name field there and prefill it from the account name instead?',
          'The annotated export is attached. Happy to walk through it on a call tomorrow morning.',
        ]),
        attachments: [
          {
            attachmentId: 'att-design-review',
            filename: 'onboarding-review.pdf',
            mimeType: 'application/pdf',
            size: 184320,
            body: 'JVBERi0xLjQK',
            headers: [{ name: 'content-disposition', value: 'attachment; filename="onboarding-review.pdf"' }],
          },
        ],
      }),
    ],
    hasUnread: true,
    totalReplies: 1,
    labels: [{ id: 'label-design', name: 'Design' }],
  },
  {
    messages: [
      message({
        id: 'msg-github-1',
        threadId: 'thread-github',
        subject: '[mail/client] CI passed on main',
        sender: { name: 'GitHub', email: 'notifications@github.example.com' },
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }],
        receivedOn: '2026-12-09T11:02:00.000Z',
        unread: true,
        decodedBody: html([
          'All checks passed for commit 4f2a91c on main.',
          'Build (12m 41s), unit tests (3m 08s) and typecheck (1m 52s) completed successfully.',
        ]),
      }),
    ],
    hasUnread: true,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-meeting-1',
        threadId: 'thread-meeting-notes',
        subject: 'Notes: launch planning',
        sender: alex,
        to: [user, { name: 'Priya Nair', email: 'priya@work.example.com' }],
        cc: [],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }],
        receivedOn: '2026-12-08T17:40:00.000Z',
        unread: false,
        decodedBody: html([
          'Attaching the notes from today. Decisions: ship the beta behind the flag, move the all-hands to Thursday, and hold pricing until the retention numbers land.',
          'Open items are at the bottom: the migration checklist and the support macros still need owners.',
        ]),
      }),
      message({
        id: 'msg-meeting-2',
        threadId: 'thread-meeting-notes',
        subject: 'Re: Notes: launch planning',
        sender: user,
        to: [alex, { name: 'Priya Nair', email: 'priya@work.example.com' }],
        tags: [{ id: 'SENT', name: 'Sent', type: 'system' }],
        receivedOn: '2026-12-08T18:15:00.000Z',
        unread: false,
        decodedBody: html(['Thanks Alex. I will take the migration checklist and update the doc tomorrow.']),
      }),
    ],
    hasUnread: false,
    totalReplies: 2,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-receipt-1',
        threadId: 'thread-receipt',
        subject: 'Your receipt for December',
        sender: { name: 'Billing', email: 'billing@stripe.example.com' },
        to: [user],
        tags: [
          { id: 'INBOX', name: 'Inbox', type: 'system' },
          { id: 'label-finance', name: 'Finance', type: 'user' },
        ],
        receivedOn: '2026-12-07T08:10:00.000Z',
        unread: false,
        decodedBody: html([
          'Thanks for your payment. This receipt covers the period 7 Nov – 7 Dec 2026.',
          'Amount paid: $20.00. You can download a PDF invoice from the billing portal at any time.',
        ]),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [{ id: 'label-finance', name: 'Finance' }],
  },
  {
    messages: [
      message({
        id: 'msg-q3-1',
        threadId: 'thread-q3-plan',
        subject: 'Q3 plan summary',
        sender: user,
        to: [{ name: 'Team', email: 'team@example.com' }],
        tags: [{ id: 'SENT', name: 'Sent', type: 'system' }],
        receivedOn: '2026-12-06T14:30:00.000Z',
        unread: false,
        decodedBody: html([
          'Sharing the Q3 summary ahead of Thursday. Highlights are retention up four points and the new import flow cutting setup time in half.',
          'Full detail is in the linked doc; flag blockers in the thread so we can reprioritise before the review.',
        ]),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-client-1',
        threadId: 'thread-client-followup',
        subject: 'Follow-up: pilot proposal',
        sender: user,
        to: [{ name: 'Jamie Ortiz', email: 'jamie@client.example.com' }],
        tags: [{ id: 'SENT', name: 'Sent', type: 'system' }],
        receivedOn: '2026-12-05T10:05:00.000Z',
        unread: false,
        decodedBody: html([
          'Jamie, following up on the pilot proposal. The two-week scope and success criteria are in the attached doc.',
          'If the timing still works for your team, I can hold the slots we discussed until Friday.',
        ]),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-draft-parent',
        threadId: 'thread-draft-reply',
        subject: 'Design review: onboarding flow',
        sender: sarah,
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }],
        receivedOn: '2026-12-09T16:01:00.000Z',
        unread: true,
        decodedBody: html(['One more thought: the empty state on step three could link straight to a sample workspace.']),
      }),
      message({
        id: 'msg-draft-1',
        threadId: 'thread-draft-reply',
        subject: 'Re: Design review: onboarding flow',
        sender: user,
        to: [sarah],
        tags: [{ id: 'DRAFT', name: 'Draft', type: 'system' }],
        receivedOn: '2026-12-09T16:20:00.000Z',
        unread: false,
        isDraft: true,
        decodedBody: html([
          'Hi Sarah, agreed on both points. I will drop the duplicate field, prefill from the account name, and add the sample-workspace link to step three.',
          'Draft reply, not sent yet.',
        ]),
      }),
    ],
    hasUnread: true,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-snoozed-1',
        threadId: 'thread-snoozed-reminder',
        subject: 'Reminder: renew domain',
        sender: { name: 'Registrar', email: 'renewals@registrar.example.com' },
        to: [user],
        tags: [{ id: 'INBOX', name: 'Inbox', type: 'system' }],
        receivedOn: '2026-12-04T09:00:00.000Z',
        unread: false,
        decodedBody: html(['example.com expires in 20 days. Renewal is enabled, so no action is needed unless you want to change the term.']),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-spam-1',
        threadId: 'thread-spam-prize',
        subject: 'You have been selected',
        sender: { name: 'Prize Desk', email: 'winner@prize-desk.example.com' },
        to: [user],
        tags: [{ id: 'SPAM', name: 'Spam', type: 'system' }],
        receivedOn: '2026-12-03T22:12:00.000Z',
        unread: true,
        decodedBody: html(['Congratulations! Confirm your details to claim your reward. This message is a fixture for the spam folder.']),
      }),
    ],
    hasUnread: true,
    totalReplies: 1,
    labels: [],
  },
  {
    messages: [
      message({
        id: 'msg-trip-1',
        threadId: 'thread-archive-trip',
        subject: 'Trip: Lisbon in spring',
        sender: alex,
        to: [user],
        tags: [{ id: 'label-travel', name: 'Travel', type: 'user' }],
        receivedOn: '2026-11-18T12:00:00.000Z',
        unread: false,
        decodedBody: html([
          'Flights are booked for the last week of April. I pinned the hotel options in the shared doc. The Alfama one is my pick.',
          'No need to reply to this one, just keeping the booking details in one thread.',
        ]),
      }),
    ],
    hasUnread: false,
    totalReplies: 1,
    labels: [{ id: 'label-travel', name: 'Travel' }],
  },
];

export const mockTemplates = [
  {
    id: 'template-followup',
    userId: 'local-user',
    name: 'Follow-up',
    subject: 'Following up',
    body: html(['Hi, just following up on my previous message. Let me know if you need anything else from me.']),
    to: null as string[] | null,
    cc: null as string[] | null,
    bcc: null as string[] | null,
    createdAt: new Date('2026-11-10T09:00:00.000Z'),
    updatedAt: new Date('2026-11-10T09:00:00.000Z'),
  },
];

export const mockAliases = [
  { email: 'robin@example.com', name: 'Robin Hale', primary: true },
  { email: 'hello@example.com', name: 'Robin Hale', primary: false },
];

export const mockDraftThreadId = 'thread-draft-reply';
export const mockDraftId = 'draft-reply-1';
export const mockDraftMessageId = 'msg-draft-1';

/** Synthetic outbox entries (dev mock transport only), keyed by account id. */
export interface MockOutboxEntry {
  id: string;
  kind: string;
  status: string;
  subject: string | null;
  error: string | null;
  canRetry: boolean;
  canRestoreDraft: boolean;
  nextAttemptAt?: string | null;
  held?: boolean;
  scheduled?: boolean;
}

export const mockOutboxEntries: Record<string, MockOutboxEntry[]> = {
  'conn-personal': [
    {
      id: 'outbox-send-failed-1',
      kind: 'send',
      status: 'failed',
      subject: 'Design review: onboarding flow',
      error: 'Connection timed out while contacting the mail server.',
      canRetry: true,
      canRestoreDraft: true,
    },
    {
      id: 'outbox-send-uncertain-1',
      kind: 'send',
      status: 'uncertain',
      subject: 'Follow-up: pilot proposal',
      error: "The server didn't confirm delivery, so this may already have been sent.",
      canRetry: true,
      canRestoreDraft: false,
    },
    {
      id: 'outbox-move-failed-1',
      kind: 'move',
      status: 'failed',
      subject: 'Q3 plan summary',
      error: 'Could not finish the move on the server.',
      canRetry: true,
      canRestoreDraft: false,
    },
    {
      id: 'outbox-send-dead-1',
      kind: 'send',
      status: 'dead',
      subject: 'Trip: Lisbon in spring',
      error: 'This message kept failing and automatic retries stopped.',
      canRetry: false,
      canRestoreDraft: true,
    },
    {
      id: 'outbox-send-rejected-1',
      kind: 'send',
      status: 'failed',
      subject: 'Invoice for November',
      error:
        'recipient(s) rejected permanently by server: unknown@example.com (550 5.1.1 user unknown)',
      canRetry: true,
      canRestoreDraft: true,
    },
    {
      id: 'outbox-append-sent-1',
      kind: 'appendSent',
      status: 'failed',
      subject: 'Design review: onboarding flow',
      error: 'Sent copy could not be saved to the Sent folder: mailbox unavailable',
      canRetry: true,
      canRestoreDraft: false,
    },
  ],
};