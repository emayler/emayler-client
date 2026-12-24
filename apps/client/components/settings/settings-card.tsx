import { footerClass } from './settings-ui';
import { cn } from '@/lib/utils';

interface SettingsCardProps extends Omit<React.HTMLAttributes<HTMLElement>, 'title'> {
  title: string;
  description?: React.ReactNode;
  children: React.ReactNode;
  footer?: React.ReactNode;
  action?: React.ReactNode;
}

export function SettingsCard({
  title,
  description,
  children,
  footer,
  action,
  className,
  ...props
}: SettingsCardProps) {
  return (
    <section className={cn('w-full space-y-5', className)} {...props}>
      <header className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
        <div className="min-w-0 space-y-1">
          <h1 className="text-xl leading-tight font-[650] tracking-[-0.025em]">{title}</h1>
          {description && (
            <p className="text-muted-foreground text-[15px] leading-snug">{description}</p>
          )}
        </div>
        {action && (
          <div className="flex max-w-full min-w-0 flex-wrap items-center gap-2 sm:shrink-0">
            {action}
          </div>
        )}
      </header>
      <div className="space-y-5">{children}</div>
      {footer && <div className={footerClass}>{footer}</div>}
    </section>
  );
}
