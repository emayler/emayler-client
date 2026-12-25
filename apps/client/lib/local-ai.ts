import { invoke, isTauri } from '@tauri-apps/api/core';
import type { ParsedMessage } from '@emayl/contract';
import { formatDraft } from './draft-format';

export type AppleStatus = {
  enabled: boolean;
  available: boolean;
  canEnable: boolean;
  message: string;
};

export const providers = {
  apple: {
    name: 'Apple Intelligence',
    hint: '',
    detail: 'Processes text on this Mac without a cloud account.',
  },
  chatgpt: {
    name: 'ChatGPT',
    hint: '',
    detail: 'Use your eligible ChatGPT plan. Sign in through your browser and choose a workspace.',
  },
  go: {
    name: 'OpenCode Go',
    hint: 'deepseek-v4.1-flash',
    detail:
      'Use a Go workspace key. OpenCode Go is designed for coding agents and may reject email tasks. Go usage limits apply.',
  },
  anthropic: {
    name: 'Claude API',
    hint: 'claude-sonnet-5-6',
    detail:
      'Use an Anthropic Console key. Claude Pro and Max subscriptions do not cover API usage.',
  },
  openai: {
    name: 'OpenAI API',
    hint: 'gpt-4.1-mini',
    detail: 'API usage is billed separately from your ChatGPT plan.',
  },
  gemini: {
    name: 'Google Gemini',
    hint: 'gemini-2.5-flash',
    detail: 'Use a Google AI Studio API key. Your Gemini API quota applies.',
  },
  zen: {
    name: 'OpenCode Zen',
    hint: 'deepseek-v4.1-flash',
    detail: 'Use a Zen API key. Paid models draw from your OpenCode workspace balance.',
  },
  openrouter: {
    name: 'OpenRouter',
    hint: 'openai/gpt-4.1-mini',
    detail: 'OpenRouter routes requests to model providers. Its pricing and data policies apply.',
  },
} as const;
export type Provider = keyof typeof providers;
export type Connection = { id: string; provider: Provider; model: string; email?: string | null };
export type Profile = { id: string; email?: string | null };
export type Model = { id: string; name: string };
export function localAI<T>(request: Record<string, unknown>): Promise<T> {
  if (!isTauri()) return Promise.reject('AI connections are available in the OpenMayl desktop app.');
  return invoke<T>('local_ai', { request });
}
const HTML_TAG_RE = /<\/?[a-z][^>]*>/i;

/**
 * Turn an email HTML body into inert plain text for local AI context.
 * `mail.get` clears `processedHtml` and ships the HTML in `decodedBody`, so
 * detect markup in the chosen text directly instead of comparing fields.
 * Template contents stay inert, including remote images and inline attachments.
 */
function plainTextFromBody(text: string): string {
  if (!HTML_TAG_RE.test(text)) return text;
  if (typeof document !== 'undefined') {
    const template = document.createElement('template');
    template.innerHTML = text;
    template.content
      .querySelectorAll('style,script,template,svg,iframe,[hidden]')
      .forEach((el) => el.remove());
    template.content.querySelectorAll('br,p,div,li,tr').forEach((el) => el.after('\n'));
    return template.content.textContent?.trim() ?? '';
  }
  // Non-DOM fallback (unit tests / SSR): drop inert blocks, turn block/line
  // breaks into newlines, then strip tags.
  return text
    .replace(/<(style|script|template|svg|iframe)\b[^>]*>[\s\S]*?<\/\1\s*>/gi, '')
    .replace(/<br\s*\/?>/gi, '\n')
    .replace(/<\/(?:p|div|li|tr|blockquote|h[1-6])\s*>/gi, '\n')
    .replace(/<[^>]*>/g, '')
    .trim();
}

export function contextFor(messages: ParsedMessage[]) {
  return messages
    .filter((m) => !m.isDraft)
    .map((m) => {
      const raw = m.decodedBody?.trim() || m.body?.trim() || '';
      const text = raw ? plainTextFromBody(raw) : '';
      return [m.subject, text].filter(Boolean).join('\n\n');
    })
    .join('\n\n———\n\n');
}

function stripWrappingQuotes(s: string): string {
  if (s.length >= 2) {
    const first = s[0];
    const last = s[s.length - 1];
    if (
      (first === '"' && last === '"') ||
      (first === "'" && last === "'") ||
      (first === '“' && last === '”') ||
      (first === '‘' && last === '’') ||
      (first === '«' && last === '»') ||
      (first === '`' && last === '`')
    ) {
      return s.slice(1, -1).trim();
    }
  }
  return s;
}

function stripLeadMarkers(s: string): string {
  let out = s;
  for (let i = 0; i < 3; i++) {
    const next = out.replace(/^\s*>\s?/, '').replace(/^\s*#{1,6}\s+/, '');
    if (next === out) break;
    out = next;
  }
  return out;
}

/** Remove one layer of paired emphasis markers, preserving the text inside. */
function cleanInlineEmphasis(s: string): string {
  return s
    .replace(/\*\*\*([^*]+)\*\*\*/g, '$1')
    .replace(/\*\*([^*]+)\*\*/g, '$1')
    .replace(/__([^_]+)__/g, '$1')
    .replace(/~~([^~]+)~~/g, '$1')
    .replace(/(^|[\s([{“"'])\*([^*\s][^*]*?)\*([\s).,!?:;"'”]|$)/g, '$1$2$3')
    .replace(/(^|[^\p{L}\p{N}_])_([^_\s][^_]*[^_\s]|[^_\s])_([^\p{L}\p{N}_]|$)/gu, '$1$2$3')
    .replace(/`([^`\n]+)`/g, '$1');
}

function cleanSubjectValue(raw: string): string {
  let s = stripWrappingQuotes(stripLeadMarkers(raw.trim()).replace(/^[-*•]\s+/, ''));
  s = cleanInlineEmphasis(s);
  for (;;) {
    const label =
      /^\*{0,2}\s*(?:subject|re|fwd?|aw)\s*(?:\*{0,2}\s*[:：]\s*\*{0,2}\s*|-\s+)/i.exec(s);
    if (!label) break;
    s = stripWrappingQuotes(s.slice(label[0].length).trim());
    if (!s) break;
  }
  return stripWrappingQuotes(s)
    .replace(/\s+/g, ' ')
    .replace(/[\s.]+$/, '')
    .trim();
}

/**
 * Clean a subject-only AI result: quotes, `Subject:`/`Re:` prefixes, markdown
 * headings or emphasis, trailing periods and extra lines are removed. When
 * the first non-empty line is a bare label (`Subject:` alone), the next
 * non-empty line is the subject.
 */
export function cleanSubjectLine(text: string): string {
  for (const raw of text.split(/\r\n?|\n/)) {
    const line = raw.trim();
    if (!line) continue;
    const probe = stripWrappingQuotes(stripLeadMarkers(line).replace(/^[-*•]\s+/, ''));
    if (
      /^\*{0,2}\s*(?:subject|re|fwd?|aw)\s*(?:\*{0,2}\s*[:：]\s*\*{0,2}|-\s+)?\s*$/i.test(probe)
    )
      continue;
    return cleanSubjectValue(line);
  }
  return '';
}

function subjectLike(raw: string): { candidate: string } | null {
  let s = raw.trim();
  if (!s) return null;
  let heading = false;
  for (let i = 0; i < 3; i++) {
    const next = s.replace(/^\s*>\s?/, '').replace(/^\s*(#{1,6})\s+/, (_m, hashes: string) => {
      heading = true;
      return hashes ? '' : '';
    });
    if (next === s) break;
    s = next;
  }
  s = stripWrappingQuotes(s);
  const label =
    /^\*{0,2}\s*(subject|re|fwd?|aw)\s*(?:\*{0,2}\s*[:：]\s*\*{0,2}\s*|-\s+)(.*)$/i.exec(s);
  if (label) return { candidate: cleanSubjectValue(label[2] ?? '') };
  if (heading) return { candidate: cleanSubjectValue(s) };
  return null;
}

const GREETING_LINE =
  /^\*{0,2}\s*(?:hi|hello|hey|dear|good\s+(?:morning|afternoon|evening)|greetings|bonjour|salut|hola|buenos\s+días|buenas\s+tardes|hallo|guten\s+(?:morgen|tag)|ciao|buongiorno|olá|bom\s+dia|hej|hei|szia)\b/i;

function cleanMarkdownBody(body: string): string {
  return body
    .split(/\r\n?|\n/)
    .map((line) => {
      if (/^\s{0,3}(?:-{3,}|[*_=]{3,})\s*$/.test(line)) return '';
      let out = line.replace(/^\s{0,3}#{1,6}\s+/, '');
      out = out.replace(/^(\s{0,3})[-*•·]\s+(?:\[[ xX]\]\s+)?/, '$1• ');
      return cleanInlineEmphasis(
        out
          .replace(/!\[([^\]]*)\]\(([^)\s]+)\)/g, (_m, alt: string, url: string) => alt || url)
          .replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_m, label: string, url: string) => {
            const text = label.trim();
            return text === url.trim() ? url : `${text} (${url})`;
          })
          .replace(/<(https?:\/\/[^>\s]+)>/g, '$1'),
      );
    })
    .join('\n');
}

const PLACEHOLDER_NOUN =
  '(?:name|phone(?:\\s+number)?|e-?mail(?:\\s+address)?|address|company(?:\\s+name)?|title|role|position|date|time|location|recipient|sender)';
const STANDALONE_PLACEHOLDER = new RegExp(
  `^\\s*(?:\\[(?:(?:your|my|sender['’]s|recipient['’]s)\\s+)?(?:full\\s+)?${PLACEHOLDER_NOUN}(?:\\s+here)?\\]|\\[(?:insert|enter|add|fill\\s+in|replace\\b)[^\\]]*\\]|(?:your|my)\\s+(?:full\\s+)?${PLACEHOLDER_NOUN}(?:\\s+here)?)\\s*$`,
  'i',
);

const INLINE_NAME_PLACEHOLDER = /\[(?:(?:your|my|sender['’]s|recipient['’]s)\s+)?(?:full\s+|first\s+|last\s+)?name\]/gi;

function cleanPlaceholders(body: string): string {
  return body
    .split(/\r\n?|\n/)
    .map((line) => {
      if (STANDALONE_PLACEHOLDER.test(line.trim())) return '';
      // ponytail: only name placeholders go inline; others ([phone], [Insert date]) stay so the gap is visible.
      const cleaned = line.replace(INLINE_NAME_PLACEHOLDER, '');
      if (cleaned === line) return line;
      return cleaned.replace(/ {2,}/g, ' ').replace(/\s+([,.!?;:])/g, '$1').trimEnd();
    })
    .join('\n');
}

function recipientFirstName(recipient?: string): string {
  if (!recipient) return '';
  let s = recipient.trim();
  if (!s) return '';
  if (s.includes('<')) s = s.slice(0, s.indexOf('<')).trim();
  s = s.replace(/^["'“]+|["'”]+$/g, '').trim();
  if (s.includes(',') && !s.includes('@')) {
    const after = s.split(',').slice(1).join(' ').trim();
    if (after) s = after;
  }
  if (!s || s.includes('@')) return '';
  const tokens = s.split(/\s+/);
  let first = (tokens[0] ?? '').replace(/^["'“]+/, '').replace(/["'”.,]+$/, '');
  const titles = new Set(['mr', 'mrs', 'miss', 'ms', 'dr', 'professor', 'prof']);
  if (titles.has(first.toLowerCase().replace(/\.$/, ''))) {
    first = (tokens[1] ?? '').replace(/["'”.,]+$/, '');
  }
  if (!first || /^(there|team|all|everyone|everybody|folks|friend|friends)$/i.test(first)) return '';
  return /^\p{L}[\p{L}\p{M}’'-]*$/u.test(first) ? first : '';
}

const TEAM_WORD =
  /\b(?:team|inc|llc|ltd|gmbh|corp|corporation|company|co|support|newsletter|news|digest|updates?|notifications?|service|services|sales|marketing|editors?|staff|crew)\b\.?/i;
const AUTOMATED_LOCAL =
  /^(?:no-?reply|do-?not-?reply|donotreply|news(?:letter)?|hello|hi|info|team|support|contact|admin|mail|mailer|marketing|notifications?|updates?|sales|service|billing|press|office|help|hey)\b/i;

/**
 * Who a reply greets: a person's first name ("Jordan"), a team or company ("Acme team"),
 * or '' when the recipient is a bare address and nothing nameable is known.
 */
export function recipientGreeting(recipient?: string): string {
  const first = recipientFirstName(recipient);
  if (!recipient) return '';
  const email = /<([^>\s]+)>/.exec(recipient)?.[1] ?? (recipient.includes('@') && !recipient.includes(' ') ? recipient : '');
  let display = recipient.includes('<') ? recipient.slice(0, recipient.indexOf('<')) : email ? '' : recipient;
  display = display.replace(/^["'“]+|["'”]+$/g, '').trim();
  if (!display) return '';
  const automated = AUTOMATED_LOCAL.test(email.split('@')[0] ?? '');
  const teamish = TEAM_WORD.test(display) || (automated && display.split(/\s+/).length <= 3);
  if (teamish) {
    const org = display.replace(/[\s,.-]*\b(?:team|crew|staff)\b\.?\s*$/i, '').trim();
    return org && !/[@\d]/.test(org) ? org + ' team' : '';
  }
  return first;
}

const GENERIC_GREETING =
  /^(?:there|team|all|everyone|everybody|folks|friend|friends|sir|madam|madame|miss|gents|guys|colleague|colleagues)$/i;

function fixGreeting(body: string, recipient?: string): string {
  const who = recipientGreeting(recipient);
  const name = who ? ' ' + who : '';
  const greeting =
    /^(hi|hello|hey|dear)([ \t]+)(\[[^\]\r\n]+\]|[\p{L}\p{M}.’'-]+(?:[ \t]+[\p{L}\p{M}.’'-]+){0,2})([,.!:])?/iu;
  return body.replace(greeting, (match, opening: string, _space: string, who: string) => {
    const cleanWho = who.trim();
    if (!cleanWho.startsWith('[') && GENERIC_GREETING.test(cleanWho)) return match;
    const salutation = !name && opening.toLowerCase() === 'dear' ? 'Hello' : opening;
    return salutation + name + ',';
  });
}

export function draftFields(
  text: string,
  currentSubject: string,
  isReply: boolean,
  recipient?: string,
  sender?: string,
) {
  const lines = text.split(/\r\n?|\n/);
  const removed = new Set<number>();
  let subject: string | undefined;
  let pendingBareLabel = false;
  let greetingSeen = false;
  let examined = 0;
  for (let idx = 0; idx < lines.length && examined < 6; idx++) {
    const raw = lines[idx] ?? '';
    const trimmed = raw.trim();
    if (!trimmed) continue;
    if (pendingBareLabel) {
      pendingBareLabel = false;
      if (trimmed.length <= 120) {
        subject ??= cleanSubjectValue(trimmed);
        removed.add(idx);
        examined++;
        continue;
      }
    }
    const like = subjectLike(raw);
    if (like) {
      if (like.candidate) subject ??= like.candidate;
      else pendingBareLabel = true;
      removed.add(idx);
      examined++;
      continue;
    }
    if (!greetingSeen && trimmed.length <= 80 && GREETING_LINE.test(trimmed)) {
      greetingSeen = true;
      examined++;
      continue;
    }
    break;
  }
  let body = lines.filter((_, idx) => !removed.has(idx)).join('\n');
  body = cleanMarkdownBody(body).replace(/\n{3,}/g, '\n\n');
  // Resolve greetings locally. The quoted email often greets the person writing the reply.
  if (isReply) body = fixGreeting(body.trimStart(), recipient);
  body = cleanPlaceholders(body).trim();
  body = formatDraft(body, { isReply, who: recipientGreeting(recipient), sender: sender?.trim() });
  return {
    subject: !isReply && !currentSubject.trim() && subject ? subject : undefined,
    body: body ? body : undefined,
  };
}

export function textDoc(value: string) {
  return {
    type: 'doc',
    content: value
      .split(/\r?\n/)
      .map((line) => ({ type: 'paragraph', content: line ? [{ type: 'text', text: line }] : [] })),
  };
}

export function summaryExcerpts(context: string) {
  return context.split('\n\n———\n\n').slice(-3).reverse().map((message) => {
    const plain = message.split(/(?:^|\n)(?:>+|On .{1,300} wrote:|-----Original Message-----)/i)[0]
      .replace(/\s+/g, ' ').trim();
    if (plain.length <= 280) return plain;
    let cut = plain.slice(0, 277);
    const space = cut.lastIndexOf(' ');
    if (space > 140) cut = cut.slice(0, space);
    return cut.trimEnd() + '…';
  }).filter(Boolean);
}
