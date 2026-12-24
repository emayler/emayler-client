import { useAtom, useAtomValue } from 'jotai';
import { useActiveConnection } from './use-connections';
import { appleSelected, useDeviceAI } from '@/lib/device-ai';
import {
  featureMode,
  type ProfileScope,
  preferences,
  profiles,
  type Feature,
  type Mode,
} from '@/lib/smart-mail';

export function useSmartMail(editing?: ProfileScope) {
  const enabled = useDeviceAI();
  const apple = useAtomValue(appleSelected);
  const scope = editing ?? (apple === null ? null : apple ? 'apple' : 'cloud');
  const { data: connection } = useActiveConnection();
  const account = connection?.id ?? '';
  const [all, save] = useAtom(preferences);
  const style = useAtomValue(profiles)[account] ?? '';
  const get = (key: Feature): Mode =>
    enabled && account && scope ? featureMode(all, account, scope, key) : 'off';
  function set(key: Feature, value: Mode) {
    if (!account || !scope) return;
    const id = scope + ':' + account;
    save((prev) => ({ ...prev, [id]: { ...prev[id], [key]: value } }));
  }
  return {
    get,
    set,
    account,
    scope,
    email: connection?.email ?? '',
    style: get('style') === 'off' ? '' : style,
  };
}
