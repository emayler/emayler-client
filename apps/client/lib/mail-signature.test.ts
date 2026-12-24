import { it, expect } from 'vitest';
import { signatureHtml } from './mail-signature';
it('inserts signatures as plain text, preserving line breaks', () => {
  expect(signatureHtml(' A & B\n<img>')).toBe('<p>A &amp; B<br>&lt;img&gt;</p>');
  expect(signatureHtml(' ')).toBe('');
});
