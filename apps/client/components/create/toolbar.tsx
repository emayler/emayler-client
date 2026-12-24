import {
  Bold,
  Heading1,
  Heading2,
  Heading3,
  Italic,
  List,
  ListOrdered,
  Redo2,
  Strikethrough,
  TextQuote,
  Underline,
  Undo2,
  type LucideIcon,
} from 'lucide-react';
import type { ChainedCommands, Editor } from '@tiptap/core';
import { m } from '@/paraglide/messages';
import { cn } from '@/lib/utils';

type Tool = {
  icon: LucideIcon;
  label: () => string;
  run: (chain: ChainedCommands) => ChainedCommands;
  active?: [string, Record<string, unknown>?];
  can?: (editor: Editor) => boolean;
};

const tools: Tool[] = [
  { icon: Bold, label: m['pages.createEmail.editor.menuBar.bold'], run: (c) => c.toggleBold(), active: ['bold'] },
  { icon: Italic, label: m['pages.createEmail.editor.menuBar.italic'], run: (c) => c.toggleItalic(), active: ['italic'] },
  { icon: Underline, label: m['pages.createEmail.editor.menuBar.underline'], run: (c) => c.toggleUnderline(), active: ['underline'] },
  { icon: Strikethrough, label: m['pages.createEmail.editor.menuBar.strikethrough'], run: (c) => c.toggleStrike(), active: ['strike'] },
  { icon: Heading1, label: m['common.composer.heading1'], run: (c) => c.toggleHeading({ level: 1 }), active: ['heading', { level: 1 }] },
  { icon: Heading2, label: m['common.composer.heading2'], run: (c) => c.toggleHeading({ level: 2 }), active: ['heading', { level: 2 }] },
  { icon: Heading3, label: m['common.composer.heading3'], run: (c) => c.toggleHeading({ level: 3 }), active: ['heading', { level: 3 }] },
  { icon: List, label: m['pages.createEmail.editor.menuBar.bulletList'], run: (c) => c.toggleBulletList(), active: ['bulletList'] },
  { icon: ListOrdered, label: m['pages.createEmail.editor.menuBar.orderedList'], run: (c) => c.toggleOrderedList(), active: ['orderedList'] },
  { icon: TextQuote, label: m['common.composer.blockQuote'], run: (c) => c.toggleBlockquote(), active: ['blockquote'] },
  { icon: Undo2, label: m['common.composer.undo'], run: (c) => c.undo(), can: (e) => e.can().undo() },
  { icon: Redo2, label: m['common.composer.redo'], run: (c) => c.redo(), can: (e) => e.can().redo() },
];

export const Toolbar = ({ editor }: { editor: Editor | null }) => {
  if (!editor) return null;
  return (
    <div className="bg-muted flex flex-wrap items-center gap-0.5 self-start rounded-3xl p-1">
      {tools.map(({ icon: Icon, label, run, active, can }) => {
        const on = !!active && editor.isActive(...active);
        return (
          <button
            key={label()}
            type="button"
            aria-label={label()}
            title={label()}
            aria-pressed={active ? on : undefined}
            disabled={can ? !can(editor) : false}
            // Keep the selection in the editor.
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => run(editor.chain().focus()).run()}
            className={cn(
              'flex size-8 items-center justify-center rounded-full transition-colors disabled:opacity-40',
              on ? 'bg-primary text-primary-foreground' : 'hover:bg-accent',
            )}
          >
            <Icon className="size-4" />
          </button>
        );
      })}
    </div>
  );
};
