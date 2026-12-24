import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { useThreadNotes } from '@/hooks/use-notes';
import { Button } from '@/components/ui/button';
import { StickyNote } from 'lucide-react';
import { lazy, Suspense, useState } from 'react';
import { m } from '@/paraglide/messages';
import { cn } from '@/lib/utils';

interface NotesPanelProps {
  threadId: string;
  className?: string;
}

// The open panel (sortable note list, dnd-kit) only renders on demand; keep
// it out of the thread-view bundle and load it when the trigger is opened.
// The trigger itself stays here so the button and count paint immediately.
const LazyNotesPanelBody = lazy(() => import('./note-panel-body'));

export function NotesPanel({ threadId, className }: NotesPanelProps) {
  const {
    data: { notes },
  } = useThreadNotes(threadId);
  const [isOpen, setIsOpen] = useState(false);

  return (
    <div className="relative">
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="sm"
            className={cn(className, notes.length > 0 && 'text-(--mail-accent)')}
            aria-expanded={isOpen}
            onClick={() => setIsOpen(!isOpen)}
          >
            <StickyNote
              className={cn(
                'h-4 w-4',
                notes.length > 0 ? 'fill-amber-200 dark:fill-amber-900' : 'text-icon-muted',
              )}
            />
            {notes.length > 0 && (
              <span className="bg-primary text-primary-foreground absolute -top-1 -right-1 flex h-4 w-4 items-center justify-center rounded-full text-[10px]">
                {notes.length}
              </span>
            )}
            <span className="sr-only">{m['common.notes.title']()}</span>
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">
          <p>{m['common.notes.noteCount']({ count: notes.length })}</p>
        </TooltipContent>
      </Tooltip>

      {isOpen && (
        <Suspense fallback={null}>
          <LazyNotesPanelBody threadId={threadId} onClose={() => setIsOpen(false)} />
        </Suspense>
      )}
    </div>
  );
}
