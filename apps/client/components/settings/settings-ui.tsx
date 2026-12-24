import { surface } from '@/components/ai-settings/ui';
import { cn } from '@/lib/utils';

/**
 * Building blocks for the /settings pages. They share the mail UI's look
 * (see components/ai-settings/ui.tsx): hairline borders, recessed grouped
 * surfaces, 13px secondary copy and h-8 controls.
 */

export {
  hairline,
  surface,
  field,
  subtleButton,
  primaryButton,
  SectionHeader,
  IconTile,
} from '@/components/ai-settings/ui';

/** Divider colour for rows stacked inside a group. */
export const rowDivider = 'space-y-1 py-1';

/** Layout for a single setting row. Also usable on a <FormItem>. */
export const rowClass = 'flex flex-wrap items-center gap-3 space-y-0 px-4 py-3';

/** Row title / description typography (works on FormLabel / FormDescription). */
export const rowTitle = 'text-sm font-medium leading-snug';
export const rowDescription = 'text-muted-foreground text-sm leading-snug';

/** Compact select / combobox trigger matching the mail search field. */
export const selectTrigger =
  'h-10 w-full rounded-xl border-0 bg-background text-sm shadow-none hover:bg-surface-hover focus:ring-1 focus:ring-mainBlue/60 focus:ring-offset-0 md:w-[220px] [&_svg]:size-4';

/** Square ghost icon button used for row actions (edit, delete…). */
export const iconButton =
  'text-iconLight dark:text-iconDark size-9 rounded-full px-0 hover:bg-surface-active [&_svg]:size-4';

/** Destructive variant of `iconButton`, mirrors the mail list's delete action. */
export const destructiveIconButton =
  'size-9 rounded-full px-0 text-danger-accent hover:bg-danger-surface hover:text-danger-accent [&_svg]:size-4';

/** Destructive button styled like the thread toolbar's delete button. */
export const destructiveButton =
  'h-9 rounded-full bg-danger-surface px-4 text-sm font-medium text-danger-accent shadow-none hover:bg-danger-surface-hover';

/** Keyboard key chip, same as the ⌘K hint in the mail toolbar. */
export const kbd =
  'bg-muted text-muted-foreground inline-flex h-6 min-w-6 items-center justify-center rounded-md px-1.5 text-sm select-none dark:bg-surface-control dark:text-subtle-strong';

/** A recessed surface holding rows separated by spacing. */
export function SettingsGroup({
  children,
  className,
}: {
  children: React.ReactNode;
  className?: string;
}) {
  return <div className={cn(surface, rowDivider, 'overflow-hidden', className)}>{children}</div>;
}

/** A label/description on the left, a control on the right. */
export function SettingsRow({
  title,
  description,
  icon,
  children,
  className,
}: {
  title: React.ReactNode;
  description?: React.ReactNode;
  icon?: React.ReactNode;
  children?: React.ReactNode;
  className?: string;
}) {
  return (
    <div className={cn(rowClass, className)}>
      {icon}
      <div className="min-w-0 flex-1 space-y-0.5">
        <div className={rowTitle}>{title}</div>
        {description && <p className={rowDescription}>{description}</p>}
      </div>
      {children && <div className="flex shrink-0 items-center gap-2">{children}</div>}
    </div>
  );
}

/** Centered muted message for empty / error states inside a group. */
export function SettingsEmpty({ children }: { children: React.ReactNode }) {
  return (
    <div className={cn(surface, 'text-muted-foreground px-4 py-8 text-center text-sm')}>
      {children}
    </div>
  );
}

/** Footer wrapper re-used by SettingsCard. */
export const footerClass = 'flex items-center justify-end gap-2 pt-1';
