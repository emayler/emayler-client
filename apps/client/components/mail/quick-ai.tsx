import { useDeviceAI } from '@/lib/device-ai';
import { m } from '@/paraglide/messages';
import { Working } from './ai-working';
import { actionLabel } from '@/lib/ai-labels';
import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from 'react';
import { useAtomValue } from 'jotai';
import { ChevronDown, Sparkles, X, Check } from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  actions,
  defaultAction,
  threadActions,
  threadDefault,
  replyActions,
  replyDefault,
  writingActions,
  writingDefault,
  type Action,
} from '@/lib/ai-actions';
import { cleanSubjectLine, localAI, type Connection } from '@/lib/local-ai';
import { LocalAssistant, ThreadAssistant } from './local-assistant';

type Intent = { id: string; action: Action };
const Pending = createContext<{ current: Intent | null } | null>(null);

// Keep user intent out of URLs and persisted drafts so restoring a window never runs AI.
export function ReplyIntent({ children, active }: { children: ReactNode; active?: string | null }) {
  const enabled = useDeviceAI();
  const pending = useRef<Intent | null>(null);
  useEffect(() => {
    if (!enabled || pending.current?.id !== active) pending.current = null;
  }, [active, enabled]);
  return <Pending.Provider value={enabled ? pending : null}>{children}</Pending.Provider>;
}

export function ReplyLoading() {
  const pending = useContext(Pending);
  return (
    <div className="flex h-[140px] w-full items-center justify-center rounded-[22px] bg-muted text-sm">
      {pending?.current ? (
        <Working label={m['pages.assistant.preparingReply']()} />
      ) : (
        <span className="text-muted-foreground">{m['pages.assistant.openingReply']()}</span>
      )}
    </div>
  );
}

function Split({
  main,
  choices,
  run,
  busy,
  thread = false,
  trigger,
  expanded,
  disabled,
}: {
  main: Action;
  choices: Action[];
  run: (action: Action) => void;
  busy?: boolean;
  thread?: boolean;
  trigger?: React.Ref<HTMLButtonElement>;
  expanded?: boolean;
  disabled?: boolean;
}) {
  const style =
    'transition-colors duration-(--motion-duration-fast) inline-flex h-9 items-center justify-center gap-1.5 text-sm font-medium first:rounded-l-full first:pl-3 last:rounded-r-full last:pr-2.5 only:pr-3 hover:bg-accent disabled:opacity-60';
  return (
    <div
      className="bg-muted inline-flex shrink-0 items-center rounded-full"
      onClick={(e) => e.stopPropagation()}
    >
      <button
        ref={trigger}
        aria-expanded={expanded}
        type="button"
        className={style}
        disabled={disabled}
        aria-label={busy ? m['pages.assistant.discardPending']() : actionLabel(main)}
        title={
          busy
            ? m['pages.assistant.discardResult']()
            : main === 'ask'
              ? m['pages.assistant.reviewBeforeSharing']()
              : thread
                ? m['pages.assistant.threadHint']({ action: actionLabel(main) })
                : m['pages.assistant.draftHint']()
        }
        onClick={() => run(main)}
      >
        {busy ? (
          <>
            <Working
              label={
                main === 'reply' || main === 'brief'
                  ? m['pages.assistant.drafting']()
                  : m['pages.assistant.writing']()
              }
            />
            <X size={13} />
          </>
        ) : (
          <>
            <Sparkles size={14} />
            <span className={thread ? 'hidden whitespace-nowrap lg:inline' : '@max-[365px]/composer:hidden'}>
              {actionLabel(main)}
            </span>
          </>
        )}
      </button>
      {!busy && (
        <>
          <DropdownMenu modal={false}>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                className={style}
                disabled={disabled}
                aria-label={
                  thread ? m['pages.assistant.moreThreadActions']() : m['pages.assistant.moreActions']()
                }
              >
                <ChevronDown size={14} />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" sideOffset={6} className="z-popover min-w-40">
              {choices.map((a) => (
                <DropdownMenuItem key={a} onSelect={() => run(a)}>
                  {actionLabel(a)}
                  {main === a && <Check className="ml-auto opacity-60" />}
                </DropdownMenuItem>
              ))}
              {thread && (
                <p className="text-muted-foreground max-w-56 px-2 py-1.5 text-sm">
                  {m['pages.assistant.quickActionsNote']()}
                </p>
              )}
            </DropdownMenuContent>
          </DropdownMenu>
        </>
      )}
    </div>
  );
}

export function ThreadAI({
  context,
  children,
}: {
  context: () => string;
  children: (button: ReactNode) => ReactNode;
}) {
  const enabled = useDeviceAI();
  const main = defaultAction(useAtomValue(threadDefault), threadActions);
  const [selection, setSelection] = useState<Action | null>(null);
  const [collapsed, setCollapsed] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!enabled) setSelection(null);
  }, [enabled]);

  function select(action: Action) {
    if (action === selection) {
      setCollapsed((value) => !value);
      return;
    }
    setCollapsed(false);
    setSelection(action);
  }

  return (
    <>
      {children(
        enabled && (
          <Split
            thread
            main={main}
            choices={threadActions}
            run={select}
            trigger={trigger}
            expanded={selection === main && !collapsed}
          />
        ),
      )}
      {enabled && selection && (
        <ThreadAssistant
          key={selection}
          context={context}
          initialAction={selection}
          collapsed={collapsed}
          toggle={() => setCollapsed((value) => !value)}
          close={() => {
            setSelection(null);
            trigger.current?.focus({ preventScroll: true });
          }}
        />
      )}
    </>
  );
}

export function QuickReply({ id, open }: { id: string; open: () => void }) {
  const pending = useContext(Pending);
  const main = defaultAction(useAtomValue(replyDefault), replyActions);
  if (!pending) return null;
  return (
    <Split
      main={main}
      choices={replyActions}
      run={(action) => {
        pending.current = { id, action };
        open();
      }}
    />
  );
}

type Props = {
  guidance?: string;
  replyId?: string;
  hasDraft: boolean;
  disabled: boolean;
  context: (draftOnly?: boolean) => string;
  onApply: (text: string, subject: boolean) => boolean;
};
export function ComposerAI(props: Props) {
  return useDeviceAI() ? <EnabledComposerAI {...props} /> : null;
}

// A status lookup round-trips the credential store; reuse it for rapid
// successive quick actions. A stale id is rejected by Rust and clears this.
let statusCache: { at: number; value: Connection } | null = null;
async function cachedConnection(): Promise<Connection | null> {
  if (statusCache && Date.now() - statusCache.at < 20_000) return statusCache.value;
  const value = await localAI<Connection | null>({ action: 'status' });
  statusCache = value ? { at: Date.now(), value } : null;
  return value;
}

function EnabledComposerAI({ guidance, replyId, hasDraft, disabled, context, onApply }: Props) {
  const pending = useContext(Pending);
  const [sessionId] = useState(() => crypto.randomUUID());
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState<Action | null>(null);
  const [error, setError] = useState('');
  const current = useRef<symbol | null>(null);
  const reply = defaultAction(useAtomValue(replyDefault), replyActions);
  const writing = defaultAction(useAtomValue(writingDefault), writingActions);
  const main = hasDraft ? writing : replyId ? reply : 'write';
  const choices: Action[] = replyId
    ? ['reply', 'brief', 'polish', 'shorten', 'write', 'ask']
    : ['write', 'polish', 'shorten', 'subject', 'ask'];

  // Warm the on-device model while the composer is open, not on click.
  useEffect(() => {
    void localAI({ action: 'applePrewarm' }).catch(() => {});
  }, []);

  async function run(action: Action) {
    if (current.current || disabled) return;
    setError('');
    if (action === 'ask') {
      setOpen(true);
      return;
    }
    const draftOnly = action !== 'reply' && action !== 'brief';
    if (!hasDraft && draftOnly) {
      setOpen(true);
      return;
    }
    const included = context(draftOnly);
    if (!included.trim()) {
      if (draftOnly) setOpen(true);
      else setError(m['pages.assistant.originalUnavailable']());
      return;
    }
    const token = Symbol();
    current.current = token;
    setBusy(action);
    try {
      const connection = await cachedConnection();
      if (current.current !== token) return;
      if (!connection) {
        setOpen(true);
        return;
      }
      const result = await localAI<string>({
        action: 'ask',
        id: connection.id,
        sessionId,
        instruction:
          actions[action][1] +
          (guidance && action !== 'subject' ? '\nWriting style: ' + guidance : ''),
        context: included,
      });
      if (current.current !== token) return;
      const subject = action === 'subject';
      if (!onApply(subject ? cleanSubjectLine(result) : result.replace(/^subject:.*\n+/i, ''), subject)) {
        setError(m['pages.assistant.draftKept']());
      }
    } catch (e) {
      if (String(e).includes('connection changed')) statusCache = null;
      if (current.current === token) setError(String(e));
    } finally {
      if (current.current === token) {
        current.current = null;
        setBusy(null);
      }
    }
  }
  useEffect(() => {
    let mounted = true;
    queueMicrotask(() => {
      if (!mounted || !replyId || pending?.current?.id !== replyId) return;
      const { action } = pending.current;
      pending.current = null;
      if (hasDraft && action !== 'ask')
        setError(m['pages.assistant.draftRestored']());
      else void run(action);
    });
    return () => {
      mounted = false;
      current.current = null;
    };
    // Each composer is keyed by its target. Only a fresh click can start it.
  }, [pending, replyId]);
  return (
    <>
      <Split
        main={busy ?? main}
        choices={choices}
        disabled={disabled}
        busy={!!busy}
        run={(a) => {
          if (busy) {
            current.current = null;
            setBusy(null);
            void localAI({ action: 'cancel' }).catch(() => {});
          } else void run(a);
        }}
      />
      {error && (
        <div
          role="alert"
          className="absolute inset-x-0 bottom-full z-local mb-1 flex items-center justify-between gap-2 rounded-2xl bg-popover p-4 text-sm shadow-lg"
        >
          {error}
          <button type="button" aria-label={m['common.composer.dismiss']()} onClick={() => setError('')}>
            <X size={16} />
          </button>
        </div>
      )}
      <LocalAssistant
        guidance={guidance}
        controlled={{ open, setOpen }}
        mode={replyId ? 'reply' : 'draft'}
        context={context}
        onApply={onApply}
      />
    </>
  );
}
