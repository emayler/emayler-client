import type { QueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';
import { format } from '@/components/calendar/dates';
import { FilesError, linkTo, refreshDrive, saveEntry, uploadFile, type Drive, type Entry, type Folder } from '@/lib/files';
import { m } from '@/paraglide/messages';

/** What went wrong, in words someone can act on. */
export function filesProblem(error: unknown): string {
  switch (error instanceof FilesError ? error.code : '') {
    case 'offline': return m['common.files.offline']();
    case 'auth': return m['common.files.refused']();
    case 'approve': return m['common.files.approveNote']();
    case 'storage_full': return m['common.files.full']();
    case 'folder_name_taken': case 'name_taken': return m['common.files.nameTaken']();
    case 'bad_name': return m['common.files.badName']();
    case 'file_blocked': return m['common.files.blocked']();
    case 'file_empty': return m['common.files.emptyFile']();
    case 'links_not_available': return m['common.files.noLinks']();
    case 'not_found': return m['common.files.notFound']();
    case 'too_large': return m['common.files.tooLarge']();
    case 'disk': return m['common.files.disk']();
    default: return m['common.files.failed']();
  }
}

/** Runs something, and says so when it fails. */
export async function attempt(run: () => Promise<unknown>): Promise<boolean> {
  try {
    await run();
    return true;
  } catch (error) {
    toast.error(filesProblem(error));
    return false;
  }
}

/** Uploads a file with its progress in a toast. Null when it was stopped or failed. */
export async function upload(queries: QueryClient, drive: Drive, folder: Folder, file: File): Promise<string | null> {
  const stop = new AbortController();
  const id = `upload-${crypto.randomUUID()}`;
  const show = (loaded: number) => {
    if (stop.signal.aborted) return;
    toast.loading(m['common.files.uploading']({ name: file.name }), {
      id, description: file.size ? `${Math.floor((loaded / file.size) * 100)}%` : undefined,
      action: { label: m['common.actions.cancel'](), onClick: () => stop.abort() },
    });
  };
  show(0);
  try {
    const made = await uploadFile(drive, folder, file, show, stop.signal);
    toast.success(m['common.files.uploaded']({ name: file.name }), { id, description: undefined, action: undefined });
    return made;
  } catch (error) {
    if (stop.signal.aborted) toast.dismiss(id);
    else toast.error(filesProblem(error), { id, description: file.name, action: undefined });
    return null;
  } finally {
    void refreshDrive(queries, drive);
  }
}

export async function download(drive: Drive, entry: Entry): Promise<void> {
  const id = `download-${crypto.randomUUID()}`;
  const show = (loaded: number) => toast.loading(m['common.files.downloading']({ name: entry.name }), {
    id, description: entry.bytes && loaded ? `${Math.min(99, Math.floor((loaded / entry.bytes) * 100))}%` : undefined,
  });
  show(0);
  try {
    const name = await saveEntry(drive, entry, show);
    toast.success(m['common.files.saved']({ name }), { id, description: undefined });
  } catch (error) {
    toast.error(filesProblem(error), { id, description: entry.name });
  }
}

export async function copyLink(drive: Drive, entry: Entry): Promise<void> {
  await attempt(async () => {
    const { url, expires_at } = await linkTo(drive, entry.id);
    await navigator.clipboard.writeText(url);
    toast.success(m['common.files.linkCopied'](), { description: linkUntil(expires_at) });
  });
}
export const linkUntil = (at: string) => m['common.files.linkUntil']({ date: format(new Date(at), { dateStyle: 'long' }) });
