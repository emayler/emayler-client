import { describe, expect, it } from 'vitest';
import { mboxBytes } from '@/lib/original-email';
import { csvFile, fileText, readContactFile, vcfFile } from './contact-files';

const card = (...lines: string[]) => ['BEGIN:VCARD', ...lines, 'END:VCARD', ''].join('\r\n');
const only = (text: string) => readContactFile(text).cards[0]!;

describe('contact files', () => {
  it('keeps everything in a vCard 3.0 file and gives it an id', () => {
    const c = only(card('VERSION:3.0', 'FN:Ana Silva', 'item1.EMAIL;TYPE=WORK:ana@example.com', 'EMAIL:ana@home.example', 'PHOTO;ENCODING=b;TYPE=JPEG:AAAA'));
    expect(c).toMatchObject({ name: 'Ana Silva', address: 'ana@example.com' });
    expect(c.uid).toBeTruthy();
    expect(c.text).toContain('EMAIL:ana@home.example');
    expect(c.text).toContain('PHOTO;ENCODING=b;TYPE=JPEG:AAAA');
  });

  it('reads old phone files, with split quoted text', () => {
    const c = only(card('VERSION:2.1', 'N;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:M=C3=BCller;J=', '=C3=B6rg;;;', 'TEL;CELL;PREF:+49 170 1', 'TEL;HOME:030 2'));
    expect(c).toMatchObject({ name: 'Jörg Müller', phone: '+49 170 1' });
    expect(c.text).toContain('TEL;TYPE=HOME:030 2');
    expect(c.text).toContain('VERSION:3.0');
  });

  it('reads vCard 4.0', () => {
    const c = only(card('VERSION:4.0', 'KIND:individual', 'FN:Ana', 'TEL;VALUE=uri;TYPE="voice,home":tel:+1-555', 'EMAIL;PREF=1:ana@example.com', 'PHOTO:data:image/jpeg;base64,QUJD'));
    expect(c).toMatchObject({ phone: '+1-555', address: 'ana@example.com' });
    expect(c.text).toContain('PHOTO;ENCODING=b;TYPE=JPEG:QUJD');
    expect(c.text).not.toContain('KIND');
  });

  it('counts what it cannot read, and refuses a file with nothing in it', () => {
    expect(readContactFile(card('VERSION:3.0', 'FN:Ana') + card('VERSION:3.0', 'KIND:group', 'FN:Team')).unread).toBe(1);
    expect(() => readContactFile('hello')).toThrow();
    expect(() => readContactFile('a,b\n1,2')).toThrow();
  });

  it('reads Google and Outlook tables', () => {
    const google = only('First Name,Last Name,Organization Name,Birthday,Notes,E-mail 1 - Label,E-mail 1 - Value,Phone 1 - Label,Phone 1 - Value\r\nAna,Silva,"Studio, Ltd",1990-04-23,"two\nlines",* ,a@example.com ::: b@example.com,Mobile,+1 555');
    expect(google).toMatchObject({ name: 'Ana Silva', organization: 'Studio, Ltd', birthday: '1990-04-23', notes: 'two\nlines', address: 'a@example.com', phone: '+1 555' });
    expect(google.text).toContain('EMAIL:b@example.com');
    const outlook = only('"First Name";"Last Name";"E-mail Address";"E-mail 2 Address";"Mobile Phone";"Home Phone"\r\n"Jo";"Li";"jo@example.com";"";"555";"556"');
    expect(outlook).toMatchObject({ name: 'Jo Li', phone: '555' });
    expect(outlook.text).toContain('TEL:556');
  });

  it('writes files it can read back', () => {
    const c = only(card('VERSION:3.0', 'UID:u1', 'FN:=SUM(A1)', 'EMAIL:x@example.com', 'TEL:+1 555', 'NOTE:a\\, "b"\\nc'));
    const csv = csvFile([c]);
    expect(csv).toContain("'=SUM(A1)");
    expect(csv).toContain(',+1 555,');
    expect(only(csv)).toMatchObject({ name: '=SUM(A1)', phone: '+1 555', notes: 'a, "b"\nc' });
    expect(readContactFile(vcfFile([c.text, c.text])).cards).toHaveLength(2);
  });

  it('reads files that are not UTF-8', async () => {
    expect(await fileText(new Blob([new Uint8Array([0x4a, 0xf6])]))).toBe('Jö');
    expect(await fileText(new Blob([new Uint8Array([0xff, 0xfe, 0x4a, 0])]))).toBe('J');
  });

  it('keeps saved conversations apart, byte for byte', () => {
    const raw = btoa('Subject: x\r\n\r\nFrom here\xe9\r\n');
    const text = new TextDecoder('latin1').decode(mboxBytes([{ raw, date: new Date(0) }, { raw, date: new Date(0) }]));
    expect(text).toBe('From openmayl Thu Jan 01 00:00:00 1970\nSubject: x\n\n>From here\xe9\n\n'.repeat(2));
  });
});
