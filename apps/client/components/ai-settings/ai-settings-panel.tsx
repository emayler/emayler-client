import {
  AiSettingsLayoutContext,
  IconTile,
  PaneFooter,
  SectionHeader,
  field,
  hairline,
  primaryButton,
  subtleButton,
  surface,
  type AiSettingsLayout,
} from './ui';
import {
  Ban,
  FileText,
  ListChecks,
  PenLine,
  Plus,
  RotateCcw,
  ShieldCheck,
  Tag,
  Tags,
  Trash2,
  Zap,
} from 'lucide-react';
import { MAX_AI_LABELS, aiSettingsSchema, type AiSettings } from '@emayl/contract';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group';
import { defaultLabels } from '@emayl/contract';
import { useAiSettings } from '@/hooks/use-ai-settings';
import { Textarea } from '@/components/ui/textarea';
import { Checkbox } from '@/components/ui/checkbox';
import { PromptsEditor } from './prompts-editor';
import { Switch } from '@/components/ui/switch';
import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { Input } from '@/components/ui/input';
import { useEffect, useState } from 'react';
import { cn } from '@/lib/utils';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';

type AiLabel = NonNullable<AiSettings['labels']>[number];

const SECTIONS = [
  { value: 'features', label: () => m['pages.settings.ai.sectionFeatures'](), icon: Zap },
  { value: 'labels', label: () => m['pages.settings.ai.sectionLabels'](), icon: Tags },
  { value: 'prompts', label: () => m['pages.settings.ai.sectionPrompts'](), icon: FileText },
] as const;

/**
 * AI settings: background features, plan usage, auto-label list and prompts.
 * `dialog` renders a side nav with a scrolling pane; `page` renders inline tabs.
 */
export function AiSettingsPanel({ layout = 'page' }: { layout?: AiSettingsLayout }) {
  const isDialog = layout === 'dialog';
  const { settings } = useAiSettings();
  const [tab, setTab] = useState<string>('features');
  // With AI off only the master switch matters, so the other sections lock.
  const activeTab = settings.disabled ? 'features' : tab;

  return (
    <AiSettingsLayoutContext.Provider value={layout}>
      <Tabs
        value={activeTab}
        onValueChange={setTab}
        orientation={isDialog ? 'vertical' : 'horizontal'}
        className={cn('w-full', isDialog && 'flex min-h-0 flex-1 flex-col md:flex-row')}
      >
        <TabsList
          className={cn(
            'h-auto shrink-0 justify-start gap-1 rounded-none bg-transparent p-0',
            isDialog
              ? cn(
                  'overflow-x-auto border-b px-3 py-2 md:w-48 md:flex-col md:items-stretch md:border-r md:border-b-0 md:p-3',
                  hairline,
                )
              : cn('w-full border-b pb-2', hairline),
          )}
        >
          {SECTIONS.map(({ value, label, icon: Icon }) => (
            <TabsTrigger
              key={value}
              value={value}
              disabled={settings.disabled && value !== 'features'}
              className={cn(
                'text-muted-foreground hover:text-foreground h-8 justify-start gap-2 rounded-lg px-2.5 text-[13px] font-normal',
                'data-[state=active]:text-foreground data-[state=active]:bg-surface-active data-[state=active]:shadow-none',
                'hover:bg-surface-hover',
              )}
            >
              <Icon className="size-4" />
              {label()}
            </TabsTrigger>
          ))}
        </TabsList>

        <div className={cn(isDialog && 'min-h-0 flex-1 overflow-y-auto')}>
          <TabsContent value="features" className={paneClass(isDialog)}>
            <FeaturesPane />
          </TabsContent>
          <TabsContent value="labels" className={paneClass(isDialog)}>
            <LabelListEditor />
          </TabsContent>
          <TabsContent value="prompts" className={paneClass(isDialog)}>
            <PromptsEditor />
          </TabsContent>
        </div>
      </Tabs>
    </AiSettingsLayoutContext.Provider>
  );
}

const paneClass = (isDialog: boolean) =>
  cn('mt-0 space-y-5 focus-visible:ring-0 focus-visible:ring-offset-0', isDialog ? 'p-5' : 'pt-5');

/* -------------------------------------------------------------------------- */
/*                                  Features                                  */
/* -------------------------------------------------------------------------- */

function FeaturesPane() {
  const { settings } = useAiSettings();
  return (
    <>
      <DisableAiCheckbox />
      {settings.disabled ? null : (
        <>
          <div className="space-y-3">
            <SectionHeader
              title={m['pages.settings.ai.backgroundAi']()}
              description={m['pages.settings.ai.backgroundDesc']()}
            />
            <FeatureToggles />
          </div>
          <p className="text-muted-foreground flex items-center gap-1.5 text-xs">
            <ShieldCheck className="size-3.5 shrink-0" />
            {m['pages.settings.ai.neverProcessed']()}
          </p>
        </>
      )}
    </>
  );
}

const disabledFeatures = () => [
  m['pages.settings.ai.disabledChat'](),
  m['pages.settings.ai.disabledCompose'](),
  m['pages.settings.ai.disabledSummaries'](),
  m['pages.settings.ai.disabledAuto'](),
  m['pages.settings.ai.disabledMcp'](),
];

/** Master switch: turns off every AI feature in the app and on the server. */
function DisableAiCheckbox() {
  const { settings } = useAiSettings();
  const disabled = settings.disabled;

  return (
    <div
      className={cn(
        surface,
        'p-4 transition-colors',
        disabled && 'border-border bg-muted/40 dark:border-white/10 dark:bg-white/[0.03]',
      )}
    >
      <div className="flex items-start gap-3">
        <Checkbox
          id="ai-disabled"
          checked
          disabled
          className={cn(
            'mt-0.5 rounded-[4px] border-border-strong',
            'data-[state=checked]:border-muted-foreground/40 data-[state=checked]:bg-muted-foreground/20 data-[state=checked]:text-foreground',
            '[&_svg]:size-3',
          )}
        />
        <div className="min-w-0 flex-1 space-y-0.5">
          <Label htmlFor="ai-disabled" className="cursor-pointer text-sm font-medium">
            {m['pages.settings.ai.disableAi']()}
          </Label>
          <p className="text-muted-foreground text-[13px] leading-snug">
            {m['pages.settings.ai.disableNote']()}
          </p>
        </div>
      </div>
      {disabled && (
        <ul className="text-muted-foreground mt-3 grid gap-1.5 pl-7 text-[13px] sm:grid-cols-2">
          {disabledFeatures().map((feature) => (
            <li key={feature} className="flex items-center gap-1.5">
              <Ban className="text-muted-foreground/70 size-3 shrink-0" />
              {feature}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

const features = (): {
  key: 'summaries' | 'autoLabels' | 'replyDrafts';
  title: string;
  body: string;
  icon: typeof Zap;
}[] => [
  {
    key: 'summaries',
    title: m['pages.settings.ai.featSummariesTitle'](),
    body: m['pages.settings.ai.featSummariesBody'](),
    icon: ListChecks,
  },
  {
    key: 'autoLabels',
    title: m['pages.settings.ai.featLabelsTitle'](),
    body: m['pages.settings.ai.featLabelsBody'](),
    icon: Tag,
  },
  {
    key: 'replyDrafts',
    title: m['pages.settings.ai.featRepliesTitle'](),
    body: m['pages.settings.ai.featRepliesBody'](),
    icon: PenLine,
  },
];

function FeatureToggles() {
  const { settings, save, isLoading } = useAiSettings();
  return (
    <div className={cn(surface, 'divide-y divide-hairline')}>
      {features().map(({ key, title, body, icon: Icon }) => (
        <div key={key} className="flex items-center gap-3 px-4 py-3">
          <IconTile>
            <Icon />
          </IconTile>
          <div className="min-w-0 flex-1 space-y-0.5">
            <Label htmlFor={`ai-${key}`} className="cursor-pointer text-sm font-medium">
              {title}
            </Label>
            <p className="text-muted-foreground text-[13px] leading-snug">{body}</p>
          </div>
          <Switch
            id={`ai-${key}`}
            disabled={isLoading}
            checked={settings[key]}
            onCheckedChange={(checked) => save({ [key]: checked }).catch(() => {})}
          />
        </div>
      ))}
    </div>
  );
}

/* -------------------------------------------------------------------------- */
/*                                 Auto labels                                */
/* -------------------------------------------------------------------------- */

const labelModes = () =>
  [
    {
      value: 'learned',
      title: m['pages.settings.ai.modeLearnedTitle'](),
      body: m['pages.settings.ai.modeLearnedBody'](),
    },
    {
      value: 'custom',
      title: m['pages.settings.ai.modeCustomTitle'](),
      body: m['pages.settings.ai.modeCustomBody'](),
    },
  ] as const;

// Client-only row identity so removing a row doesn't shift DOM/focus onto its neighbour.
type LabelRow = AiLabel & { rowId: string };

const toRows = (source: readonly AiLabel[]): LabelRow[] =>
  source.map(({ name, usecase }) => ({ name, usecase, rowId: crypto.randomUUID() }));
const fromRows = (rows: readonly AiLabel[]): AiLabel[] =>
  rows.map(({ name, usecase }) => ({ name, usecase }));
const cloneDefaults = () => toRows(defaultLabels);

function LabelListEditor() {
  const { settings, save, isSaving } = useAiSettings();
  const storedMode = settings.labels ? 'custom' : 'learned';
  const storedKey = JSON.stringify(settings.labels ?? null);

  const [mode, setMode] = useState<'learned' | 'custom'>(storedMode);
  const [labels, setLabels] = useState<LabelRow[]>(() =>
    settings.labels ? toRows(settings.labels) : cloneDefaults(),
  );

  const resetToStored = () => {
    setMode(storedMode);
    setLabels(settings.labels ? toRows(settings.labels) : cloneDefaults());
  };

  // Re-sync only when the stored list changes.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(resetToStored, [storedKey]);

  const isDirty =
    mode !== storedMode ||
    (mode === 'custom' &&
      JSON.stringify(fromRows(labels)) !==
        JSON.stringify(settings.labels ? fromRows(settings.labels) : null));

  const update = (rowId: string, patch: Partial<AiLabel>) =>
    setLabels((current) =>
      current.map((label) => (label.rowId === rowId ? { ...label, ...patch } : label)),
    );

  const onSave = async () => {
    if (mode === 'learned') {
      await save({ labels: undefined }).catch(() => {});
      toast.success(m['common.toasts.autoLabelsLearned']());
      return;
    }
    const cleaned = labels
      .map((label) => ({ name: label.name.trim(), usecase: label.usecase.trim() }))
      .filter((label) => label.name);
    const parsed = aiSettingsSchema.shape.labels.safeParse(cleaned);
    if (!parsed.success || !cleaned.length) {
      toast.error(
        cleaned.length
          ? (parsed.error?.issues[0]?.message ?? m['common.toasts.invalidLabelList']())
          : m['common.toasts.addAtLeastOneLabel'](),
      );
      return;
    }
    await save({ labels: parsed.data }).catch(() => {});
    toast.success(m['common.toasts.autoLabelListSaved']());
  };

  return (
    <>
      {!settings.autoLabels && (
        <div className={cn(surface, 'flex items-center justify-between gap-3 px-4 py-3')}>
          <p className="text-muted-foreground text-[13px] leading-snug">
            {m['pages.settings.ai.labelsOff']()}
          </p>
          <Button
            variant="outline"
            className={cn(subtleButton, 'shrink-0')}
            onClick={() => save({ autoLabels: true }).catch(() => {})}
          >
            {m['pages.settings.ai.turnOn']()}
          </Button>
        </div>
      )}

      <div className="space-y-3">
        <SectionHeader
          title={m['pages.settings.ai.labelSource']()}
          description={m['pages.settings.ai.labelSourceDesc']()}
        />
        <RadioGroup
          value={mode}
          onValueChange={(value) => setMode(value as 'learned' | 'custom')}
          className="grid gap-2 sm:grid-cols-2"
        >
          {labelModes().map((option) => (
            <label
              key={option.value}
              htmlFor={`ai-labels-${option.value}`}
              className={cn(
                surface,
                'flex cursor-pointer items-start gap-3 p-3.5 transition-colors',
                'hover:border-border-strong',
                'has-[[data-state=checked]]:border-mainBlue has-[[data-state=checked]]:bg-mainBlue/[0.04]',
              )}
            >
              <RadioGroupItem
                value={option.value}
                id={`ai-labels-${option.value}`}
                className="mt-0.5 border-border-strong text-mainBlue data-[state=checked]:border-mainBlue"
              />
              <span className="space-y-0.5">
                <span className="block text-sm font-medium">{option.title}</span>
                <span className="text-muted-foreground block text-[13px] leading-snug">
                  {option.body}
                </span>
              </span>
            </label>
          ))}
        </RadioGroup>
      </div>

      {mode === 'custom' && (
        <div className="space-y-3">
          <SectionHeader
            title={m['pages.settings.ai.labels']()}
            description={m['pages.settings.ai.labelsDesc']()}
            action={
              <span className="text-muted-foreground text-xs tabular-nums">
                {labels.length} / {MAX_AI_LABELS}
              </span>
            }
          />
          <div className={cn(surface, 'overflow-hidden')}>
            <div
              className={cn(
                'text-muted-foreground hidden grid-cols-[10rem_1fr_2rem] gap-2 border-b px-3 py-2 text-xs font-medium sm:grid',
                hairline,
              )}
            >
              <span>{m['pages.settings.ai.colName']()}</span>
              <span>{m['pages.settings.ai.colWhen']()}</span>
              <span className="sr-only">{m['pages.settings.ai.colActions']()}</span>
            </div>
            {labels.length === 0 ? (
              <p className="text-muted-foreground px-3 py-6 text-center text-[13px]">
                {m['pages.settings.ai.noLabels']()}
              </p>
            ) : (
              <div className="divide-y divide-hairline">
                {labels.map((label) => (
                  <div
                    key={label.rowId}
                    className="group grid grid-cols-[1fr_2rem] items-start gap-2 px-3 py-2 sm:grid-cols-[10rem_1fr_2rem]"
                  >
                    <Input
                      aria-label={m['pages.settings.ai.labelName']()}
                      placeholder={m['pages.settings.ai.labelPlaceholder']()}
                      className={cn(field, 'h-8 px-2.5')}
                      maxLength={60}
                      value={label.name}
                      onChange={(event) => update(label.rowId, { name: event.target.value })}
                    />
                    <Textarea
                      aria-label={m['pages.settings.ai.whenToApply']()}
                      placeholder={m['pages.settings.ai.whenPlaceholder']()}
                      className={cn(
                        field,
                        'col-start-1 row-start-2 min-h-8 resize-none px-2.5 py-1.5 sm:col-start-auto sm:row-start-auto',
                      )}
                      rows={1}
                      maxLength={300}
                      value={label.usecase}
                      onChange={(event) => update(label.rowId, { usecase: event.target.value })}
                    />
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label={m['pages.settings.ai.removeLabel']({
                        name: label.name || m['pages.settings.ai.labelFallback'](),
                      })}
                      className="text-iconLight dark:text-iconDark size-8 rounded-lg hover:text-danger-accent sm:opacity-60 sm:group-hover:opacity-100"
                      onClick={() =>
                        setLabels((current) => current.filter((row) => row.rowId !== label.rowId))
                      }
                    >
                      <Trash2 className="size-4" />
                    </Button>
                  </div>
                ))}
              </div>
            )}
            <div className={cn('flex items-center gap-2 border-t px-3 py-2', hairline)}>
              <Button
                variant="outline"
                className={subtleButton}
                disabled={labels.length >= MAX_AI_LABELS}
                onClick={() =>
                  setLabels((current) => [
                    ...current,
                    { name: '', usecase: '', rowId: crypto.randomUUID() },
                  ])
                }
              >
                <Plus className="size-3.5" /> {m['pages.settings.ai.addLabel']()}
              </Button>
              <Button
                variant="ghost"
                className="text-muted-foreground h-8 rounded-lg px-2.5 text-[13px] font-normal"
                onClick={() => setLabels(cloneDefaults())}
              >
                <RotateCcw className="size-3.5" /> {m['pages.settings.ai.resetDefaults']()}
              </Button>
            </div>
          </div>
        </div>
      )}

      <PaneFooter hint={isDirty ? m['pages.settings.ai.unsaved']() : undefined}>
        {isDirty && (
          <Button
            variant="ghost"
            className="h-8 rounded-lg px-3 text-[13px] font-normal"
            onClick={resetToStored}
            disabled={isSaving}
          >
            {m['pages.settings.ai.discard']()}
          </Button>
        )}
        <Button className={primaryButton} onClick={onSave} disabled={isSaving || !isDirty}>
          {isSaving ? m['pages.settings.ai.saving']() : m['pages.settings.ai.saveChanges']()}
        </Button>
      </PaneFooter>
    </>
  );
}
