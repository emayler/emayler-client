import type { ReactNode } from 'react';
import { TitlebarDragRegion } from '@/components/ui/titlebar-drag-region';
import { Wordmark } from '@/components/ui/wordmark';
import { cn } from '@/lib/utils';
import { Scene } from './scene';

/** A full window before the mail: the landscape, the name, and one sheet in the middle. */
export function Stage({
  children,
  back,
  className,
}: {
  children: ReactNode;
  back?: ReactNode;
  className?: string;
}) {
  return (
    <main className="text-foreground relative isolate flex min-h-dvh w-full flex-col overflow-hidden px-[18px] md:px-[clamp(24px,8vw,115px)]">
      <Scene />
      <header className="relative flex h-28 shrink-0 items-center justify-between">
        <TitlebarDragRegion className="absolute inset-y-0 -inset-x-[115px]" />
        <Wordmark className="pointer-events-none relative h-8 w-auto" />
        <div className="relative">{back}</div>
      </header>
      <section
        className={cn(
          'relative m-auto w-full max-w-[460px] rounded-[32px] bg-(--stage-sheet) p-7 shadow-(--shadow-pop) md:p-10',
          className,
        )}
      >
        {children}
      </section>
      <div className="h-20 shrink-0" />
    </main>
  );
}

export const stageTitle = 'text-[30px] leading-[1.18] font-semibold tracking-[-0.04em]';
