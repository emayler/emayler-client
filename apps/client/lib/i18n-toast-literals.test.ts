import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * Guards against new hard-coded English toast copy bypassing paraglide:
 * every toast(...) / toast.error/success/info/warning(...) call must pass a
 * translated or variable message, never a string literal.
 */
const ROOTS = ['components', 'app', 'lib', 'hooks'];

function walk(dir: string, files: string[] = []): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === 'node_modules') continue;
      walk(full, files);
    } else if (
      /\.(ts|tsx)$/.test(entry.name) &&
      !entry.name.includes('.test.') &&
      entry.name !== 'toast.tsx'
    ) {
      files.push(full);
    }
  }
  return files;
}

function stripComments(source: string): string {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/(^|[^:])\/\/.*$/gm, '$1');
}

describe('toast copy uses paraglide messages', () => {
  it('has no literal strings in toast(...) calls', () => {
    const root = process.cwd();
    const offenders: string[] = [];
    const callPattern = /\btoast(?:\.(?:error|success|info|warning|message))?\(\s*(['"`])/g;

    for (const rel of ROOTS) {
      const dir = path.join(root, rel);
      if (!fs.existsSync(dir)) continue;
      for (const file of walk(dir)) {
        const source = stripComments(fs.readFileSync(file, 'utf8'));
        if (!callPattern.test(source)) {
          callPattern.lastIndex = 0;
          continue;
        }
        callPattern.lastIndex = 0;
        const lines = source.split('\n');
        lines.forEach((line, index) => {
          if (/\btoast(?:\.(?:error|success|info|warning|message))?\(\s*(['"`])/.test(line)) {
            offenders.push(`${path.relative(root, file)}:${index + 1}: ${line.trim()}`);
          }
        });
      }
    }

    expect(offenders).toEqual([]);
  });
});
