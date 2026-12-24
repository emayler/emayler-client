import { Tooltip, TooltipContent, TooltipTrigger } from '../ui/tooltip';
import { useSearchValue } from '@/hooks/use-search-value';
import type { MouseEvent } from 'react';
import type { Label } from '@/types';
import { labelDot } from '@/lib/label-color';
import { cn } from '@/lib/utils';

const LabelName = ({ label }: { label: Label }) => (
  <>
    <span
      aria-hidden="true"
      className="size-2 shrink-0 rounded-full"
      style={{ backgroundColor: labelDot(label.color) }}
    />
    <span className="truncate">{label.name}</span>
  </>
);

export const RenderLabels = ({ count = 1, labels }: { count?: number; labels: Label[] }) => {
  const [searchValue, setSearchValue] = useSearchValue();
  const handleFilterByLabel = (label: Label) => (event: MouseEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    const existingValue = searchValue.value;
    if (existingValue.includes(`label:${label.name}`)) {
      setSearchValue({
        value: existingValue.replace(`label:${label.name}`, ''),
        highlight: '',
        folder: '',
      });
      return;
    }
    const newValue = existingValue ? `${existingValue} label:${label.name}` : `label:${label.name}`;
    setSearchValue({
      value: newValue,
      highlight: '',
      folder: '',
    });
  };

  if (!labels.length) return null;

  const visibleLabels = labels.slice(0, count);
  const hiddenLabels = labels.slice(count);

  return (
    <div className="flex gap-3">
      {visibleLabels.map((label) => (
        <button
          key={label.id}
          aria-label={label.name}
          onClick={handleFilterByLabel(label)}
          className={cn(
            'inline-flex min-h-6 max-w-32 items-center gap-1.5 text-sm text-muted-foreground hover:text-foreground',
            searchValue.value.includes(`label:${label.name}`) && 'text-foreground',
          )}
          aria-pressed={searchValue.value.includes(`label:${label.name}`)}
        >
          <LabelName label={label} />
        </button>
      ))}
      {hiddenLabels.length > 0 && (
        <Tooltip>
          <TooltipTrigger asChild>
            <button className="inline-flex min-h-6 items-center text-sm text-muted-foreground">
              +{hiddenLabels.length}
            </button>
          </TooltipTrigger>
          <TooltipContent className="flex gap-3" side="top" align="end">
            {hiddenLabels.map((label) => (
              <button
                key={label.id}
                aria-label={label.name}
                onClick={handleFilterByLabel(label)}
                className={cn(
                  'inline-flex min-h-6 max-w-32 items-center gap-1.5 text-sm text-muted-foreground hover:text-foreground',
                  searchValue.value.includes(`label:${label.name}`) && 'text-foreground',
                )}
              >
                <LabelName label={label} />
              </button>
            ))}
          </TooltipContent>
        </Tooltip>
      )}
    </div>
  );
};
