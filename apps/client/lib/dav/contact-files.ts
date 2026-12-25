// Contact files other apps make and read: vCard (.vcf) and CSV.
import { CalendarError, foldLine } from './ics';
import { readDavContact, writeDavContact, type DavContact } from './resource';

/** One contact from a file, as the text an address book keeps. */
export interface Card extends DavContact { text: string }

/** Text of a file, whatever a spreadsheet or an old phone saved it as. */
export async function fileText(file: Blob): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  if (bytes[0] === 0xff && bytes[1] === 0xfe) return new TextDecoder('utf-16le').decode(bytes);
  if (bytes[0] === 0xfe && bytes[1] === 0xff) return new TextDecoder('utf-16be').decode(bytes);
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    return new TextDecoder('windows-1252').decode(bytes);
  }
}

/** The contacts in a file, and how many entries could not be read. */
export function readContactFile(text: string): { cards: Card[]; unread: number } {
  const blocks = text.match(/^BEGIN:VCARD[^\S\n]*$[\s\S]*?^END:VCARD[^\S\n]*$/gim);
  const tries = blocks ? blocks.map((b) => () => cardFromVcf(b)) : csvRows(text);
  const cards: Card[] = [];
  let unread = 0;
  for (const read of tries) {
    try { cards.push(read()); } catch { unread++; }
  }
  if (cards.length === 0) throw new CalendarError('contacts_unreadable', 'No contacts in this file.');
  return { cards, unread };
}

const finish = (text: string): Card => ({ ...readDavContact(text), text });

// --- vCard ----------------------------------------------------------------------

function unquote(value: string, charset: string): string {
  const bytes: number[] = [];
  for (let i = 0; i < value.length; i++) {
    const hex = value[i] === '=' ? /^[0-9a-f]{2}/i.exec(value.slice(i + 1))?.[0] : undefined;
    if (hex) { bytes.push(parseInt(hex, 16)); i += 2; } else bytes.push(...new TextEncoder().encode(value[i]!));
  }
  let decoder: TextDecoder;
  try { decoder = new TextDecoder(charset); } catch { decoder = new TextDecoder(); }
  return decoder.decode(new Uint8Array(bytes)).replace(/\r?\n/g, '\\n');
}

// Address books keep vCard 3.0. Versions 2.1 and 4.0 say the same things a
// little differently, so their lines are rewritten and nothing is dropped.
function toVersion3(line: string): string {
  const at = line.search(/:(?=(?:[^"]*"[^"]*")*[^"]*$)/);
  if (at < 0) return line;
  const [name = '', ...params] = line.slice(0, at).split(';');
  let value = line.slice(at + 1);
  const kept: string[] = [];
  let charset = 'utf-8';
  let quoted = false;
  for (const p of params) {
    const [key = '', raw] = p.split('=');
    const v = (raw ?? key).replace(/"/g, '');
    const k = raw === undefined ? '' : key.toUpperCase();
    if (/^quoted-printable$/i.test(v)) quoted = true;
    else if (k === 'CHARSET') charset = v;
    else if (/^base64$/i.test(v)) kept.push('ENCODING=b');
    else if (k === 'PREF') kept.push('TYPE=PREF');
    else if (k === 'VALUE' && /^uri$/i.test(v)) continue;
    else kept.push(k ? p : `TYPE=${v}`);
  }
  if (quoted) value = unquote(value, charset);
  const picture = /^data:image\/(\w+);base64,(.+)$/i.exec(value);
  if (picture) {
    kept.push('ENCODING=b', `TYPE=${picture[1]!.toUpperCase()}`);
    value = picture[2]!;
  }
  if (/^(?:.+\.)?TEL$/i.test(name)) value = value.replace(/^tel:/i, '');
  return `${[name, ...kept].join(';')}:${value}`;
}

function cardFromVcf(block: string): Card {
  let text = block.replace(/\r\n?/g, '\n');
  const version = /^VERSION:(.*)$/im.exec(text)?.[1]?.trim();
  if (version !== '3.0') {
    // In 2.1 a quoted-printable line that goes on ends in "=".
    text = text.replace(/^[^\n:]*QUOTED-PRINTABLE[^\n:]*:(?:[^\n]*=\n)*[^\n]*/gim, (l) => l.replace(/=\n/g, ''));
  }
  let lines = text.replace(/\n[ \t]/g, '').split('\n').map((l) => l.trimEnd()).filter(Boolean).slice(1, -1);
  if (version !== '3.0') lines = lines.filter((l) => !/^(VERSION|KIND):/i.test(l) || /^KIND:group$/i.test(l)).map(toVersion3);
  else lines = lines.filter((l) => !/^VERSION:/i.test(l));
  const draft = readDavContact(['BEGIN:VCARD', ...lines, 'END:VCARD'].join('\r\n'));
  if (!lines.some((l) => /^FN[;:]./i.test(l))) {
    lines = [`FN:${escapeText(draft.name)}`, ...lines.filter((l) => !/^FN[;:]/i.test(l))];
  }
  if (!draft.uid) lines = [`UID:${crypto.randomUUID()}`, ...lines.filter((l) => !/^UID[;:]/i.test(l))];
  return finish(`${['BEGIN:VCARD', 'VERSION:3.0', ...lines, 'END:VCARD'].map(foldLine).join('\r\n')}\r\n`);
}

const escapeText = (v: string) => v.replace(/\r\n?/g, '\n').replace(/[\\,;]/g, '\\$&').replace(/\n/g, '\\n');

/** One file with every contact, photos and extra addresses included. */
export const vcfFile = (texts: string[]): string => texts.map((t) => `${t.trimEnd()}\r\n`).join('');

// --- CSV ------------------------------------------------------------------------

function parseCsv(text: string): string[][] {
  const src = text.replace(/^\uFEFF/, '');
  // Excel separates with semicolons where the comma is the decimal sign.
  const first = src.slice(0, src.search(/[\r\n]|$/));
  const by = [',', ';', '\t'].reduce((a, b) => (first.split(b).length > first.split(a).length ? b : a));
  const rows: string[][] = [];
  let row: string[] = [];
  let field = '';
  let quoted = false;
  const endRow = () => {
    row.push(field);
    if (row.some((f) => f.trim())) rows.push(row);
    row = [];
    field = '';
  };
  for (let i = 0; i < src.length; i++) {
    const ch = src[i]!;
    if (quoted) {
      if (ch !== '"') field += ch;
      else if (src[i + 1] === '"') { field += '"'; i++; } else quoted = false;
    } else if (ch === '"' && field === '') quoted = true;
    else if (ch === by) { row.push(field); field = ''; }
    else if (ch === '\n' || ch === '\r') {
      if (ch === '\r' && src[i + 1] === '\n') i++;
      endRow();
    } else field += ch;
  }
  endRow();
  return rows;
}

// The headings Google, Outlook and Emayler write, and the plain ones.
const COLUMNS = {
  email: /^(?:e-?mail(?: \d)?(?: address| - value)?|(?:primary|secondary|home|work) e-?mail)$/,
  phone: /^(?:(?:mobile|home|business|work|other|primary|cell) )?phone(?: number)?(?: \d)?(?: - value)?$|^(?:mobile|telephone|tel)$/,
  name: /^(?:name|full name|display name)$/,
  first: /^(?:first|given) name$/,
  middle: /^(?:middle|additional) name$/,
  last: /^(?:last|family) name$|^surname$/,
  organization: /^(?:organization|company)(?: name)?$|^organization 1 - name$/,
  birthday: /^birthday$/,
  notes: /^notes?$/,
};

function csvRows(text: string): (() => Card)[] {
  const [head = [], ...rows] = parseCsv(text);
  const heads = head.map((h) => h.trim().toLowerCase());
  const at = Object.fromEntries(Object.entries(COLUMNS).map(([key, re]) => [key, heads.flatMap((h, i) => (re.test(h) ? [i] : []))])) as Record<keyof typeof COLUMNS, number[]>;
  if (!at.email.length && !at.phone.length) return [];
  return rows.map((row) => () => {
    // Google keeps several values in one cell, with ::: between them. A leading
    // apostrophe only tells a spreadsheet that the cell is text.
    const all = (key: keyof typeof COLUMNS) => [...new Set(at[key].flatMap((i) => (row[i] ?? '').split(' ::: ')).map((v) => v.trim().replace(/^'(?=[=+\-@])/, '')).filter(Boolean))];
    const one = (key: keyof typeof COLUMNS) => all(key)[0] ?? '';
    const emails = all('email').filter((e) => /^[^\s@<>,;]+@[^\s@<>,;]+\.[^\s@<>,;]+$/.test(e));
    const phones = all('phone');
    const name = one('name') || [one('first'), one('middle'), one('last')].filter(Boolean).join(' ');
    const organization = one('organization');
    if (!name && !emails.length && !phones.length && !organization) throw new CalendarError('contacts_unreadable', 'Empty row.');
    // ponytail: only year-first birthdays; 03/04/1990 means two different days.
    const birthday = /^\d{4}-\d{2}-\d{2}$/.test(one('birthday')) ? one('birthday') : null;
    const made = writeDavContact({
      uid: crypto.randomUUID(), name: name || organization || emails[0] || phones[0]!, address: emails[0] ?? null,
      organization, phone: phones[0] ?? '', notes: one('notes'), birthday,
    }, null);
    const more = [...emails.slice(1).map((e) => `EMAIL:${e}`), ...phones.slice(1).map((p) => `TEL:${escapeText(p)}`)];
    return finish(made.replace(/END:VCARD/, () => [...more.map(foldLine), 'END:VCARD'].join('\r\n')));
  });
}

// A spreadsheet runs a cell that starts with one of these as a formula. A plain
// phone number is left alone, so other apps can read it.
const cell = (v: string) => {
  const safe = /^\s*[=+\-@]/.test(v) && !/^\+[\d\s().-]+$/.test(v) ? `'${v}` : v;
  return /[",\r\n]/.test(safe) ? `"${safe.replace(/"/g, '""')}"` : safe;
};

export const csvFile = (contacts: DavContact[]): string =>
  `\uFEFF${[['Name', 'Email', 'Organization', 'Phone', 'Birthday', 'Notes'], ...contacts.map((c) => [c.name, c.address ?? '', c.organization, c.phone, c.birthday ?? '', c.notes])]
    .map((row) => row.map(cell).join(',')).join('\r\n')}\r\n`;
