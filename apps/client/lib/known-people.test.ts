import { QueryClient } from '@tanstack/react-query';
import { describe, expect, it } from 'vitest';
import { knownPeople, splitAddresses, suggestPeople } from './known-people';

describe('recipient suggestions', () => {
  it('collects people from loaded mail once, preferring the entry with a name', () => {
    const client = new QueryClient();
    client.setQueryData([['mail', 'get'], { id: 1 }], {
      messages: [
        { sender: { email: 'ann@forma.studio' }, to: [{ email: 'Bo@x.com', name: 'Bo' }] },
        { sender: { email: 'ANN@forma.studio', name: 'Ann Smith' } },
      ],
    });
    client.setQueryData([['settings', 'get']], { email: 'me@x.com' });
    expect(knownPeople(client)).toEqual([
      { email: 'ANN@forma.studio', name: 'Ann Smith' },
      { email: 'Bo@x.com', name: 'Bo' },
    ]);
  });

  it('ranks beginnings first and leaves out people already added', () => {
    const people = [{ email: 'joanne@x.com' }, { email: 'a@x.com', name: 'Mia Anders' }, { email: 'ann@x.com' }];
    expect(suggestPeople(people, 'an', ['ann@x.com']).map((p) => p.email)).toEqual(['a@x.com', 'joanne@x.com']);
    expect(suggestPeople(people, ' ', [])).toEqual([]);
  });

  it('keeps a display name with its address when pasting', () => {
    expect(splitAddresses('Ann Smith <ann@x.com>, bo@x.com cy@x.com;\n')).toEqual([
      'Ann Smith <ann@x.com>',
      'bo@x.com',
      'cy@x.com',
    ]);
  });
});
