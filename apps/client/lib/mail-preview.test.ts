import { it, expect } from 'vitest';
import { mailPreview } from './mail-preview';

it('does not repeat sender titles or show HTML as the snippet', () => {
  expect(mailPreview({title: 'Alice', body: '<img>'}).text).toBe('');
  expect(mailPreview({snippet: '  Hello  ', hasAttachment: true})).toEqual({text:'Hello',attached:true});
});
