import {
  BookDashedIcon,
  GitBranchPlus,
  MessageSquareIcon,
  RefreshCcwDotIcon,
  RotateCcwIcon,
  SendIcon,
} from 'lucide-react';
import {
  SummarizeMessage,
  SummarizeThread,
  ReSummarizeThread,
} from '@emayl/contract';
import { PaneFooter, SectionHeader, hairline, primaryButton, subtleButton, surface } from './ui';
import { AiChatPrompt, StyledEmailAssistantSystemPrompt } from '@/lib/prompts';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useTRPC } from '@/providers/query-provider';
import { EPrompts } from '@emayl/contract';
import { Skeleton } from '@/components/ui/skeleton';
import { Button } from '@/components/ui/button';
import { useForm } from 'react-hook-form';
import { useMemo, useState } from 'react';
import { Link } from 'react-router';
import { cn } from '@/lib/utils';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';
import { PROJECT_REPOSITORY_URL } from '@/config/site';

const isPromptValid = (prompt: string): boolean => {
  const trimmed = prompt.trim();
  return trimmed !== '' && trimmed.toLowerCase() !== 'undefined';
};

const initialValues: Record<EPrompts, string> = {
  [EPrompts.Chat]: '',
  [EPrompts.Compose]: '',
  [EPrompts.SummarizeThread]: '',
  [EPrompts.ReSummarizeThread]: '',
  [EPrompts.SummarizeMessage]: '',
};

const fallbackPrompts = {
  [EPrompts.Chat]: AiChatPrompt(),
  [EPrompts.Compose]: StyledEmailAssistantSystemPrompt(),
  [EPrompts.SummarizeThread]: SummarizeThread,
  [EPrompts.ReSummarizeThread]: ReSummarizeThread,
  [EPrompts.SummarizeMessage]: SummarizeMessage,
};

const PROMPTS: {
  key: EPrompts;
  label: () => string;
  icon: typeof SendIcon;
  description: () => string;
}[] = [
  {
    key: EPrompts.Chat,
    label: () => m['pages.settings.ai.promptChat'](),
    icon: MessageSquareIcon,
    description: () => m['pages.settings.ai.promptChatDesc'](),
  },
  {
    key: EPrompts.Compose,
    label: () => m['pages.settings.ai.promptCompose'](),
    icon: SendIcon,
    description: () => m['pages.settings.ai.promptComposeDesc'](),
  },
  {
    key: EPrompts.SummarizeThread,
    label: () => m['pages.settings.ai.promptSummarizeThread'](),
    icon: BookDashedIcon,
    description: () => m['pages.settings.ai.promptSummarizeThreadDesc'](),
  },
  {
    key: EPrompts.ReSummarizeThread,
    label: () => m['pages.settings.ai.promptReSummarize'](),
    icon: RefreshCcwDotIcon,
    description: () => m['pages.settings.ai.promptReSummarizeDesc'](),
  },
  {
    key: EPrompts.SummarizeMessage,
    label: () => m['pages.settings.ai.promptSummarizeMessage'](),
    icon: BookDashedIcon,
    description: () => m['pages.settings.ai.promptSummarizeMessageDesc'](),
  },
];

/** Editor for the per-connection AI system prompts. */
export function PromptsEditor() {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const { data: prompts } = useQuery(trpc.brain.getPrompts.queryOptions());
  const [active, setActive] = useState<EPrompts>(EPrompts.Chat);

  const { mutateAsync: updatePrompt, isPending: isSavingPrompt } = useMutation(
    trpc.brain.updatePrompt.mutationOptions({
      onSuccess: () => {
        toast.success(m['common.toasts.promptUpdated']());
        queryClient.invalidateQueries({ queryKey: trpc.brain.getPrompts.queryKey() });
      },
      onError: (error) => {
        toast.error(error.message ?? m['common.toasts.failedToUpdatePrompt']());
      },
    }),
  );

  const mappedValues = useMemo(() => {
    if (!prompts) return initialValues;
    return Object.fromEntries(
      Object.keys(initialValues).map((key) => [
        key,
        isPromptValid(prompts[key as EPrompts] ?? '')
          ? prompts[key as EPrompts]
          : fallbackPrompts[key as EPrompts],
      ]),
    ) as Record<EPrompts, string>;
  }, [prompts]);

  const { register, getValues, setValue, watch, resetField, formState } = useForm<
    Record<EPrompts, string>
  >({
    defaultValues: initialValues,
    values: mappedValues,
    // Saving one prompt refetches all of them; keep unsaved edits in the others.
    resetOptions: { keepDirtyValues: true },
  });

  const onSave = async () => {
    const content = getValues(active);
    const saved = await updatePrompt({ promptType: active, content }).then(
      () => true,
      () => false,
    );
    if (saved) resetField(active, { defaultValue: content });
  };

  const current = PROMPTS.find((prompt) => prompt.key === active)!;
  const value = watch(active) ?? '';
  const isDirty = !!formState.dirtyFields[active];
  const isDefault = value === fallbackPrompts[active];
  const isCustomized = (key: EPrompts) =>
    !!prompts && isPromptValid(prompts[key] ?? '') && prompts[key] !== fallbackPrompts[key];

  return (
    <>
      <SectionHeader
        title={m['pages.settings.ai.promptsTitle']()}
        description={m['pages.settings.ai.promptsDesc']()}
        action={
          <Link
            to={PROJECT_REPOSITORY_URL}
            target="_blank"
            className="text-muted-foreground hover:text-foreground inline-flex items-center gap-1 text-[13px] transition-colors"
          >
            <GitBranchPlus className="size-3.5" />
            {m['pages.settings.ai.contribute']()}
          </Link>
        }
      />

      <div role="tablist" aria-label={m['pages.settings.ai.promptTablist']()} className="flex flex-wrap gap-1.5">
        {PROMPTS.map(({ key, label, icon: Icon }) => {
          const selected = key === active;
          return (
            <button
              key={key}
              type="button"
              role="tab"
              aria-selected={selected}
              onClick={() => setActive(key)}
              className={cn(
                'inline-flex h-7 items-center gap-1.5 rounded-lg border px-2.5 text-[13px] transition-colors',
                'focus-visible:ring-1 focus-visible:ring-mainBlue/60 focus-visible:outline-none',
                selected
                  ? 'text-foreground border-border-strong bg-white dark:bg-surface-raised'
                  : cn(
                      'text-muted-foreground hover:text-foreground bg-transparent hover:bg-surface-hover',
                      hairline,
                    ),
              )}
            >
              <Icon className="size-3.5" />
              {label()}
              {(formState.dirtyFields[key] || isCustomized(key)) && (
                <span
                  aria-label={
                    formState.dirtyFields[key]
                      ? m['pages.settings.ai.promptUnsaved']()
                      : m['pages.settings.ai.promptCustomized']()
                  }
                  className={cn(
                    'size-1.5 rounded-full',
                    formState.dirtyFields[key] ? 'bg-warning' : 'bg-mainBlue',
                  )}
                />
              )}
            </button>
          );
        })}
      </div>

      <div role="tabpanel" className={cn(surface, 'overflow-hidden')}>
        <div
          className={cn('flex items-center justify-between gap-3 border-b px-3.5 py-2.5', hairline)}
        >
          <p className="text-muted-foreground text-[13px] leading-snug">{current.description()}</p>
          <span className="text-muted-foreground shrink-0 text-xs tabular-nums">
            {m['pages.settings.ai.chars']({ count: value.length.toLocaleString() })}
          </span>
        </div>
        {prompts ? (
          <textarea
            key={active}
            aria-label={m['pages.settings.ai.promptAria']({ name: current.label() })}
            spellCheck={false}
            className="text-foreground block min-h-[300px] w-full resize-y bg-white px-3.5 py-3 font-mono text-[12.5px] leading-relaxed focus:outline-none dark:bg-panelDark"
            {...register(active)}
          />
        ) : (
          <div className="space-y-2 bg-white p-3.5 dark:bg-panelDark">
            {[92, 80, 86, 64, 74, 40].map((width) => (
              <Skeleton key={width} className="h-3" style={{ width: `${width}%` }} />
            ))}
          </div>
        )}
      </div>

      <PaneFooter hint={isDirty ? m['pages.settings.ai.unsaved']() : undefined}>
        <Button
          variant="outline"
          className={subtleButton}
          disabled={isSavingPrompt || !prompts || isDefault}
          onClick={() => setValue(active, fallbackPrompts[active], { shouldDirty: true })}
        >
          <RotateCcwIcon className="size-3.5" />
          {m['pages.settings.ai.resetToDefault']()}
        </Button>
        {isDirty && (
          <Button
            variant="ghost"
            className="h-8 rounded-lg px-3 text-[13px] font-normal"
            disabled={isSavingPrompt}
            onClick={() => resetField(active)}
          >
            {m['pages.settings.ai.discard']()}
          </Button>
        )}
        <Button
          className={primaryButton}
          disabled={isSavingPrompt || !prompts || !isDirty}
          onClick={onSave}
        >
          {isSavingPrompt ? m['pages.settings.ai.saving']() : m['pages.settings.ai.savePrompt']()}
        </Button>
      </PaneFooter>
    </>
  );
}
