import { SpellCheck } from 'lucide-react';
import { reviewDecision } from '@/lib/smart-mail';
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { localAI, providers, type Connection } from '@/lib/local-ai';
import { m } from '@/paraglide/messages';

export type ReviewGate = () => boolean;
export type ReviewInput = {
  body: string;
  subject: string;
  recipients: string[];
  attachments: number;
};

export function Proofread({
  read,
  gate,
  automatic,
  onDevice,
  disabled,
}: {
  read: () => ReviewInput;
  gate: RefObject<ReviewGate | null>;
  automatic: boolean;
  onDevice: boolean;
  disabled: boolean;
}) {
  const [report, setReport] = useState('');
  const [busy, setBusy] = useState(false);
  const checked = useRef('');
  const current = useRef(0);
  const running = useRef(false);
  const latest = useRef(read);
  useEffect(
    () => () => {
      current.current++;
    },
    [],
  );
  async function check() {
    if (running.current || disabled) return;
    const draft = read();
    if (!draft.body.trim()) {
      setReport(m['common.composer.proofreadWriteFirst']());
      return;
    }
    const snapshot = JSON.stringify(draft);
    const token = ++current.current;
    checked.current = '';
    running.current = true;
    setBusy(true);
    setReport('');
    try {
      const provider = await localAI<Connection | null>({ action: 'status' });
      if (current.current !== token) return;
      if (!provider) throw new Error(m['common.composer.proofreadProviderMissing']());
      if ((provider.provider === 'apple') !== onDevice) {
        throw new Error(m['common.composer.proofreadProviderChanged']());
      }
      const result = await localAI<string>({
        action: 'ask',
        id: provider.id,
        sessionId: crypto.randomUUID(),
        instruction:
          'Proofread this outgoing email. In up to four short bullets, flag specific typos, unclear wording, tone issues, greeting names inconsistent with known recipients, and references to missing attachments. Suggest exact fixes. Do not invent problems or rewrite the email. If no issues, say “No issues found.”',
        context: snapshot,
      });
      if (current.current !== token) return;
      if (snapshot !== JSON.stringify(latest.current())) {
        setReport(m['common.composer.proofreadDraftChanged']());
        return;
      }
      checked.current = snapshot;
      setReport(providers[provider.provider].name + ' · ' + result);
    } catch (e) {
      if (current.current === token) {
        checked.current = snapshot;
        setReport(m['common.composer.reviewUnavailable']({ error: String(e) }));
      }
    } finally {
      if (current.current === token) {
        running.current = false;
        setBusy(false);
      }
    }
  }
  useLayoutEffect(() => {
    latest.current = read;
    gate.current = () => {
      const decision = reviewDecision(automatic, running.current, read(), checked.current);
      if (decision === 'wait') return false;
      if (decision === 'send') return true;
      void check();
      return false;
    };
    return () => {
      gate.current = null;
    };
  });
  return (
    <>
      <button
        className="text-muted-foreground hover:bg-accent hover:text-foreground inline-flex size-9 shrink-0 items-center justify-center rounded-full transition-colors disabled:opacity-40"
        aria-label={m['common.composer.proofread']()}
        title={m['common.composer.proofreadTitle']()}
        type="button"
        disabled={busy || disabled}
        onClick={() => void check()}
      >
        <SpellCheck className="size-[18px]" />
      </button>
      {(report || busy) && (
        <div className="absolute inset-x-0 bottom-full z-local max-h-40 overflow-y-auto rounded-2xl bg-popover p-4 text-sm text-popover-foreground shadow-lg">
          <p className="whitespace-pre-wrap break-words" role="status">
            {busy ? m['common.composer.checkingDraft']() : report}
          </p>
          <div className="mt-2 flex items-center justify-between gap-2">
            {automatic && (
              <span className="text-muted-foreground">{m['common.composer.pressSendAgain']()}</span>
            )}
            <button
              type="button"
              className="ml-auto h-8 rounded-full bg-muted px-3 font-medium hover:bg-accent"
              onClick={() => {
                if (busy) {
                  current.current++;
                  running.current = false;
                  setBusy(false);
                  checked.current = JSON.stringify(read());
                }
                setReport('');
              }}
            >
              {busy ? m['common.composer.skipReview']() : m['common.composer.dismiss']()}
            </button>
          </div>
        </div>
      )}
    </>
  );
}
