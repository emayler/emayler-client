import { AISummary } from './ai-summary';
import { m } from '@/paraglide/messages';
import { actions, connectAssistant, type Action } from '@/lib/ai-actions';
import { Working } from './ai-working';
import { actionLabel } from '@/lib/ai-labels';
import { useEffect, useRef, useState } from 'react';
import { Dialog } from 'radix-ui';
import { Sparkles, X, Copy, Check, ChevronDown, ArrowUp, RotateCw } from 'lucide-react';
import { Link } from 'react-router';
import { Button } from '@/components/ui/button';
import {
  cleanSubjectLine,
  localAI,
  providers,
  summaryExcerpts,
  type Connection,
} from '@/lib/local-ai';

type Props = {
  guidance?: string;
  controlled: { open: boolean; setOpen: (open: boolean) => void };
  context: () => string;
  mode: 'draft' | 'reply';
  onApply?: (text: string, subject: boolean) => boolean;
};
// Labels are localized; the prompt text sent to the model stays English.
const tasks: Record<Props['mode'], [Action, string][]> = {
  draft: [
    ['write', 'Draft an email based on these notes.'],
    ['polish', 'Rewrite the draft for clarity while keeping my tone.'],
    ['shorten', 'Make the draft more concise.'],
    ['subject', 'Write a subject line for this draft.'],
  ],
  reply: [
    ['reply', 'Write a concise reply to the original email. Follow my notes.'],
    ['polish', 'Polish only my draft. Preserve its tone.'],
    ['shorten', 'Shorten only my draft.'],
  ],
};
export function LocalAssistant(props: Props) {
  const { open, setOpen } = props.controlled;
  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      {open && <AssistantPanel {...props} close={() => setOpen(false)} />}
    </Dialog.Root>
  );
}

function useAssistant(context: () => string, initialAction: Action, guidance?: string) {
  const [sessionId] = useState(() => crypto.randomUUID());
  const [connection, setConnection] = useState<Connection | null>();
  const [included, setIncluded] = useState(context);
  const [instruction, setInstruction] = useState<string>(actions[initialAction][1]);
  const [subject, setSubject] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState('');
  const [error, setError] = useState('');
  const [copied, setCopied] = useState(false);
  const busyRef = useRef(false);
  // A click mounts one panel. Editing the prompt must never resubmit it.
  useEffect(
    () =>
      connectAssistant(
        initialAction,
        included,
        (provider) => {
          setConnection(provider);
          if (provider?.provider === 'apple')
            void localAI({ action: 'applePrewarm' }).catch(() => {});
        },
        ask,
        (message) => {
          setError(message);
        },
      ),
    [],
  );
  async function ask(provider: Connection) {
    if (busyRef.current || !instruction.trim()) return;
    busyRef.current = true;
    setError('');
    setBusy(true);
    setResult('');
    setCopied(false);
    try {
      const text = await localAI<string>({
        action: 'ask',
        sessionId,
        id: provider.id,
        instruction: instruction + (guidance && !subject ? '\nFor writing tasks, use this style: ' + guidance : ''),
        context: included,
      });
      setResult(subject ? cleanSubjectLine(text) : text);
    } catch (e) {
      setError(String(e));
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }
  async function copy() {
    try {
      await navigator.clipboard.writeText(result);
      setCopied(true);
    } catch {
      setError(m['pages.assistant.copyManually']());
    }
  }
  return {
    connection,
    included,
    setIncluded,
    instruction,
    setInstruction,
    subject,
    setSubject,
    busy,
    result,
    setResult,
    error,
    setError,
    copied,
    copy,
    ask,
  };
}

function AssistantPanel({ guidance, mode, context, onApply, close }: Props & { close: () => void }) {
  const {
    connection,
    included,
    setIncluded,
    instruction,
    setInstruction,
    subject,
    setSubject,
    busy,
    result,
    setResult,
    error,
    setError,
    copied,
    copy,
    ask,
  } = useAssistant(context, 'ask', guidance);
  function apply() {
    if (onApply?.(result, subject)) close();
    else setError(m['pages.assistant.draftChanged']());
  }
  return (
    <Dialog.Portal>
      <Dialog.Overlay className="fixed inset-0 z-dialog-overlay bg-black/35 backdrop-blur-sm" />
      <Dialog.Content
        onKeyDown={(e) => {
          if (e.key !== 'Escape') e.stopPropagation();
        }}
        className="fixed left-1/2 top-1/2 z-dialog flex max-h-[88dvh] w-[min(31rem,92vw)] -translate-x-1/2 -translate-y-1/2 flex-col gap-4 overflow-y-auto rounded-[22px] bg-popover p-6 text-[15px] text-popover-foreground shadow-2xl outline-none"
      >
        <header className="flex items-start justify-between gap-2">
          <div className="min-w-0">
            <Dialog.Title className="flex items-center gap-2 text-lg font-semibold">
              <Sparkles size={17} />
              {m['pages.assistant.actionAsk']()}
            </Dialog.Title>
            <Dialog.Description className="text-muted-foreground mt-1 break-words text-sm">
              {connection
                ? [providers[connection.provider].name, connection.email, connection.model]
                    .filter(Boolean)
                    .join(' · ')
                : connection === null
                  ? m['pages.assistant.connectInSettings']()
                  : error
                    ? m['pages.assistant.connectionUnavailable']()
                    : m['pages.assistant.checkingConnection']()}
            </Dialog.Description>
          </div>
          <Dialog.Close className="p-1" aria-label={m['pages.assistant.close']()}>
            <X size={18} />
          </Dialog.Close>
        </header>
        {connection === null && <p>{m['pages.assistant.saveDraftOpenSettings']()}</p>}
        {connection && (
          <>
            <div className="flex flex-wrap gap-2">
              {tasks[mode].map(([task, prompt]) => (
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  key={task}
                  disabled={busy}
                  onClick={() => {
                    setInstruction(prompt);
                    setSubject(task === 'subject');
                    setResult('');
                    setError('');
                  }}
                >
                  {actionLabel(task)}
                </Button>
              ))}
            </div>
            <textarea
              aria-label={m['pages.assistant.instructions']()}
              placeholder={m['pages.assistant.instructionsPlaceholder']()}
              rows={3}
              className="min-h-20 w-full resize-y rounded-xl bg-muted p-3 text-[15px]"
              value={instruction}
              disabled={busy}
              onChange={(e) => {
                setInstruction(e.target.value);
                if (!e.target.value.trim()) setSubject(false);
                setResult('');
              }}
            />
            <details>
              <summary className="cursor-pointer font-medium">
                {m['pages.assistant.includedTextCount']({
                  count: included.length.toLocaleString(),
                })}
              </summary>
              <textarea
                aria-label={m['pages.assistant.includedText']()}
                value={included}
                onChange={(e) => {
                  setIncluded(e.target.value);
                  setResult('');
                }}
                disabled={busy}
                rows={5}
                className="mt-2 w-full resize-y rounded-xl bg-muted p-3"
              />
              <button
                type="button"
                className="mt-1 font-medium underline underline-offset-4"
                disabled={busy}
                onClick={() => {
                  setIncluded('');
                  setResult('');
                }}
              >
                {m['pages.assistant.removeAllText']()}
              </button>
            </details>
            <p className="text-muted-foreground leading-relaxed">
              {connection.provider === 'apple'
                ? m['pages.assistant.applePrivacy']()
                : m['pages.assistant.cloudPrivacy']({ provider: providers[connection.provider].name })}
            </p>
            <div className="flex justify-end">
              <Button
                type="button"
                size="sm"
                disabled={busy || !instruction.trim()}
                onClick={() => void ask(connection)}
              >
                {busy ? (
                  <Working label={m['pages.assistant.working']()} />
                ) : result ? (
                  m['pages.assistant.tryAgain']()
                ) : (
                  m['pages.assistant.askProvider']({ provider: providers[connection.provider].name })
                )}
              </Button>
            </div>
            {result && (
              <div className="space-y-3">
                <p
                  role="status"
                  className="select-text whitespace-pre-wrap break-words leading-relaxed"
                >
                  {result}
                </p>
                <div className="flex flex-wrap justify-end gap-2">
                  <Button type="button" size="sm" variant="secondary" onClick={copy}>
                    {copied ? <Check /> : <Copy />}
                    {copied ? m['pages.assistant.copied']() : m['pages.assistant.copy']()}
                  </Button>
                  {onApply && (
                    <Button type="button" size="sm" onClick={apply}>
                      {subject ? m['pages.assistant.useSubject']() : m['pages.assistant.useAsDraft']()}
                    </Button>
                  )}
                </div>
              </div>
            )}
          </>
        )}
        {error && (
          <p role="alert" className="text-destructive">
            {error}
          </p>
        )}
      </Dialog.Content>
    </Dialog.Portal>
  );
}

const tool =
  'inline-flex h-8 min-w-8 shrink-0 items-center justify-center gap-1.5 rounded-full px-2 text-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-50';

export function ThreadAssistant({
  context,
  initialAction,
  collapsed,
  toggle,
  close,
}: {
  context: () => string;
  initialAction: Action;
  collapsed: boolean;
  toggle: () => void;
  close: () => void;
}) {
  const {
    connection,
    included,
    setIncluded,
    instruction,
    setInstruction,
    busy,
    result,
    error,
    copied,
    copy,
    ask,
  } = useAssistant(context, initialAction);
  const [editing, setEditing] = useState(initialAction === 'ask');
  const [question, setQuestion] = useState('');
  const [previousText, setPreviousText] = useState(included);
  const excerpts = error && !editing && !question && initialAction === 'summarize' &&
    connection?.provider === 'apple' && /unavailable|couldn.t complete|too long|timed out|returned no text/i.test(error)
    ? summaryExcerpts(included) : [];
  const label = actionLabel(initialAction);
  const submit = () => {
    if (!connection || !instruction.trim() || busy) return;
    setQuestion(instruction);
    setEditing(false);
    void ask(connection);
  };

  return (
    <section
      aria-label={m['pages.assistant.threadAssistant']()}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.key === 'Escape' && !event.nativeEvent.isComposing) {
          event.preventDefault();
          close();
        }
      }}
      className="animate-in fade-in mx-[clamp(20px,5vw,75px)] mb-2 flex max-h-[40%] min-h-0 max-w-[720px] shrink-0 flex-col rounded-2xl bg-muted px-4 py-2 text-[15px]"
    >
      <div className="flex shrink-0 items-center gap-1">
        <button
          type="button"
          aria-expanded={!collapsed}
          onClick={toggle}
          className="flex h-7 min-w-0 flex-1 items-center gap-2 rounded-md text-left font-semibold"
        >
          <Sparkles className="size-4 shrink-0" />
          <span className="truncate">{editing || question ? m['pages.assistant.actionAsk']() : label}</span>
          {busy && <Working label={m['pages.assistant.working']()} />}
          <ChevronDown
            className={`size-4 shrink-0 transition-transform ${collapsed ? '-rotate-90' : ''}`}
          />
        </button>
        {!collapsed && connection && !busy && !editing && (
          <>
            {result && (
              <button
                type="button"
                className={tool}
                onClick={copy}
                aria-label={copied ? m['pages.assistant.copied']() : m['pages.assistant.copyAnswer']()}
                title={copied ? m['pages.assistant.copied']() : m['pages.assistant.copyAnswer']()}
              >
                {copied ? <Check size={15} /> : <Copy size={15} />}
              </button>
            )}
            <button
              type="button"
              className={tool}
              disabled={!included.trim() && !question}
              onClick={() => void ask(connection)}
              aria-label={m['pages.assistant.tryAgain']()}
              title={m['pages.assistant.tryAgain']()}
            >
              <RotateCw size={15} />
            </button>
            <button
              type="button"
              className={tool}
              onClick={() => {
                setPreviousText(included);
                setInstruction('');
                setEditing(true);
              }}
            >
              {m['pages.assistant.actionAsk']()}
            </button>
          </>
        )}
        {!collapsed && editing && result && (
          <button
            type="button"
            className={tool}
            onClick={() => {
              setInstruction(question || actions[initialAction][1]);
              setIncluded(previousText);
              setEditing(false);
            }}
          >
            {m['pages.assistant.backToAnswer']()}
          </button>
        )}
        <button type="button" className={tool} onClick={close} aria-label={m['pages.assistant.close']()}>
          <X size={16} />
        </button>
      </div>
      {!collapsed && (
        <div
          key={editing ? 'edit' : 'answer'}
          className="min-h-0 overflow-y-auto overscroll-contain leading-relaxed"
        >
          {connection === undefined && !error && <p role="status">{m['pages.assistant.checkingConnection']()}</p>}
          {connection === null && (
            <Link className="font-medium underline underline-offset-4" to="/settings/ai">
              {m['pages.assistant.connectProviderLink']()}
            </Link>
          )}
          {excerpts.length > 0 ? (
            <div role="status" className="space-y-1 py-1">
              <p className="text-muted-foreground">{m['pages.assistant.appleCouldntSummarize']()}</p>
              {excerpts.map((excerpt, index) => <p key={index} className="break-words">{excerpt}</p>)}
            </div>
          ) : error && (
            <p role="alert" className="break-words text-destructive">
              {error}
            </p>
          )}
          {editing && connection && (
            <div className="space-y-1 py-1">
              <div className="flex items-end gap-2 rounded-2xl bg-background p-1.5 pl-2.5">
                <textarea
                  autoFocus
                  aria-label={m['pages.assistant.askAboutThread']()}
                  placeholder={m['pages.assistant.askAboutThreadPlaceholder']()}
                  rows={2}
                  className="min-w-0 flex-1 resize-none bg-transparent px-1 outline-none"
                  value={instruction}
                  onChange={(event) => setInstruction(event.target.value)}
                  onKeyDown={(event) => {
                    if (
                      event.key === 'Enter' &&
                      !event.shiftKey &&
                      !event.nativeEvent.isComposing
                    ) {
                      event.preventDefault();
                      submit();
                    }
                  }}
                />
                <button
                  type="button"
                  aria-label={m['pages.assistant.actionAsk']()}
                  disabled={!instruction.trim() || busy}
                  onClick={submit}
                  className="bg-primary text-primary-foreground rounded-full p-2 disabled:opacity-40"
                >
                  <ArrowUp size={16} />
                </button>
              </div>
              <details className="text-muted-foreground">
                <summary className="cursor-pointer">
                  {connection.provider === 'apple'
                    ? m['pages.assistant.reviewOnDevice']({ count: included.length.toLocaleString() })
                    : m['pages.assistant.reviewShared']({
                        provider: providers[connection.provider].name,
                        count: included.length.toLocaleString(),
                      })}
                </summary>
                <textarea
                  aria-label={m['pages.assistant.includedText']()}
                  rows={4}
                  className="mt-1 w-full rounded-xl bg-background p-2.5 text-foreground"
                  value={included}
                  onChange={(event) => setIncluded(event.target.value)}
                />
                <button type="button" className={tool} onClick={() => setIncluded('')}>
                  {m['pages.assistant.removeAllText']()}
                </button>
              </details>
            </div>
          )}
          {!editing && question && (
            <p className="select-text break-words font-medium">{question}</p>
          )}
          {!editing && !busy && result && (
            !question && (initialAction === 'summarize' || initialAction === 'tasks') ? (
              <AISummary text={result} />
            ) : (
              <p role="status" className="select-text whitespace-pre-wrap break-words py-1">
                {result}
              </p>
            )
          )}
        </div>
      )}
    </section>
  );
}
