import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import { keyboardShortcuts, type Shortcut } from '../../config/shortcuts';

const MODS = ['mod', 'meta', 'ctrl', 'control', 'alt', 'shift'];
// 'mod' is ⌘ on macOS, which is what the native menu uses; treat meta as mod.
const norm = (k: string) => (k.toLowerCase() === 'meta' || k.toLowerCase() === 'control' ? 'mod' : k.toLowerCase());
function signature(s: Shortcut): string {
  if (s.type === 'sequence') return s.keys.map(norm).join('>');
  const keys = s.keys.map(norm);
  const mods = keys.filter((k) => MODS.includes(k)).sort();
  const rest = keys.filter((k) => !MODS.includes(k));
  return [...mods, ...rest].join('+');
}
const inScope = (scope: string) => keyboardShortcuts.filter((s) => s.scope === scope);

// Scopes that can be live at the same moment. The thread pane disables the
// mail list scope while a thread is open, so those two never overlap.
const LIVE_GROUPS: string[][] = [
  ['global', 'navigation', 'app', 'thread-display'],
  ['global', 'navigation', 'app', 'mail-list'],
];

describe('shortcut registry', () => {
  it('has no duplicate binding inside one scope', () => {
    for (const scope of new Set(keyboardShortcuts.map((s) => s.scope))) {
      const sigs = inScope(scope).map(signature);
      expect({ scope, dupes: sigs.filter((s, i) => sigs.indexOf(s) !== i) }).toEqual({ scope, dupes: [] });
    }
  });

  it('has no binding shared by two scopes that are live together', () => {
    const clashes: string[] = [];
    for (const group of LIVE_GROUPS) {
      const seen = new Map<string, string>();
      for (const s of keyboardShortcuts.filter((x) => group.includes(x.scope))) {
        const sig = signature(s);
        const prev = seen.get(sig);
        if (prev && prev !== s.scope) clashes.push(`${sig}: ${prev} vs ${s.scope}/${s.action}`);
        seen.set(sig, s.scope);
      }
    }
    expect(clashes).toEqual([]);
  });

  it('never lets a single key shadow the first key of a go-to sequence', () => {
    for (const group of LIVE_GROUPS) {
      const live = keyboardShortcuts.filter((s) => group.includes(s.scope));
      const prefixes = new Set(live.filter((s) => s.type === 'sequence').map((s) => norm(s.keys[0]!)));
      const shadowing = live.filter((s) => s.type !== 'sequence' && s.keys.length === 1 && prefixes.has(norm(s.keys[0]!)));
      expect(shadowing.map((s) => s.action)).toEqual([]);
    }
  });

  it('keeps ⇧⌘L (Lock OpenMayl), ⌘B, ⌘, and the macOS app chords exclusive to the app scope', () => {
    const reserved = ['mod+shift+l', 'mod+b', 'mod+,', 'mod+q', 'mod+w', 'mod+h', 'mod+m'];
    const stolen = keyboardShortcuts
      .filter((s) => s.scope !== 'app' && reserved.includes(signature(s)))
      .map((s) => `${s.scope}/${s.action}`);
    expect(stolen).toEqual([]);
    const lock = inScope('app').find((s) => s.action === 'lockEmayl');
    expect(lock && signature(lock)).toBe('mod+shift+l');
  });

  it('lets the composer reuse Esc only because it checks focus is inside the composer', () => {
    const composerEsc = inScope('compose').filter((s) => signature(s) === 'escape');
    expect(composerEsc.map((s) => s.action)).toEqual(['closeCompose']);
    const src = fs.readFileSync(path.join(process.cwd(), 'components/create/email-composer.tsx'), 'utf8');
    expect(src).toContain('rootRef.current?.contains(document.activeElement)');
  });
});

describe('shortcut handlers match the settings list', () => {
  const root = process.cwd();
  const read = (f: string) => fs.readFileSync(path.join(root, f), 'utf8');
  const files: Record<string, string[]> = {
    global: ['lib/hotkeys/global-hotkeys.tsx'],
    navigation: ['lib/hotkeys/navigation-hotkeys.tsx'],
    'thread-display': ['lib/hotkeys/thread-display-hotkeys.tsx'],
    'mail-list': ['lib/hotkeys/mail-list-hotkeys.tsx'],
  };
  // Handled outside react-hotkeys: the palette listens for ⌘F itself.
  const external = new Set(['findMail']);

  it('has a handler for every listed action', () => {
    const missing: string[] = [];
    for (const s of keyboardShortcuts) {
      const sources = files[s.scope];
      if (!sources || external.has(s.action)) continue;
      const text = sources.map(read).join('\n');
      if (!new RegExp(`\\b${s.action}\\b`).test(text)) missing.push(`${s.scope}/${s.action}`);
    }
    expect(missing).toEqual([]);
  });

  it('only registers the lock/sidebar/settings/compose chords where the list says', () => {
    expect(read('components/providers/sidebar-hotkey.tsx')).toContain('meta+b, ctrl+b');
    expect(read('hooks/use-compose-editor.ts')).toContain("'Mod-Enter'");
    expect(read('components/settings/mac-controls.tsx')).toContain('decideLockKey');
    expect(read('components/desktop-bridge.tsx')).toContain("'menu:new-message'");
  });

  it('ignores typing targets: no hotkey hook opts into form tags or contenteditable', () => {
    const offenders: string[] = [];
    for (const f of [...Object.values(files).flat(), 'components/providers/sidebar-hotkey.tsx']) {
      const text = read(f);
      if (/enableOnContentEditable|enableOnFormTags:\s*true/.test(text)) offenders.push(f);
      // thread rows are role=option; that is the only tag we opt into.
      const m = text.match(/enableOnFormTags:\s*\[([^\]]*)\]/);
      if (m && m[1]!.trim() !== "'option'") offenders.push(f);
    }
    expect(offenders).toEqual([]);
  });
});
