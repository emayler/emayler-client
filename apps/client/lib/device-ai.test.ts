import { createElement as h, Fragment, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import { ComposerAI, QuickReply, ReplyIntent, ThreadAI } from '../components/mail/quick-ai';

const enabled = vi.hoisted(() => vi.fn());
vi.mock('@/lib/device-ai', () => ({ useDeviceAI: enabled }));
vi.mock('@/lib/ai-actions', () => import('./ai-actions'));
vi.mock('@/lib/local-ai', () => import('./local-ai'));
vi.mock('../components/mail/local-assistant', () => ({ LocalAssistant: () => null }));
vi.mock('@/components/ui/dropdown-menu', () => ({
  DropdownMenu: Fragment,
  DropdownMenuTrigger: Fragment,
  DropdownMenuContent: () => null,
  DropdownMenuItem: () => null,
}));

describe('device AI controls', () => {
  it.each([false, true])('keeps mail usable with AI enabled=%s', (on) => {
    enabled.mockReturnValue(on);
    const context = vi.fn(() => 'private text');
    const html = renderToStaticMarkup(
      h(
        Fragment,
        null,
        h(ThreadAI, {
          context,
          children: (button: ReactNode) => h('header', null, 'Mail', button),
        }),
        h(ReplyIntent, { children: h(QuickReply, { id: 'one', open: vi.fn() }) }),
        h(ComposerAI, { context, disabled: false, hasDraft: true, onApply: vi.fn() }),
      ),
    );
    expect(html).toContain('Mail');
    for (const label of ['Summarize', 'Draft reply', 'Polish']) {
      expect(html.includes(label)).toBe(on);
    }
    expect(context).not.toHaveBeenCalled();
  });
});
