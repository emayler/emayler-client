import { useQuery } from '@tanstack/react-query';
import { ChevronRight, File, FileArchive, FileImage, FileText, FileVideo, Folder as FolderIcon } from 'lucide-react';
import type { ReactNode } from 'react';
import { filesProblem } from './actions';
import { format } from '@/components/calendar/dates';
import { folderQuery, type Drive, type Entry, type Folder } from '@/lib/files';
import { formatFileSize } from '@/lib/utils';
import { m } from '@/paraglide/messages';

export type Place = { id: Folder; name: string }[];
export const placeOf = (place: Place): Folder => place.at(-1)?.id ?? null;

const ICONS: [RegExp, typeof File][] = [
  [/\.(png|jpe?g|gif|webp|heic|svg|tiff?)$/i, FileImage], [/\.(mov|mp4|m4v|webm|mkv)$/i, FileVideo],
  [/\.(zip|gz|tar|7z|rar|dmg)$/i, FileArchive], [/\.(pdf|docx?|txt|md|csv|xlsx?|pages|numbers|key|pptx?)$/i, FileText],
];

export function Crumbs({ drive, place, onGo }: { drive: Drive; place: Place; onGo: (place: Place) => void }) {
  const steps = [{ id: null, name: driveName(drive) }, ...place];
  return (
    <nav className="flex min-w-0 flex-1 items-center" aria-label={m['common.files.title']()}>
      {steps.map((step, i) => (
        <span key={step.id ?? 'top'} className="flex min-w-0 items-center last:shrink-0 last:max-w-[60%]">
          {i > 0 && <ChevronRight size={16} className="text-muted-foreground shrink-0 rtl:rotate-180" aria-hidden="true" />}
          <button type="button" className="hover:bg-surface-hover min-w-0 truncate rounded-full px-3 py-1.5 font-medium" aria-current={i === steps.length - 1 ? 'page' : undefined} onClick={() => onGo(place.slice(0, i))}>{step.name}</button>
        </span>
      ))}
    </nav>
  );
}

export const driveName = (drive: Drive) => (drive.kind === 'dryve' ? 'Dryve' : drive.name);

/** One folder's contents. The page and the pickers show the same rows. */
export function FolderList({ drive, place, find = '', only, hide, onFolder, onFile, chosen, tools }: {
  drive: Drive;
  place: Place;
  find?: string;
  /** Leaves files out, for choosing where something goes. */
  only?: 'folders';
  hide?: string;
  onFolder: (entry: Entry) => void;
  onFile?: (entry: Entry) => void;
  chosen?: string;
  tools?: (entry: Entry) => ReactNode;
}) {
  const { data, error, isPending } = useQuery(folderQuery(drive, placeOf(place), m['common.files.shared'](), find));
  if (error) return <p role="alert" className="cal-none px-4!">{filesProblem(error)}</p>;
  if (isPending) return <p className="cal-none px-4!">{m['common.actions.loading']()}</p>;
  const shown = data.filter((e) => e.id !== hide && (only !== 'folders' || (e.folder && e.mine)));
  if (shown.length === 0) return <p className="cal-none px-4!">{find ? m['pages.settings.ui.noResults']() : only ? m['common.files.noFolders']() : m['common.files.emptyFolder']()}</p>;
  return (
    <ul>
      {shown.map((e) => {
        const Icon = e.folder ? FolderIcon : (ICONS.find(([names]) => names.test(e.name))?.[1] ?? File);
        const day = e.at && format(new Date(e.at), { dateStyle: 'medium' });
        return (
          <li key={e.id} className="hover:bg-surface-hover data-chosen:bg-surface-active flex items-center rounded-2xl pr-2" data-chosen={chosen === e.id || undefined}>
            <button type="button" className="flex min-w-0 flex-1 items-center gap-3.5 rounded-2xl px-3 py-2.5 text-left" aria-pressed={chosen === undefined || e.folder ? undefined : chosen === e.id} onClick={() => (e.folder ? onFolder(e) : onFile?.(e))}>
              <span className="bg-muted flex size-10 shrink-0 items-center justify-center rounded-xl"><Icon size={19} strokeWidth={1.7} fill={e.folder ? 'currentColor' : 'none'} fillOpacity={0.16} aria-hidden="true" /></span>
              <span className="min-w-0 flex-1">
                <span className="block truncate font-semibold">{e.name}</span>
                {(day || !e.folder) && <span className="text-muted-foreground block truncate text-sm">{[!e.folder && formatFileSize(e.bytes), day].filter(Boolean).join(' · ')}</span>}
              </span>
            </button>
            {tools?.(e)}
          </li>
        );
      })}
    </ul>
  );
}
