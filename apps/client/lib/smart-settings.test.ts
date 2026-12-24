import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it, vi } from 'vitest';
import { SmartSettings } from '../components/settings/smart-settings';

vi.mock('@/lib/smart-mail', () => import('./smart-mail'));
vi.mock('@/hooks/use-smart-mail', () => ({
  useSmartMail: () => ({
    account: 'example',
    email: 'test@example.org',
    get: () => 'manual',
    set: vi.fn(),
  }),
}));

it.each(['apple', 'cloud'] as const)('renders independent three-way controls for %s', (active) => {
  const html = renderToStaticMarkup(createElement(SmartSettings, { active }));
  expect(html).not.toContain('<select');
  const rows = html.split('class="ai-segments ai-modes"').slice(1);
  expect(html).not.toContain('Natural language search');
  expect(rows).toHaveLength(7);
  const names = new Set<string>();
  for (const row of rows) {
    const group = row.split('</div>')[0];
    expect(group.match(/type="radio"/g)).toHaveLength(3);
    expect(group.match(/checked=""/g)).toHaveLength(1);
    expect(group).toMatch(/value="manual" checked=""|checked="" value="manual"/);
    const ids = [...group.matchAll(/name="([^"]+)"/g)].map((m) => m[1]);
    expect(new Set(ids).size).toBe(1);
    names.add(ids[0]);
  }
  expect(names.size).toBe(7);
});
