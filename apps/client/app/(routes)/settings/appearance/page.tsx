import { InstantSetting } from '@/components/settings/instant-setting';
import { useUnsavedSettings } from '@/hooks/use-unsaved-settings';
import { MailAppearanceControls } from '@/components/settings/mail-appearance';
import { defaultAppearance, type MailAppearance } from '@emayl/contract';
import { applyAppearance, readAppearance } from '@/lib/mail-appearance-apply';
import {
  Form,
  FormControl,
  FormField,
  FormItem,
  FormLabel,
  FormMessage,
} from '@/components/ui/form';
import {
  SettingsGroup,
  primaryButton,
  rowClass,
  rowTitle,
} from '@/components/settings/settings-ui';
import { SettingsCard } from '@/components/settings/settings-card';
import { zodResolver } from '@hookform/resolvers/zod';
import { useTRPC } from '@/providers/query-provider';
import { useMutation } from '@tanstack/react-query';
import { useSettings } from '@/hooks/use-settings';
import { Laptop, Moon, Sun } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { useForm } from 'react-hook-form';
import { m } from '@/paraglide/messages';
import { useTheme } from 'next-themes';
import { RadioGroup } from 'radix-ui';
import { applyTheme } from '@/lib/theme-transition';
import { sameValues } from '@/lib/settings-dirty';
import { cn } from '@/lib/utils';
import { useEffect, useMemo, useRef, useState } from 'react';
import { toast } from 'sonner';
import * as z from 'zod';

const formSchema = z.object({
  colorTheme: z.enum(['dark', 'light', 'system']),
  sidebarOpacity: z.number().min(0).max(100),
});

type Theme = 'dark' | 'light' | 'system';

export default function AppearancePage() {
  const [isSaving, setIsSaving] = useState(false);

  const { data, refetch } = useSettings();
  const savedAppearance = useMemo(
    () => readAppearance(data?.settings.appearance),
    [data?.settings.appearance],
  );
  const [pending, setPending] = useState<MailAppearance | null>(null);
  const appearance = pending ?? savedAppearance;
  // Changing a control and changing it back is not an unsaved change.
  const appearanceDirty = pending !== null && !sameValues(pending, savedAppearance);
  const { theme, resolvedTheme, systemTheme, setTheme } = useTheme();
  const trpc = useTRPC();
  const { mutateAsync: saveUserSettings } = useMutation(trpc.settings.save.mutationOptions());

  const form = useForm<z.infer<typeof formSchema>>({
    resolver: zodResolver(formSchema),
    defaultValues: {
      colorTheme: data?.settings.colorTheme || (theme as Theme),
      sidebarOpacity: data?.settings.sidebarOpacity ?? 50,
    },
  });

  // useForm captures defaultValues only at mount, before the async
  // settings query resolves — the same trap ThemeSettingsSync fixes
  // for the theme. Reset once when settings first load so the slider's
  // starting value is the persisted preference (or the 50 default when
  // the stored settings predate the key), never an uninitialised 0.
  const settingsSyncedRef = useRef(false);
  useEffect(() => {
    if (!settingsSyncedRef.current && data?.settings) {
      settingsSyncedRef.current = true;
      form.reset({
        colorTheme: data.settings.colorTheme || (theme as Theme),
        sidebarOpacity: data.settings.sidebarOpacity ?? 50,
      });
    }
  }, [data, form, theme]);

  // Sidebar opacity previews live (via --sidebar-opacity, the same
  // variable ClientProviders drives from the saved setting) but only
  // persists on Save, like the theme above. Leaving without saving
  // restores the saved value's preview.
  useEffect(() => {
    applyAppearance(appearance);
    return () => applyAppearance(savedAppearance);
  }, [appearance, savedAppearance]);

  const savedOpacity = data?.settings.sidebarOpacity ?? 50;
  const savedOpacityRef = useRef(savedOpacity);
  savedOpacityRef.current = savedOpacity;
  useEffect(
    () => () => {
      document.documentElement.style.setProperty(
        '--sidebar-opacity',
        String(savedOpacityRef.current / 100),
      );
    },
    [],
  );
  const applyOpacityPreview = (value: number) => {
    document.documentElement.style.setProperty('--sidebar-opacity', String(value / 100));
  };

  useUnsavedSettings((form.formState.isDirty || appearanceDirty) && !isSaving);

  async function onSubmit(values: z.infer<typeof formSchema>) {
    if (data) {
      setIsSaving(true);
      try {
        await saveUserSettings({
          appearance,
          colorTheme: values.colorTheme,
          sidebarOpacity: values.sidebarOpacity ?? 50,
        });
        savedOpacityRef.current = values.sidebarOpacity;
        applyTheme(values.colorTheme, resolvedTheme, systemTheme, setTheme);
        const refreshed = await refetch();
        if (!refreshed.isError) { setPending(null); form.reset(values); }
        toast.success(m['common.settings.saved']());
      } catch {
        toast.error(m['common.settings.failedToSave']());
      } finally {
        setIsSaving(false);
      }
    }
  }

  if (!data?.settings) return null;

  const themes = [
    { value: 'light', label: m['common.themes.light'](), icon: Sun },
    { value: 'dark', label: m['common.themes.dark'](), icon: Moon },
    { value: 'system', label: m['common.themes.system'](), icon: Laptop },
  ] as const;

  return (
    <SettingsCard
      title={m['pages.settings.appearance.title']()}
      description={m['pages.settings.ui.appearanceDescription']()}
      action={
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={isSaving}
          onClick={() => {
            setPending(defaultAppearance);
            // setValue (not reset) keeps the saved values as the baseline, so
            // Save is enabled exactly when the defaults differ from what is saved.
            form.setValue('colorTheme', 'system', { shouldDirty: true });
            form.setValue('sidebarOpacity', 50, { shouldDirty: true });
            applyOpacityPreview(50);
          }}
        >
          {m['pages.settings.ui.resetDefaults']()}
        </Button>
      }
      footer={
        <Button type="submit" form="appearance-form" disabled={isSaving || (!form.formState.isDirty && !appearanceDirty)} className={primaryButton}>
          {isSaving ? m['common.actions.saving']() : m['common.actions.saveChanges']()}
        </Button>
      }
    >
      <Form {...form}>
        <form className="space-y-4" id="appearance-form" onSubmit={form.handleSubmit(onSubmit)}>
          <SettingsGroup>
            <FormField
              control={form.control}
              name="colorTheme"
              render={({ field }) => (
                <FormItem data-setting="theme" className={cn(rowClass, 'flex-wrap')}>
                  <FormLabel className={cn(rowTitle, 'flex-1')}>
                    {m['pages.settings.appearance.theme']()}
                  </FormLabel>
                  <FormControl>
                    <RadioGroup.Root
                      aria-label={m['pages.settings.appearance.theme']()}
                      value={field.value}
                      onValueChange={field.onChange}
                      disabled={isSaving}
                      orientation="horizontal"
                      className="bg-muted flex max-w-full shrink-0 flex-wrap items-center gap-0.5 rounded-lg p-0.5 dark:bg-surface"
                    >
                      {themes.map(({ value, label, icon: Icon }) => {
                        const selected = field.value === value;
                        return (
                          <RadioGroup.Item
                            key={value}
                            value={value}
                            className={cn(
                              'flex h-7 items-center gap-1.5 rounded-md px-2.5 text-[13px] transition-colors focus-visible:ring-2 focus-visible:ring-ring',
                              selected
                                ? 'text-foreground bg-white shadow-xs ring-1 ring-black/5 dark:bg-surface-selected dark:text-white dark:ring-white/15'
                                : 'text-muted-foreground hover:text-foreground',
                            )}
                          >
                            <Icon className="size-3.5" />
                            {label}
                          </RadioGroup.Item>
                        );
                      })}
                    </RadioGroup.Root>
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
            <FormField
              control={form.control}
              name="sidebarOpacity"
              render={({ field }) => (
                <FormItem data-setting="sidebarOpacity" className={cn(rowClass, 'flex-wrap')}>
                  <FormLabel className={cn(rowTitle, 'min-w-0 flex-1')}>{m['pages.settings.ui.sidebarOpacity']()}</FormLabel>
                  <FormControl>
                    <div className="flex min-h-6 min-w-0 max-w-full items-center gap-2.5">
                      <input
                        type="range"
                        disabled={isSaving}
                        min={0}
                        max={100}
                        step={1}
                        aria-label={m['pages.settings.ui.sidebarOpacity']()}
                        className="h-6 w-32 max-w-full cursor-pointer bg-transparent sm:w-44 accent-[var(--mail-accent)]"
                        value={field.value}
                        onChange={(event) => {
                          const value = Number(event.target.value);
                          field.onChange(value);
                          applyOpacityPreview(value);
                        }}
                      />
                      <span className="w-10 shrink-0 text-right text-[13px] tabular-nums">
                        {field.value}%
                      </span>
                    </div>
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
          </SettingsGroup>
          <InstantSetting anchor="animations" name="animations" title={m['pages.settings.general.animations']()} description={m['pages.settings.general.animationsDescription']()} />
          <MailAppearanceControls value={appearance} update={setPending} disabled={isSaving} />
        </form>
      </Form>
    </SettingsCard>
  );
}
