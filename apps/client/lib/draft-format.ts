/**
 * Deterministic shape for every AI draft, whatever the model returned:
 *
 *   Hi <name>,
 *
 *   <paragraphs, one blank line between>
 *
 *   <Sign-off>,
 *   <sender display name, when known>
 *
 * Well-formed text passes through unchanged. Non-English text keeps its own greeting
 * (none is added), but sign-offs and long paragraphs are still tidied.
 */

const SIGNOFF =
  '(?:best\\s+regards|kind\\s+regards|warm\\s+regards|warmest\\s+regards|with\\s+thanks|many\\s+thanks|thank\\s+you|thanks|regards|cheers|sincerely|yours\\s+sincerely|yours\\s+truly|best\\s+wishes|best|' +
  'cordialement|bien\\s+cordialement|bien\\s+à\\s+vous|amicalement|merci|' +
  'saludos|un\\s+saludo|atentamente|gracias|' +
  'mit\\s+freundlichen\\s+grüßen|freundliche\\s+grüße|viele\\s+grüße|beste\\s+grüße|liebe\\s+grüße|danke)';
const SIGNOFF_LINE = new RegExp(`^(${SIGNOFF})\\s*[,.!]?$`, 'iu');
const SIGNOFF_INLINE = new RegExp(`^(.*[.!?]["”’')\\]]*)[ \\t]+(${SIGNOFF})[ \\t]*[,.!]?$`, 'iu');
const GREETING_ONLY =
  /^(hi|hello|hey|dear)(?:[ \t]+([\p{L}\p{M}.’'-]+(?:[ \t]+[\p{L}\p{M}.’'-]+){0,2}))?[ \t]*[,.!:]?$/iu;
const GREETING_INLINE =
  /^(hi|hello|hey|dear)[ \t]+([\p{L}\p{M}.’'-]+(?:[ \t]+[\p{L}\p{M}.’'-]+){0,2})[ \t]*,[ \t]*(\S[\s\S]*)$/iu;
const NON_LATIN =
  /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Cyrillic}\p{Script=Arabic}\p{Script=Hebrew}\p{Script=Thai}\p{Script=Greek}]/u;
const OTHER_LANGUAGE =
  /\b(?:le|la|les|des|est|une|vous|nous|pour|avec|dans|merci|bonjour|el|los|las|una|que|por|gracias|hola|der|die|das|und|ist|nicht|ich|wir|sie|bitte)\b/gi;

const FOREIGN_GREETING =
  /^(?:bonjour|bonsoir|salut|cher|chère|hola|buenos|buenas|estimado|hallo|guten|liebe|lieber|sehr\s+geehrte|ciao|buongiorno|olá|bom\s+dia|hej|hei)\b/iu;

function looksEnglish(text: string): boolean {
  if (NON_LATIN.test(text) || FOREIGN_GREETING.test(text.trim())) return false;
  if ((text.match(/[äöüßàâçéèêëîïôùûñ¿¡]/giu)?.length ?? 0) >= 2) return false;
  return (text.match(OTHER_LANGUAGE)?.length ?? 0) < 2;
}

const ABBREVIATIONS = new Set([
  'e.g', 'i.e', 'dr', 'mr', 'mrs', 'ms', 'prof', 'sr', 'jr', 'st', 'vs', 'etc', 'inc', 'ltd', 'co',
  'u.s', 'u.k', 'a.m', 'p.m', 'no', 'fig', 'approx', 'dept', 'est', 'cf', 'ph.d',
]);

/** Sentences of one paragraph, split only at real boundaries. */
export function splitSentences(text: string): string[] {
  const out: string[] = [];
  let start = 0;
  const boundary = /[.!?]+["”’')\]]*[ \t]+/g;
  for (let m = boundary.exec(text); m; m = boundary.exec(text)) {
    const end = m.index + m[0].length;
    const before = text.slice(start, m.index + m[0].trimEnd().length);
    const next = text[end] ?? '';
    if (!next || !/[\p{Lu}\p{N}"“‘'([]/u.test(next)) continue;
    const lastWord = (before.match(/(\S+?)[.!?]+["”’')\]]*$/)?.[1] ?? '')
      .toLowerCase()
      .replace(/^[("“‘'[]+/, '');
    if (m[0].startsWith('.') && ABBREVIATIONS.has(lastWord)) continue;
    if (m[0].startsWith('.') && /^\p{L}$/u.test(lastWord)) continue; // initials: J. Smith
    // Inside an open quotation: wait for the closing quote.
    const upto = text.slice(0, m.index + m[0].trimEnd().length);
    const straight = (upto.match(/"/g) ?? []).length % 2 === 1;
    const curly = (upto.match(/“/g) ?? []).length > (upto.match(/”/g) ?? []).length;
    if (straight || curly) continue;
    out.push(before.trim());
    start = end;
  }
  const rest = text.slice(start).trim();
  if (rest) out.push(rest);
  return out;
}

/** Groups of two or three sentences, as even as possible. */
function paragraphs(sentences: string[]): string {
  const groups = Math.ceil(sentences.length / 3);
  const base = Math.floor(sentences.length / groups);
  const extra = sentences.length % groups;
  const out: string[] = [];
  let at = 0;
  for (let g = 0; g < groups; g++) {
    const size = base + (g < extra ? 1 : 0);
    out.push(sentences.slice(at, at + size).join(' '));
    at += size;
  }
  return out.join('\n\n');
}

const capitalize = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

export function formatDraft(
  text: string,
  { isReply, who, sender }: { isReply: boolean; who: string; sender?: string },
): string {
  const lines = text
    .replace(/\r\n?/g, '\n')
    .trim()
    .split('\n')
    .map((l) => l.trimEnd());
  if (!lines[0]) return text.trim();

  // Greeting: alone on the first line, with a name and a trailing comma.
  let greeting = '';
  const first = lines[0].trim();
  let rest = lines.slice(1);
  const only = GREETING_ONLY.exec(first);
  const inline = !only && GREETING_INLINE.exec(first);
  if (only) {
    const name = only[2] ?? who;
    greeting = /^dear$/i.test(only[1] ?? '') && !name ? 'Hello,' : `${capitalize(only[1] ?? '')}${name ? ' ' + name : ''},`;
  } else if (inline) {
    greeting = `${capitalize(inline[1] ?? '')} ${inline[2]},`;
    rest = [inline[3] ?? '', ...rest];
  } else {
    rest = lines;
  }
  const english = looksEnglish(text);
  if (!greeting && isReply && english) greeting = who ? `Hi ${who},` : 'Hi,';

  // Sign-off: own line (optionally followed by a short signature block) or inline at the end.
  const content = rest.slice();
  while (content.length && !content[content.length - 1]?.trim()) content.pop();
  const lastIdx = content.length - 1;
  let signoff = '';
  let tail: string[] = [];
  let bodyLines = content;
  for (let i = lastIdx; i >= Math.max(0, lastIdx - 3); i--) {
    const line = (content[i] ?? '').trim();
    const after = content.slice(i + 1).map((l) => l.trim()).filter(Boolean);
    if (
      SIGNOFF_LINE.test(line) &&
      content.slice(0, i).some((l) => l.trim()) &&
      after.length <= 3 &&
      after.every((l) => l.length <= 40 && !/[.!?]$/.test(l))
    ) {
      signoff = capitalize(line.replace(/\s*[,.!]?$/, ''));
      tail = after;
      bodyLines = content.slice(0, i);
      break;
    }
  }
  if (!signoff && content.length) {
    const m = SIGNOFF_INLINE.exec((content[lastIdx] ?? '').trim());
    if (m?.[1]?.trim()) {
      signoff = capitalize((m[2] ?? '').trim());
      bodyLines = [...content.slice(0, lastIdx), m[1].trim()];
    }
  }
  while (bodyLines.length && !bodyLines[bodyLines.length - 1]?.trim()) bodyLines = bodyLines.slice(0, -1);

  let body = bodyLines.join('\n').replace(/\n{3,}/g, '\n\n').trim();
  if (!body) return text.trim(); // a lone greeting or a lone "Thanks" is content, not structure

  // One long paragraph becomes paragraphs of two or three sentences.
  if (!body.includes('\n')) {
    const sentences = splitSentences(body);
    if (sentences.length > 4) body = paragraphs(sentences);
  }

  // A reply of some substance with no sign-off gets one when the sender is known.
  if (!signoff && sender && isReply && english && splitSentences(body.replace(/\n+/g, ' ')).length >= 3) {
    signoff = 'Best regards';
  }
  const closing = signoff
    ? [`${signoff.replace(/[,.!]+$/, '')},`, ...(sender ? [sender] : tail)].join('\n')
    : '';
  return [greeting, body, closing].filter(Boolean).join('\n\n');
}
