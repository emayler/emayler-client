// Filters, blocked senders and the vacation reply of an Emayler mailbox. They
// live on the server (src-tauri/src/mail_settings.rs), so webmail shows the same.
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { call, type Server } from '@/lib/dav/store';
import { m } from '@/paraglide/messages';

export interface Filter {
  id: string;
  name: string;
  conditions: Record<string, unknown>;
  action: string;
  action_params: Record<string, unknown>;
  enabled: boolean;
}
export type NewFilter = Omit<Filter, 'id' | 'enabled'>;
export interface Vacation {
  enabled: boolean;
  subject: string | null;
  body_text: string | null;
  start_date: string | null;
  end_date: string | null;
}

const ask = <T>(account: string, method: string, path: string, body?: unknown) => call<T>('mail_settings', { account, method, path, body: body ?? null });
export const filtersOf = (account: string) => ask<Filter[]>(account, 'GET', 'filters');
export const addFilter = (account: string, filter: NewFilter) => ask<Filter>(account, 'POST', 'filters', filter);
export const deleteFilter = (account: string, id: string) => ask<null>(account, 'DELETE', `filters/${id}`);
export const vacationOf = (account: string) => ask<Vacation | null>(account, 'GET', 'vacation');
export const saveVacation = (account: string, vacation: Vacation) => ask<Vacation>(account, 'PUT', 'vacation', vacation);

export const settingsKey = (account: string, what: 'filters' | 'vacation') => ['mail-settings', account, what];

/** The address a rule blocks, the way webmail writes such a rule; null for any other. */
export function blockedBy(f: Filter): string | null {
  const { from_address: from, ...rest } = f.conditions;
  return typeof from === 'string' && !Object.keys(rest).length && f.action.startsWith('move') && String(f.action_params.folder).toLowerCase() === 'trash' ? from : null;
}
export const blockRule = (address: string): NewFilter =>
  ({ name: `Block ${address}`, conditions: { from_address: address.toLowerCase() }, action: 'move', action_params: { folder: 'Trash' } });

export function settingsProblem(error: unknown): string {
  if (error === 'approve') return m['pages.settings.rules.approveNote']();
  if (error === 'offline') return m['common.calendar.offline']();
  return m['common.calendar.notSaved']();
}

/** The Emayler accounts here, and whether Emayler serves these settings to the app yet. */
export function useMailSettings() {
  // Refused outside the main window, so nothing here is offered there.
  const { data: servers } = useQuery({ queryKey: ['mail-settings', 'accounts'], queryFn: () => call<Server[]>('dav_servers'), retry: false, staleTime: 0 });
  const { data: offered } = useQuery({
    queryKey: ['mail-settings', 'offered'], queryFn: () => call<boolean>('emayler_offers', { scope: 'mail:settings' }), retry: 1,
    // Saved across restarts, so a "not yet" is asked again every time.
    staleTime: (q) => (q.state.data ? 60 * 60_000 : 0),
    enabled: !!servers?.some((s) => s.emayler),
  });
  return { accounts: servers?.filter((s) => s.emayler), offered };
}

/** Blocks a sender for one account. Null when it cannot be done from here. */
export function useBlockSender(account: string | undefined): ((address: string) => Promise<void>) | null {
  const queries = useQueryClient();
  const { accounts, offered } = useMailSettings();
  if (!account || !offered || !accounts?.some((a) => a.account === account)) return null;
  return async (address) => {
    const have = await queries.fetchQuery({ queryKey: settingsKey(account, 'filters'), queryFn: () => filtersOf(account) });
    if (have.some((f) => f.enabled && blockedBy(f)?.toLowerCase() === address.toLowerCase())) return;
    await addFilter(account, blockRule(address));
    await queries.invalidateQueries({ queryKey: settingsKey(account, 'filters') });
  };
}
