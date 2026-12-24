import { invoke } from '@tauri-apps/api/core';
import { ChevronDown, Plus } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';

import type { SenderChoice } from '@/lib/sender';
import { m } from '@/paraglide/messages';

export function SenderPicker({ problem, canRetry, recipientDomain, aliases, value, disabled, refresh, pending, onPending, onSelect }: {
  recipientDomain?: string;
  aliases: SenderChoice[];
  problem: string | null;
  canRetry: boolean;
  value: string;
  disabled: boolean;
  refresh: () => Promise<unknown>;
  pending: boolean;
  onPending: (pending: boolean) => void;
  onSelect: (address: string) => void;
}) {
  const primary = aliases.find((item) => item.primary);
  const account = primary?.accountId;
  const [error, setError] = useState('');
  const request = useRef<string | null>(null);
  const busy = useRef(false);
  useEffect(() => {
    setError('');
    onPending(false);
    return () => {
      request.current = null;
      busy.current = false;
    };
  }, [account]);

  async function create() {
    if (busy.current || !account) return;
    busy.current = true;
    const requestId = request.current ?? crypto.randomUUID();
    request.current = requestId;
    onPending(true);
    setError('');
    try {
      const selected = await invoke<string>('create_alias', { account, requestId, recipientDomain: recipientDomain ?? null });
      if (request.current !== requestId) return;
      await refresh();
      if (request.current !== requestId) return;
      onSelect(selected);
      request.current = null;
      onPending(false);
    } catch (reason) {
      if (request.current === requestId) setError(String(reason));
    } finally {
      if (request.current === requestId || !request.current) busy.current = false;
    }
  }

  const selected = aliases.find((a) => a.email.toLowerCase() === value.toLowerCase());
  const missing = primary && value && !selected;
  if (!problem && !pending && !missing && !primary?.aliasProvider && aliases.length < 2) return null;
  return (
    <div className="shrink-0 space-y-1 pb-1 text-[15px]">
      <div className="flex items-center">
        <span className="text-muted-foreground w-16 shrink-0">{m['common.mailDisplay.from']()}</span>
        <Select
          disabled={disabled || pending || canRetry}
          value={selected?.email ?? value}
          onValueChange={(address) => address === 'create' ? void create() : onSelect(address)}
        >
          <SelectTrigger aria-label={m['common.composer.fromAddress']()} className="h-9 w-auto min-w-0 justify-start gap-1.5 border-0 bg-transparent p-0 text-[15px] font-medium shadow-none">
            <span className="truncate"><SelectValue placeholder={m['common.composer.chooseSender']()} /></span>
            <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
          </SelectTrigger>
          <SelectContent>
            {missing && <SelectItem disabled value={value}>{m['common.composer.senderUnavailable']({ email: value })}</SelectItem>}
            {aliases.map((alias) => {
              const expired = alias.expiresAt != null && alias.expiresAt <= Date.now();
              return (
                <SelectItem key={alias.email} value={alias.email} disabled={expired}>
                  {alias.email}
                  {expired
                    ? m['common.composer.senderExpired']()
                    : alias.primary
                      ? ''
                      : m['common.composer.senderAlias']()}
                </SelectItem>
              );
            })}
            {primary?.aliasProvider && account && (
              <SelectItem value="create">
                <span className="flex items-center gap-2">
                  <Plus size={15} /> {m['common.composer.createTemporaryAlias']()}
                </span>
              </SelectItem>
            )}
          </SelectContent>
        </Select>
      </div>
      {!pending && problem && (
        <div className="flex items-center gap-2 text-muted-foreground" role="alert">
          <span>{problem}</span>
          {canRetry && <button type="button" className="font-medium underline underline-offset-4" onClick={() => void refresh()}>{m['common.actions.retry']()}</button>}
        </div>
      )}
      {pending && (
        <div className="flex flex-wrap items-center gap-2 text-muted-foreground" role="status">
          {error ? (
            <>
              <span className="min-w-0 flex-1">{error}</span>
              <button type="button" className="font-medium underline underline-offset-4" onClick={() => void create()}>{m['common.actions.retry']()}</button>
              <button type="button" onClick={() => { request.current = null; setError(''); onPending(false); }}>{m['common.actions.cancel']()}</button>
            </>

          ) : (
            m['common.composer.creatingTemporaryAlias']()
          )}
        </div>
      )}
    </div>
  );
}
