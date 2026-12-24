import { DavError } from '@/lib/dav/client';
import { m } from '@/paraglide/messages';

/** Why a change was not saved, in words that say what to do. */
export function saveProblem(error: unknown): string {
  const code = error instanceof DavError ? error.code : 'failed';
  if (code === 'gone') return m['common.calendar.changedElsewhere']();
  if (code === 'offline') return m['common.calendar.offline']();
  if (code === 'auth') return m['common.calendar.refused']();
  return m['common.calendar.notSaved']();
}
