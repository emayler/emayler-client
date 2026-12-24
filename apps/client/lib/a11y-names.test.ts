import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * Cheap static guard (the client test environment is node, so no DOM render):
 * every <button>/<Button> in the app must carry an accessible name, either an
 * aria-label/aria-labelledby/title, visible or sr-only text, a text-ish
 * expression, or a props spread that supplies one.
 */
const root = process.cwd();
function sources(dir: string, out: string[] = []): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (['node_modules', 'paraglide', 'dist', '.react-router'].includes(entry.name)) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) sources(full, out);
    else if (full.endsWith('.tsx') && !full.includes('.test.')) out.push(full);
  }
  return out;
}

const TAG = /<(button|Button)\b((?:[^<>]|=>|\{[^{}]*\})*?)>([\s\S]*?)<\/\1>/g;
const NAMED_ATTR = /aria-label|aria-labelledby|\btitle=|\{\.\.\.[A-Za-z.]+\}/;

export function unnamedButtons(raw: string): number[] {
  const bad: number[] = [];
  // Commented-out JSX is not rendered; blank it but keep line numbers.
  const source = raw.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, ' '));
  for (const match of source.matchAll(TAG)) {
    const [, , attrs = '', body = ''] = match;
    if (NAMED_ATTR.test(attrs)) continue;
    if (/sr-only|\balt="[^"]+"/.test(body)) continue;
    const withoutTags = body.replace(/<[^>]+>/g, ' ');
    // Plain text outside {expressions}.
    if (/[A-Za-z]{2,}/.test(withoutTags.replace(/\{[\s\S]*?\}/g, ' '))) continue;
    // An expression that renders text: a string literal, a message call, a label/children prop.
    const exprs = withoutTags.match(/\{[\s\S]*?\}/g) ?? [];
    if (exprs.some((e) => /['"`]|m\[|messages\[|label|children|name|text|title/i.test(e))) continue;
    bad.push(source.slice(0, match.index).split('\n').length);
  }
  return bad;
}

describe('accessible names on buttons', () => {
  it('detects an icon-only button without a name', () => {
    expect(unnamedButtons('<button onClick={x}><X className="a" /></button>')).toEqual([1]);
    expect(unnamedButtons('<button aria-label="Close"><X /></button>')).toEqual([]);
    expect(unnamedButtons('<Button size="icon"><X /><span className="sr-only">Close</span></Button>')).toEqual([]);
    expect(unnamedButtons("<Button>{m['a.b']()}</Button>")).toEqual([]);
    expect(unnamedButtons('<button title={t}><X /></button>')).toEqual([]);
  });

  it('has no icon-only button without an accessible name in app/ and components/', () => {
    const offenders: string[] = [];
    for (const file of ['app', 'components'].flatMap((d) => sources(path.join(root, d)))) {
      const rel = path.relative(root, file);
      for (const line of unnamedButtons(fs.readFileSync(file, 'utf8'))) offenders.push(`${rel}:${line}`);
    }
    expect(offenders).toEqual([]);
  });
});
