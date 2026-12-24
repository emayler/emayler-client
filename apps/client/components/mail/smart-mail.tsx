import { MailRowContent } from './mail-row-content';
import { useMailTimezone, zonedWallClockToDate } from '@/lib/timezones';
import { AISummary } from './ai-summary';
import { formatListDate, formatLongDay } from '@/lib/utils';
import { useEffect, useMemo, useState, useRef } from 'react';
import { useAtomValue, useSetAtom } from 'jotai';
import { useQueryStates, parseAsString } from 'nuqs';
import { useQueryClient } from '@tanstack/react-query';
import {
  Sparkles,
  ArrowLeft,
  ChevronDown,
  Check,
  Sunrise,
  Inbox,
  Send,
  BellRing,
  ListMinus,
  PenLine,
  RefreshCw,
} from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { toast } from 'sonner';
import { m as messages } from '@/paraglide/messages';
import { getLocale } from '@/paraglide/runtime';
import { useTRPCClient, useTRPC } from '@/providers/query-provider';
import { useSmartMail } from '@/hooks/use-smart-mail';
import { useEmailAliases } from '@/hooks/use-email-aliases';
import { localAI, draftFields, type Connection } from '@/lib/local-ai';
import {
  profiles,
  category,
  day,
  deadline,
  commitment,
  followDraft,
  learnStyle,
  newsletters,
  ownText,
  reminderDate,
  type Feature,
  type Sample,
} from '@/lib/smart-mail';
import { composing, useOpenComposer } from '@/lib/compose-dock';
import { createPortal } from 'react-dom';

const tabs = {
  briefing: () => messages['common.smart.briefing'](),
  inbox: () => messages['common.smart.inbox'](),
  follow: () => messages['common.smart.follow'](),
  promises: () => messages['common.smart.promises'](),
  lists: () => messages['common.smart.lists'](),
  style: () => messages['common.smart.style'](),
};
type Tab = keyof typeof tabs;
const inDays = (n: number) =>
  new Intl.NumberFormat(getLocale(), { style: 'unit', unit: 'day', unitDisplay: 'long' }).format(n);
const views: [() => string, Tab[]][] = [
  [() => messages['common.smart.read'](), ['briefing', 'inbox']],
  [() => messages['common.smart.organize'](), ['follow', 'promises', 'lists']],
  [() => messages['common.smart.write'](), ['style']],
];
/** The groups a message can fall in, in words. */
const bucketName: Record<string, () => string> = {
  'Needs reply': () => messages['common.smart.needsReply'](),
  'Waiting on': () => messages['common.smart.waitingOn'](),
  FYI: () => messages['common.smart.fyi'](),
  Receipts: () => messages['common.smart.receipts'](),
};
const icons = {
  briefing: Sunrise,
  inbox: Inbox,
  follow: Send,
  promises: BellRing,
  lists: ListMinus,
  style: PenLine,
};
const order = views.flatMap(([, keys]) => keys);
const button =
  'inline-flex min-h-8 shrink-0 items-center justify-center gap-1 rounded-full bg-muted px-3.5 text-sm font-medium hover:bg-accent focus-visible:ring-2 disabled:opacity-50';
const primary = button + ' !bg-primary !text-primary-foreground';
const muted = 'text-sm leading-relaxed text-muted-foreground';
const field = 'min-w-0 rounded-lg bg-muted px-3 py-2 text-sm';
const escape = (s: string) =>
  s
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('\n', '<br>');

type RowMail = Pick<Sample, 'id' | 'from' | 'subject'> & Partial<Sample>;
export function SmartRow({
  m,
  outgoing,
  detail,
  open,
  selected,
  marker,
}: {
  m: RowMail;
  outgoing?: boolean;
  detail?: string;
  open: (id: string) => void;
  selected?: boolean;
  marker?: React.ReactNode;
}) {
  useMailTimezone();
  const address = outgoing ? m.to || '' : m.from;
  const name =
    (outgoing ? m.recipient : m.name)?.trim() ||
    address ||
    (outgoing ? 'Recipient' : 'Unknown sender');
  const sender = outgoing ? 'To ' + name : name;
  return (
    <div data-mail-row="" className="flex min-h-[var(--row-height)] min-w-0 flex-1 items-center">
      <button
        type="button"
        aria-current={marker ? undefined : selected || undefined}
        aria-pressed={marker && selected !== undefined ? selected : undefined}
        data-thread-id={m.id}
        title={sender + ' · ' + (m.subject || messages['common.composer.noSubject']())}
        className="min-w-0 flex-1 rounded-xl py-2 text-left transition-colors hover:bg-surface-hover focus-visible:ring-2 focus-visible:ring-inset aria-[current=true]:bg-selected-row aria-pressed:bg-selected-row"
        onClick={() => open(m.id)}
      >
        <MailRowContent
          email={address}
          name={name}
          sender={sender}
          unread={!!m.unread && !outgoing}
          subject={m.subject || messages['common.composer.noSubject']()}
          time={m.time}
          date={m.time ? formatListDate(m.time) : null}
          preview={detail}
          marker={marker}
        />
      </button>
    </div>
  );
}

function BriefGroup({
  items,
  label,
  render,
}: {
  items: Sample[];
  label: string;
  render: (m: Sample) => React.ReactNode;
}) {
  const [expanded, setExpanded] = useState(false);
  if (!items.length) return null;
  return (
    <section className="mt-3">
      <div className="flex min-h-8 items-center justify-between px-3">
        <h3 className="font-semibold">
          {label} <span className="ml-1 font-normal text-muted-foreground">{items.length}</span>
        </h3>
        {items.length > 3 && (
          <button
            type="button"
            aria-expanded={expanded}
            className="rounded-md px-2 py-1 text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:ring-2"
            onClick={() => setExpanded(!expanded)}
          >
            {expanded ? messages['common.smart.showLess']() : messages['common.smart.showAll']()}
          </button>
        )}
      </div>
      {(expanded ? items : items.slice(0, 3)).map(render)}
    </section>
  );
}

type MailProps = { children: React.ReactNode; menuSlot: HTMLElement | null };
export function SmartMail({ children, menuSlot }: MailProps) {
  const smart = useSmartMail();
  const available = order.filter((k) => smart.get(k) !== 'off');
  if (!available.length) return <div className="h-full min-h-0">{children}</div>;
  return (
    <Workspace
      key={smart.account}
      menuSlot={menuSlot}
      {...smart}
      available={available}
    >
      {children}
    </Workspace>
  );
}

function Workspace({
  menuSlot,
  children,
  available,
  account,
  email,
  get,
  style,
}: ReturnType<typeof useSmartMail> & MailProps & { available: Tab[] }) {
  const tz = useMailTimezone();
  const { data: aliases } = useEmailAliases();
  const auto = available.filter((k) => get(k) === 'auto' && k !== 'style');
  const [tab, choose] = useState<Tab | null>(null);
  const active = tab && available.includes(tab) ? tab : null;
  const [rows, setRows] = useState<Sample[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [refresh, reload] = useState(0);
  const [current, open] = useQueryStates({
    threadId: parseAsString,
    draftId: parseAsString,
    activeReplyId: parseAsString,
    mode: parseAsString,
  });
  const need = auto.length > 0 || !!active;
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!need) {
      setRows([]);
      setError('');
      setLoading(false);
      return;
    }
    let current = true;
    async function load() {
      setLoading(true);
      setError('');
      try {
        const data = await localAI<Sample[]>({ action: 'recentMail', account });
        if (current) {
          setRows(data.sort((a, b) => Date.parse(b.time) - Date.parse(a.time)));
          setNow(Date.now());
        }
      } catch (e) {
        if (current) {
          setRows([]);
          setError(String(e));
        }
      } finally {
        if (current) setLoading(false);
      }
    }
    void load();
    const timer = auto.length
      ? setInterval(() => {
          if (!document.hidden) void load();
        }, 300000)
      : undefined;
    return () => {
      current = false;
      clearInterval(timer);
    };
  }, [need, account, refresh, auto.length]);
  const mine = useMemo(
    () => new Set([email, ...(aliases ?? []).map((a) => a.email)].map((s) => s.toLowerCase())),
    [email, aliases],
  );
  const sent = (m: Sample) => mine.has(m.from.toLowerCase());
  const requested = (key: Tab) => active === key || auto.includes(key);
  const groupMail = requested('inbox') || requested('follow') || requested('briefing');
  const groups = useMemo(() => {
    const groups: Record<string, Sample[]> = {
      'Needs reply': [],
      'Waiting on': [],
      FYI: [],
      Receipts: [],
    };
    if (groupMail)
      for (const m of rows) groups[category(m, mine.has(m.from.toLowerCase()))].push(m);
    return groups;
  }, [rows, mine, groupMail]);
  const follow = groups['Waiting on'].filter(
    (m) => now - Date.parse(m.time) >= 3 * day && m.to && !mine.has(m.to.toLowerCase()),
  );
  const outgoing = rows.filter(sent);
  const promises = requested('promises') ? outgoing.filter((m) => commitment(m)) : [];
  const lists = requested('lists') ? newsletters(rows.filter((m) => !sent(m))) : [];
  const due = requested('briefing')
    ? rows.filter((m) => deadline(m.subject + ' ' + ownText(m.body)))
    : [];
  const important = rows.filter((m) => m.important && !sent(m));
  const counts: Partial<Record<Feature, number>> = {
    briefing: due.length + important.length,
    inbox: groups['Needs reply'].length,
    follow: follow.length,
    promises: promises.length,
    lists: lists.length,
  };
  const [bucket, setBucket] = useState('Needs reply');
  const openMail = (id: string) => {
    void open({ threadId: id, draftId: null, activeReplyId: null, mode: null });
  };
  const show = (m: Sample, detail?: string) => (
    <SmartRow
      key={m.id}
      m={m}
      outgoing={sent(m)}
      detail={detail}
      selected={current?.threadId === m.id}
      open={openMail}
    />
  );
  const highlights = Array.from(
    new Set([...important, ...due, ...groups['Needs reply'], ...follow, ...rows]),
  ).slice(0, 10);
  const heading = (items: Sample[], label: string) => (
    <BriefGroup
      items={items}
      label={label}
      render={(m) => show(m, deadline(m.subject + ' ' + ownText(m.body)))}
    />
  );
  const featured = new Set([...important, ...due].map((m) => m.id));
  const empty = <p className={muted + ' p-2'}>{messages['common.smart.noMatches']()}</p>;
  return (
    <div className="flex h-full min-h-0 flex-col">
      {menuSlot &&
        createPortal(
          <DropdownMenu modal={false}>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                aria-label={
                  active
                    ? messages['common.smartMail.viewsWithActive']({ view: tabs[active] })
                    : messages['common.smartMail.views']()
                }
                title={messages['common.smartMail.views']()}
                className={
                  'flex size-9 shrink-0 items-center justify-center rounded-full outline-none transition-colors hover:bg-surface-hover focus-visible:ring-2 focus-visible:ring-ring data-[state=open]:bg-surface-hover' +
                  (active ? ' text-[var(--mail-accent)]' : '')
                }
              >
                <Sparkles size={18} strokeWidth={1.8} />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent
              align="end"
              className="max-h-[var(--radix-dropdown-menu-content-available-height)] w-56 overflow-y-auto"
            >
              {views.map(([group, keys]) => {
                const visible = keys.filter((k) => available.includes(k));
                return (
                  visible.length > 0 && (
                    <div key={keys[0]}>
                      <DropdownMenuLabel className="text-muted-foreground font-normal">
                        {group()}
                      </DropdownMenuLabel>
                      {visible.map((k) => {
                        const Icon = icons[k];
                        return (
                          <DropdownMenuItem
                            key={k}
                                                        onSelect={() => choose(k)}
                          >
                            <Icon strokeWidth={1.8} />
                            {tabs[k]()}
                            <span className="ml-auto text-muted-foreground">
                              {active === k ? (
                                <Check size={15} />
                              ) : auto.includes(k) && !loading && !error ? (
                                counts[k]
                              ) : null}
                            </span>
                          </DropdownMenuItem>
                        );
                      })}
                    </div>
                  )
                );
              })}
            </DropdownMenuContent>
          </DropdownMenu>,
          menuSlot,
        )}
      {active && (
        <div className="flex h-10 shrink-0 items-center gap-1 px-4">
          <button
            type="button"
            aria-label={messages['common.smart.backToMail']()}
            title={messages['common.smart.backToMail']()}
            className="flex size-9 shrink-0 items-center justify-center rounded-full hover:bg-surface-hover focus-visible:ring-2"
            onClick={() => choose(null)}
          >
            <ArrowLeft size={18} strokeWidth={1.8} />
          </button>
          <h2 className="mr-auto text-[17px] font-semibold tracking-[-0.02em]">{tabs[active]()}</h2>
          <button
            type="button"
            className="text-muted-foreground flex size-9 items-center justify-center rounded-full hover:bg-surface-hover focus-visible:ring-2"
            aria-label={messages['common.actions.refresh']()}
            title={messages['common.actions.refresh']()}
            disabled={loading}
            onClick={() => reload((n) => n + 1)}
          >
            <RefreshCw size={16} strokeWidth={1.8} className={loading ? 'motion-safe:animate-spin' : ''} />
          </button>
        </div>
      )}
      {!active && <div className="pane-enter min-h-0 flex-1">{children}</div>}
      {active && (
        <section
          aria-label={tabs[active]()}
          className="pane-enter @container min-h-0 flex-1 overflow-y-auto px-2 pb-5 text-sm"
          key={active}
        >
          {loading && !rows.length && (
            <p role="status" className={muted}>
              {messages['common.smart.checking']()}
            </p>
          )}
          {error ? (
            <p role="alert">{error}</p>
          ) : loading && !rows.length ? null : active === 'briefing' ? (
            <>
              <div className="mx-1 mb-3 space-y-2 rounded-[18px] bg-muted p-3.5">
                <h2 className="text-base font-semibold">
                  {formatLongDay(now, tz)}
                </h2>
                <p className={muted}>
                  {messages['common.smart.last24h']()}: {rows.filter((m) => !sent(m) && now - Date.parse(m.time) < day).length}
                  {' · '}
                  {messages['common.smart.needsReply']()}: {groups['Needs reply'].length}
                  {' · '}
                  {messages['common.smart.waitingOn']()}: {follow.length}
                </p>
                {highlights.length > 0 && (
                  <Enhance
                    key={highlights.map((m) => m.message).join('|')}
                    label={messages['common.smart.summarize']()}
                    notice={messages['common.smart.noticeBriefing']()}
                    instruction="Give up to three single-line bullets, each under 18 words. Lead with the action and identify the person or topic. Prioritize explicit requests and deadlines. Skip subject lines and introductions. Respect sent and received directions. Never invent urgency or dates."
                    context={() =>
                      JSON.stringify({
                        today: new Date().toDateString(),
                        recent: highlights.map((m) => ({
                          direction: sent(m) ? 'sent' : 'received',
                          time: m.time,
                          subject: m.subject.slice(0, 130),
                          excerpt: ownText(m.body).slice(0, 320),
                        })),
                      })
                    }
                  />
                )}
              </div>
              {heading(important, messages['common.mailCategories.important']())}
              {heading(
                due.filter((m) => !important.includes(m)),
                messages['common.smart.deadlines'](),
              )}
              {heading(
                groups['Needs reply'].filter((m) => !featured.has(m.id)),
                messages['common.smart.needsReply'](),
              )}
              {heading(
                follow.filter((m) => !featured.has(m.id)),
                messages['common.smart.waitingOn'](),
              )}
            </>
          ) : active === 'inbox' ? (
            <>
              <div className="mb-1 flex flex-wrap gap-1">
                {Object.entries(groups).map(([name, items]) => (
                  <button
                    type="button"
                    aria-pressed={name === bucket}
                    className="shrink-0 rounded-md px-2 py-1 text-muted-foreground hover:text-foreground aria-pressed:bg-muted aria-pressed:text-foreground aria-pressed:font-medium focus-visible:ring-2 focus-visible:ring-inset"
                    key={name}
                    onClick={() => setBucket(name)}
                  >
                    {bucketName[name]?.() ?? name} · {items.length}
                  </button>
                ))}
              </div>
              {groups[bucket].length ? groups[bucket].map((m) => show(m)) : empty}
            </>
          ) : active === 'follow' ? (
            follow.length ? (
              follow.map((m) => (
                <Follow
                  key={m.message}
                  m={m}
                  style={get('style') === 'auto' ? style : ''}
                  now={now}
                >
                  {show(m)}
                </Follow>
              ))
            ) : (
              empty
            )
          ) : active === 'promises' ? (
            promises.length ? (
              promises.map((m) => (
                <PromiseRow key={m.message} m={m}>
                  {show(m, commitment(m))}
                </PromiseRow>
              ))
            ) : (
              empty
            )
          ) : active === 'lists' ? (
            <Lists
              selected={current.threadId}
              groups={lists}
              account={account}
              open={openMail}
            />
          ) : (
            <StylePicker items={outgoing} account={account} style={style} />
          )}
        </section>
      )}
    </div>
  );
}

function Follow({
  m,
  children,
  style,
  now,
}: {
  m: Sample;
  children: React.ReactNode;
  style: string;
  now: number;
}) {
  const open = useOpenComposer();
  const busy = useAtomValue(composing);
  const client = useTRPCClient();
  const { data: aliases } = useEmailAliases();
  const senderName = aliases?.find((a) => a.email.toLowerCase() === m.from.toLowerCase())?.name?.trim() || undefined;
  const [checking, setChecking] = useState(false);
  const [expanded, expand] = useState(false);
  const [draft, setDraft] = useState(() => followDraft(m, style));
  async function start() {
    setChecking(true);
    try {
      const thread = await client.mail.get.query({ id: m.id });
      if (thread.messages.findLast((v) => !v.isDraft)?.id !== m.message)
        throw new Error(messages['common.smart.conversationChanged']());
      if (!m.to || !/^\S+@[^\s,;<>]+$/.test(m.to) || /[,;<>]/.test(m.to))
        throw new Error(messages['common.smart.chooseRecipient']());
      open({
        initialTo: m.to,
        initialBody: escape(draft),
        initialSubject: /^re:/i.test(m.subject) ? m.subject : 'Re: ' + m.subject,
        followUp: {
          threadId: m.id,
          replyToMessageId: m.message,
          inReplyTo: m.messageId,
          references: [m.references, m.messageId].filter(Boolean).join(' '),
        },
      });
    } catch (e) {
      toast.error(String(e));
    } finally {
      setChecking(false);
    }
  }
  return (
    <div className="mb-2">
      <div className="flex flex-col @min-[710px]:flex-row @min-[710px]:items-center">
        {children}
        <div className="flex flex-wrap items-center gap-2 px-3 @min-[400px]:pl-[84px] @min-[710px]:pl-2">
          <span className={muted + ' mr-auto'}>
            {messages['common.smart.waiting']()} · {inDays(Math.floor((now - Date.parse(m.time)) / day))}
          </span>
          <button
            type="button"
            className={button}
            aria-expanded={expanded}
            onClick={() => expand(!expanded)}
          >
            {expanded ? messages['common.smart.hideDraft']() : messages['common.smart.previewDraft']()}{' '}
            <ChevronDown size={14} className={expanded ? 'rotate-180' : ''} />
          </button>
          <button className={button} disabled={busy || checking} onClick={() => void start()}>
            {busy ? messages['common.smart.closeDraftFirst']() : messages['common.smart.editFollowUp']()}
          </button>
        </div>
      </div>
      <div
        hidden={!expanded}
        className="my-2 max-w-[80ch] space-y-3 rounded-[18px] bg-muted p-3.5 @min-[500px]:ml-[84px]"
      >
        <p className="whitespace-pre-wrap break-words">{draft}</p>
        <Enhance
          label={messages['common.smart.personalize']()}
          notice={messages['common.smart.noticeFollow']()}
          instruction={
            'I sent the previous message and have received no reply. Write a brief follow-up in my voice about the specific question I asked. Do not thank anyone for responding or invent details. Omit subject, greeting, names, placeholders and signature. ' +
            style
          }
          context={() => 'My sent message:\n' + ownText(m.body)}
          apply={(text) => {
            const { body } = draftFields(text, m.subject, true, m.recipient, senderName);
            if (!body) throw new Error(messages['common.smart.noText']());
            setDraft(body);
          }}
        />
      </div>
    </div>
  );
}

function PromiseRow({ m, children }: { m: Sample; children: React.ReactNode }) {
  const timeZone = useMailTimezone();
  const [date, setDate] = useState(() => reminderDate(commitment(m) ?? '', m.time, new Date(), timeZone));
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [editing, edit] = useState(false);
  const client = useTRPCClient(),
    trpc = useTRPC(),
    cache = useQueryClient();
  async function remind() {
    // The field is wall-clock time in the mail timezone (Settings → General).
    const [day = '', clock = ''] = date.split('T');
    const wake = zonedWallClockToDate(day, clock, timeZone);
    if (!wake || !(wake.getTime() > Date.now())) return toast.error(messages['common.toasts.chooseFutureReminder']());
    setBusy(true);
    try {
      await client.mail.snoozeThreads.mutate({ ids: [m.id], wakeAt: wake.toISOString() });
      setSaved(true);
      void cache.invalidateQueries({ queryKey: trpc.mail.listThreads.pathKey() });
      void cache.invalidateQueries({ queryKey: trpc.mail.count.queryKey() });
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="mb-2">
      <div className="flex min-w-0 items-center">
        {children}
        {saved ? (
          <span className={muted}>{messages['common.smart.snoozed']()}</span>
        ) : (
          <button
            type="button"
            className={button}
            aria-expanded={editing}
            onClick={() => edit(!editing)}
          >
            <BellRing size={14} />
            {editing ? messages['common.actions.cancel']() : messages['common.smart.remindMe']()}
          </button>
        )}
      </div>
      {editing && !saved && (
        <div className="flex flex-wrap items-center gap-2 rounded-[18px] bg-muted p-3.5 @min-[560px]:ml-[84px]">
          <p className="w-full break-words">{commitment(m)}</p>
          <input
            className={field}
            aria-label={messages['common.smart.reminderTime']()}
            type="datetime-local"
            value={date}
            onChange={(e) => setDate(e.target.value)}
          />
          <button className={primary} disabled={busy} onClick={() => void remind()}>
            {messages['common.smart.snoozeUntilThen']()}
          </button>
        </div>
      )}
    </div>
  );
}
function StylePicker({
  items,
  account,
  style,
}: {
  items: Sample[];
  account: string;
  style: string;
}) {
  const [picked, pick] = useState<string[]>([]);
  const save = useSetAtom(profiles);
  const learned = learnStyle(items.filter((m) => picked.includes(m.message)).map((m) => m.body));
  return (
    <>
      <p className={muted}>
        {messages['common.smart.styleIntro']()}
      </p>
      {(learned || style) && (
        <div className="sticky top-0 z-sticky my-2 max-h-[45%] space-y-2 overflow-auto rounded-xl bg-muted p-3">
          <p>{learned || style}</p>
          {learned && (
            <button
              className={primary}
              onClick={() => {
                save((prev) => ({ ...prev, [account]: learned }));
                pick([]);
                toast.success(messages['common.toasts.writingStyleSaved']());
              }}
            >
              {messages['common.smart.saveStyle']()} · {picked.length}
            </button>
          )}
        </div>
      )}
      {items
        .filter((m) => ownText(m.body))
        .map((m) => (
          <SmartRow
            key={m.message}
            m={m}
            outgoing
            detail={ownText(m.body).slice(0, 135)}
            marker={
              <span className="flex size-5 shrink-0 items-center justify-center">
                {picked.includes(m.message) ? (
                  <Check size={16} />
                ) : (
                  <span className="size-3.5 rounded border border-current" />
                )}
              </span>
            }
            selected={picked.includes(m.message)}
            open={() =>
              pick(
                picked.includes(m.message)
                  ? picked.filter((v) => v !== m.message)
                  : [...picked, m.message],
              )
            }
          />
        ))}
      {!items.some((m) => ownText(m.body)) && (
        <p className={muted}>{messages['common.smart.noExamples']()}</p>
      )}
    </>
  );
}

function Lists({
  selected,
  groups,
  account,
  open,
}: {
  selected: string | null;
  groups: ReturnType<typeof newsletters>;
  account: string;
  open: (id: string) => void;
}) {
  const [picked, pick] = useState<string[]>([]);
  const [review, setReview] = useState<Sample[]>([]);
  const [results, result] = useState<Record<string, 'accepted' | 'failed'>>({});
  const [busy, setBusy] = useState(false);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  async function submit() {
    if (busy) return;
    setBusy(true);
    for (const m of review) {
      if (!live.current) break;
      try {
        await localAI({
          action: 'unsubscribe',
          account,
          message: m.message,
          sender: m.from,
          host: m.host,
        });
        result((prev) => ({ ...prev, [m.message]: 'accepted' }));
      } catch {
        result((prev) => ({ ...prev, [m.message]: 'failed' }));
      }
    }
    setReview([]);
    pick([]);
    setBusy(false);
  }
  return (
    <>
      <p className={muted}>
        {messages['common.smart.listsIntro']()}
      </p>
      {review.length ? (
        <div className="space-y-2 rounded-[18px] bg-muted p-3.5">
          <h3 className="font-medium">{messages['common.smart.confirmRequests']()}</h3>
          <p>
            {messages['common.smart.requestsNote']()}
          </p>
          {review.map((m) => (
            <p key={m.message} className="break-all">
              {m.from} → {m.host}
            </p>
          ))}
          <div className="flex flex-wrap gap-2">
            <button className={button} disabled={busy} onClick={() => setReview([])}>
              {messages['common.actions.cancel']()}
            </button>
            <button className={primary} disabled={busy} onClick={() => void submit()}>
              {busy ? messages['common.smart.submitting']() : messages['common.smart.confirmUnsubscribe']() + ' · ' + review.length}
            </button>
          </div>
        </div>
      ) : !groups.length ? null : (
        <button
          className={primary}
          disabled={!picked.length}
          onClick={() =>
            setReview(groups.map((g) => g.item).filter((m) => picked.includes(m.message) && m.host))
          }
        >
          {messages['common.smart.reviewSelected']()} · {picked.length}
        </button>
      )}
      {!groups.length && <p className={muted}>{messages['common.smart.noNewsletters']()}</p>}
      {groups.map(({ item: m, count, unread }) => (
        <div className="flex items-center pl-4" key={m.message}>
          <input
            type="checkbox"
            aria-label={'Select ' + m.from}
            disabled={!m.host || !!review.length || results[m.message] === 'accepted'}
            checked={picked.includes(m.message)}
            onChange={(e) =>
              pick(
                e.target.checked ? [...picked, m.message] : picked.filter((v) => v !== m.message),
              )
            }
          />
          <SmartRow
            m={{
              ...m,
              subject:
                messages['common.smart.unreadOf']({ unread, count }) +
                ' · ' +
                (results[m.message] === 'accepted'
                  ? messages['common.smart.accepted']()
                  : results[m.message] === 'failed'
                    ? messages['common.smart.failed']()
                    : m.host || messages['common.smart.manage']()),
            }}
            open={open}
            selected={selected === m.id}
            marker={false}
          />
        </div>
      ))}
    </>
  );
}

async function requestText(instruction: string, context: string) {
  const provider = await localAI<Connection | null>({ action: 'status' });
  if (!provider) throw new Error(messages['common.smart.chooseProvider']());
  return localAI<string>({
    action: 'ask',
    sessionId: crypto.randomUUID(),
    id: provider.id,
    instruction,
    context,
  });
}

function Enhance({
  label,
  notice,
  context,
  instruction,
  apply,
}: {
  label: string;
  notice: string;
  context: () => string;
  instruction: string;
  apply?: (text: string) => void;
}) {
  const { scope } = useSmartMail();
  const [pending, setPending] = useState(false);
  const [answer, setAnswer] = useState('');
  const [error, setError] = useState('');
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  async function run() {
    setPending(true);
    setAnswer('');
    setError('');
    try {
      const result = await requestText(instruction, context());
      if (!mounted.current) return;
      if (apply) apply(result);
      else setAnswer(result);
    } catch (e) {
      setError(String(e));
    } finally {
      setPending(false);
    }
  }
  return (
    <div className="my-2 min-w-0 space-y-2">
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          className={button}
          disabled={pending}
          onClick={() => void run()}
          title={notice}
        >
          <Sparkles size={14} />
          {pending ? messages['common.smart.working']() : answer ? messages['common.smart.refreshSummary']() : label}
        </button>
        <span className={muted} title={notice}>
          {scope === 'apple' ? messages['common.smart.onThisMac']() : notice + ' ' + messages['common.smart.cloudCost']()}
        </span>
        {answer && (
          <button
            type="button"
            className="ml-auto rounded-md px-2 py-1 text-muted-foreground hover:text-foreground"
            onClick={() => setAnswer('')}
          >
            {messages['common.composer.dismiss']()}
          </button>
        )}
      </div>
      {answer && <AISummary text={answer} />}
      {error && <p role="alert">{error}</p>}
    </div>
  );
}
