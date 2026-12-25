import { saveBlob } from '@/lib/save-blob';

/** The bytes of a message as `mail.getOriginal` sends them. */
export const originalBytes = (raw: string) => Uint8Array.from(atob(raw), (c) => c.charCodeAt(0));

const fileName = (subject: string) =>
  // eslint-disable-next-line no-control-regex
  subject.replace(/[/\\:*?"<>|\x00-\x1f]+/g, ' ').replace(/^[\s.]+/, '').trim().slice(0, 100) || 'email';

/** Several messages in one mailbox file, which Apple Mail and Thunderbird open. */
export function mboxBytes(messages: { raw: string; date: Date }[]): Uint8Array<ArrayBuffer> {
  // One character per byte throughout, so no message is re-encoded.
  const text = messages.map(({ raw, date }) => {
    const [day, d, month, year, time] = date.toUTCString().replace(',', '').split(' ');
    const body = atob(raw).replace(/\r\n/g, '\n').replace(/^(>*From )/gm, '>$1');
    return `From openmayl ${day} ${month} ${d} ${time} ${year}\n${body.replace(/\n*$/, '\n\n')}`;
  }).join('');
  return Uint8Array.from(text, (c) => c.charCodeAt(0));
}

export function saveOriginals(subject: string, messages: { raw: string; date: Date }[]) {
  const one = messages.length === 1;
  saveBlob(
    new Blob([one ? originalBytes(messages[0]!.raw) : mboxBytes(messages)], { type: one ? 'message/rfc822' : 'application/mbox' }),
    `${fileName(subject)}.${one ? 'eml' : 'mbox'}`,
  );
}
