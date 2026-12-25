/**
 * Words that mean "I attached a file", for OpenMayl's locales. Matched as whole
 * words (Unicode-aware) except for scripts written without spaces.
 */
const WORDS = [
  // English
  'attachment', 'attachments', 'attached', 'attaching', 'enclosed', 'see the file', 'see the files',
  // Spanish / Catalan / Portuguese
  'adjunto', 'adjunta', 'adjuntos', 'adjuntas', 'adjuntado', 'adjunté', 'archivo adjunto', 'archivos adjuntos',
  'adjunt', 'adjunts', 'adjuntat', 'adjuntem', 'fitxer adjunt',
  'anexo', 'anexos', 'anexado', 'anexei', 'em anexo', 'segue em anexo',
  // French
  'pièce jointe', 'pièces jointes', 'ci-joint', 'ci-jointe', 'ci-jointes', 'en pièce jointe', 'joint', 'jointe', 'jointes',
  // German / Dutch
  'anhang', 'anhänge', 'angehängt', 'anbei', 'beigefügt', 'im anhang',
  'bijlage', 'bijlagen', 'bijgevoegd', 'bijgevoegde', 'in de bijlage',
  // Russian / Polish / Czech / Latvian / Hungarian / Turkish / Vietnamese
  'вложение', 'вложении', 'вложения', 'вложил', 'вложила', 'прикрепил', 'прикрепила', 'прикреплен', 'прикреплено', 'прикреплены', 'приложил', 'приложила', 'приложено',
  'załącznik', 'załączniku', 'załączniki', 'załączam', 'w załączeniu', 'dołączam', 'dołączony',
  'příloha', 'přílohu', 'přílohy', 'příloze', 'přikládám', 'přiloženo',
  'pielikums', 'pielikumā', 'pielikumu', 'pievienoju', 'pievienots', 'pievienota',
  'melléklet', 'mellékletben', 'mellékelt', 'csatolmány', 'csatoltam', 'csatolva',
  'ekte', 'ekli', 'ekler', 'ekledim', 'ek dosya', 'ekteki',
  'đính kèm', 'tệp đính kèm', 'tập tin đính kèm',
  // Hindi / Arabic / Persian
  'संलग्न', 'अटैचमेंट', 'अटैच', 'संलग्नक',
  'مرفق', 'مرفقات', 'المرفق', 'أرفقت', 'مرفقة', 'مرفقا',
  'پیوست', 'ضمیمه', 'پیوست شده', 'ضمیمه شده',
];

/** CJK text has no word boundaries: matched as plain substrings. */
const SUBSTRINGS = ['添付', '附件', '附上', '附檔', '附档', '隨附', '随附', '첨부'];

const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const spaced = (text: string) => escape(text).replace(/\s+/g, '\\s+');

const WORD_RE = new RegExp(
  `(?<![\\p{L}\\p{N}_])(?:${WORDS.map(spaced).join('|')})(?![\\p{L}\\p{N}_])`,
  'iu',
);
const SUBSTRING_RE = new RegExp(SUBSTRINGS.map(escape).join('|'), 'u');

/** True when plain text says something is attached. */
export function mentionsAttachment(text: string): boolean {
  if (!text) return false;
  return WORD_RE.test(text) || SUBSTRING_RE.test(text);
}

/**
 * The text of an editor document that the sender wrote: quoted replies and
 * forwarded history are dropped, so an old "see attached" in the thread
 * doesn't trigger the reminder.
 */
export function ownTextOfHtml(html: string): string {
  let text = html;
  // Innermost quote first, so nested quotes collapse completely.
  for (let guard = 0; guard < 20 && /<blockquote\b/i.test(text); guard++) {
    text = text.replace(/<blockquote\b(?:(?!<blockquote\b)[\s\S])*?<\/blockquote>/gi, ' ');
  }
  return text
    .replace(/<[^>]*>/g, ' ')
    .replace(/&nbsp;/gi, ' ')
    .replace(/&amp;/gi, '&')
    .replace(/&lt;/gi, '<')
    .replace(/&gt;/gi, '>')
    .replace(/&#39;|&apos;/gi, "'")
    .replace(/&quot;/gi, '"')
    .replace(/\s+/g, ' ')
    .trim();
}

/** Reminder needed: the text mentions an attachment and nothing is attached or forwarded. */
export function shouldWarnMissingAttachment(
  html: string,
  attachedCount: number,
  forwardedCount = 0,
): boolean {
  if (attachedCount > 0 || forwardedCount > 0) return false;
  return mentionsAttachment(ownTextOfHtml(html));
}
