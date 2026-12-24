vi.mock('@/lib/utils', () => ({ formatListDate: (date: string) => date }));
vi.mock('../components/ui/bimi-avatar', () => ({
  BimiAvatar: ({ email }: { email: string }) => h('span', { 'data-avatar': email }),
}));
import { createElement as h } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it, vi } from 'vitest';
import { AISummary } from '../components/mail/ai-summary';
import { SmartMail, SmartRow } from '../components/mail/smart-mail';

const mode = vi.hoisted(() => vi.fn());
// The menu is portalled into the list header; draw it in place for static markup.
vi.mock('react-dom', async (original) => ({
  ...(await original<typeof import('react-dom')>()),
  createPortal: (node: unknown) => node,
}));
vi.mock('@/hooks/use-smart-mail', () => ({
  useSmartMail: () => ({ account: 'test', email: 'test@example.org', get: mode }),
}));
vi.mock('@/hooks/use-email-aliases', () => ({ useEmailAliases: () => ({ data: [] }) }));
vi.mock('@/providers/query-provider', () => ({}));
vi.mock('@/lib/local-ai', () => ({}));
vi.mock('@/lib/compose-dock', () => ({}));
vi.mock('@/lib/smart-mail', () => import('./smart-mail'));
vi.mock('nuqs', () => ({ useQueryStates: () => [], parseAsString: {} }));
vi.mock('@/components/ui/dropdown-menu', async () => {
  const { DropdownMenu } = await import('radix-ui');
  return {
    DropdownMenu: DropdownMenu.Root,
    DropdownMenuTrigger: DropdownMenu.Trigger,
    DropdownMenuContent: DropdownMenu.Content,
    DropdownMenuLabel: DropdownMenu.Label,
    DropdownMenuItem: DropdownMenu.Item,
  };
});

it.each([
  ['off', false],
  ['auto', false],
  ['manual', false],
  ['auto', true],
] as const)('shows one Smart trigger when mode=%s and selecting=%s', (value, selecting) => {
  mode.mockReturnValue(value);
  const html = renderToStaticMarkup(
    // While selecting, the header gives its place to the bulk actions: no slot.
    h(SmartMail, { menuSlot: selecting ? null : ({} as HTMLElement), children: 'Messages' }),
  );
  expect(html).toContain('Messages');
  expect(html.match(/aria-label="Smart views"/g)?.length ?? 0).toBe(selecting || value === 'off' ? 0 : 1);
  expect(html).not.toContain('Daily briefing');
  expect(html).not.toContain('Follow-ups');
});

it('uses the inbox row, avatar and time with no body text in Smart inbox', () => {
  const html = renderToStaticMarkup(
    h(SmartRow, {
      m: {
        id: '1',
        from: 'sam@example.com',
        subject: 'New plan',
        time: '2026-12-01',
        body: 'Long mail body',
        unread: true,
      },
      selected: true,
      open: vi.fn(),
    }),
  );
  expect(html).toContain('data-mail-row');
  expect(html).toContain('data-avatar="sam@example.com"');
  expect(html).toContain('aria-current="true"');
  expect(html).toContain('<time');
  expect(html).toContain('New plan');
  expect(html).not.toContain('Long mail body');
});

it('shows the recipient avatar on outgoing follow-ups', () => {
  const html = renderToStaticMarkup(
    h(SmartRow, {
      m: {
        id: '2',
        from: 'me@example.com',
        to: 'sam@example.com',
        recipient: 'Sam',
        subject: 'Proposal',
      },
      outgoing: true,
      open: vi.fn(),
    }),
  );
  expect(html).toContain('To Sam');
  expect(html).toContain('data-avatar="sam@example.com"');
});

it('formats summary lists without a duplicate subject or executable markup', () => {
  const html = renderToStaticMarkup(
    h(AISummary, {
      text: 'Subject: Your plan\n\n- First point\n  continued\n• Second <img src=x>\n3. Third point',
    }),
  );
  expect(html.match(/<li /g)).toHaveLength(3);
  expect(html).toContain('First point continued');
  expect(html).not.toContain('Subject:');
  expect(html).not.toContain('<img');
});
