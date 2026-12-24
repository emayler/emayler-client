import type { ImageQuality } from '@/lib/image-compression';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Check, ChevronDown } from 'lucide-react';
import { m } from '@/paraglide/messages';

const qualities = ['low', 'medium', 'original'] as const;

/** "Image size: Medium", shown only while images are attached. */
export function ImageCompressionSettings({
  quality,
  onQualityChange,
}: {
  quality: ImageQuality;
  onQualityChange: (quality: ImageQuality) => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          className="text-muted-foreground hover:text-foreground inline-flex h-8 items-center gap-1 rounded-full text-sm"
        >
          {m['pages.createEmail.imageCompression.title']()}:{' '}
          {m[`pages.createEmail.imageCompression.${quality}.label`]()}
          <ChevronDown className="size-3.5" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="z-popover w-72">
        {qualities.map((value) => (
          <DropdownMenuItem key={value} onSelect={() => onQualityChange(value)}>
            <span className="min-w-0 flex-1">
              <span className="block font-medium">{m[`pages.createEmail.imageCompression.${value}.label`]()}</span>
              <span className="text-muted-foreground block text-sm">
                {m[`pages.createEmail.imageCompression.${value}.description`]()}
              </span>
            </span>
            {value === quality && <Check className="ml-2" />}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
