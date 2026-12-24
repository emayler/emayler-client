import { describe, expect, it } from 'vitest';
import { mentionsAttachment, ownTextOfHtml, shouldWarnMissingAttachment } from './attachment-reminder';

describe('mentionsAttachment', () => {
  it.each([
    'Please see the attachment.',
    'I attached the report',
    'Attached is the invoice',
    'Te envío el archivo adjunto',
    'Ci-joint la facture',
    'Voir la pièce jointe',
    'Anbei die Unterlagen',
    'Im Anhang finden Sie',
    'Segue em anexo',
    'Zie de bijlage',
    'Во вложении договор',
    'Прикрепил файл',
    'W załączeniu faktura',
    'Posílám přílohu',
    'Pielikumā ir līgums',
    'Mellékelten a számla — mellékelt fájl',
    'Faturayı ekledim: ekte',
    'Tệp đính kèm bên dưới',
    '添付ファイルをご確認ください',
    '请查看附件',
    '첨부 파일을 확인해 주세요',
    'مرفق الملف',
    'فایل پیوست شده است',
    'संलग्न फ़ाइल देखें',
  ])('detects %s', (text) => expect(mentionsAttachment(text)).toBe(true));

  it.each([
    '',
    'Looking forward to the meeting',
    'The attacher is broken',
    'Reattachment of the cable',
  ])('ignores %j', (text) => {
    expect(mentionsAttachment(text)).toBe(false);
  });

  it('does not match inside longer words', () => {
    expect(mentionsAttachment('unattached')).toBe(false);
    expect(mentionsAttachment('jointure')).toBe(false);
  });
});

describe('shouldWarnMissingAttachment', () => {
  const html = '<p>Hi, see attached.</p>';
  it('warns when mentioned and nothing attached', () => expect(shouldWarnMissingAttachment(html, 0)).toBe(true));
  it('does not warn with an attachment or a forwarded one', () => {
    expect(shouldWarnMissingAttachment(html, 1)).toBe(false);
    expect(shouldWarnMissingAttachment(html, 0, 2)).toBe(false);
  });
  it('ignores quoted reply history', () => {
    const quoted = '<p>Thanks!</p><blockquote><p>Please find the attachment</p></blockquote>';
    expect(ownTextOfHtml(quoted)).toBe('Thanks!');
    expect(shouldWarnMissingAttachment(quoted, 0)).toBe(false);
    const nested = '<p>ok</p><blockquote>a<blockquote>see attached</blockquote></blockquote>';
    expect(ownTextOfHtml(nested)).toBe('ok');
  });
});
