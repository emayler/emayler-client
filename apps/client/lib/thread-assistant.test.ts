import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import { ThreadAssistant } from '../components/mail/local-assistant';

vi.mock('@/lib/ai-actions', () => import('./ai-actions'));
vi.mock('@/lib/local-ai', () => import('./local-ai'));
vi.mock('@/components/ui/button', () => ({ Button: 'button' }));

describe('thread assistant layout', () => {
  it.each([true, false])('renders inline when collapsed=%s', (collapsed) => {
    const html = renderToStaticMarkup(
      createElement(ThreadAssistant, {
        context: () => 'private thread text',
        initialAction: 'summarize',
        collapsed,
        toggle: vi.fn(),
        close: vi.fn(),
      }),
    );
    expect(html).toContain('<section aria-label="Thread assistant"');
    expect(html).toContain('aria-expanded="' + !collapsed + '"');
    expect(html).toContain('Close assistant');
    expect(html).not.toMatch(/role="dialog"|aria-modal|fixed inset|private thread text/);
    expect(html.includes('Checking your connection')).toBe(!collapsed);
  });
});
