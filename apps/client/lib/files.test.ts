import { describe, expect, it, vi } from 'vitest';
import { Parser } from '@/lib/dav/test-xml';
import { davEntries, dryveEntries, freeName, goodName, SHARED } from './files';

vi.stubGlobal('DOMParser', Parser);

const at = '2026-12-01T00:00:00.000Z';
const file = (id: string, over = {}) => ({ id, name: `${id}.txt`, bytes: 1, updated_at: at, folder_id: null as string | null, mine: true, trashed: false, scan: 'clean', ...over });
const folder = (id: string, over = {}) => ({ id, name: id, parent_id: null as string | null, updated_at: at, trashed: false, ...over });

describe('Dryve', () => {
  const listing = {
    owner: 'usr', can_create_links: true,
    folders: [folder('b'), folder('a', { parent_id: 'b' }), folder('gone', { trashed: true })],
    files: [file('top'), file('in', { folder_id: 'a' }), file('lost', { folder_id: 'missing' }), file('theirs', { mine: false }), file('bin', { trashed: true }), file('bad', { scan: 'blocked' })],
  };
  const names = (where: string | null) => dryveEntries(listing, where, 'Shared').map((e) => e.id);
  it('puts folders first and what others shared in a place of its own', () => {
    expect(names(null)).toEqual([SHARED, 'b', 'lost', 'top']);
    expect(names('b')).toEqual(['a']);
    expect(names('a')).toEqual(['in']);
    expect(names(SHARED)).toEqual(['theirs']);
  });
  it('searches every folder', () => {
    expect(dryveEntries(listing, 'a', 'Shared', 'LOST').map((e) => e.id)).toEqual(['lost']);
    expect(dryveEntries(listing, null, 'Shared', 'gone')).toEqual([]);
  });
});

describe('WebDAV', () => {
  const row = (href: string, props: string) => `<D:response><D:href>${href}</D:href><D:propstat><D:prop>${props}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>`;
  it('reads a listing, whatever host the server thinks it has', () => {
    const body = `<D:multistatus xmlns:D="DAV:">${[
      row('/dav/My%20files/', '<D:resourcetype><D:collection/></D:resourcetype>'),
      row('http://10.0.0.2/dav/My%20files/%C3%A9t%C3%A9.pdf', '<D:resourcetype/><D:getcontentlength>12</D:getcontentlength><D:getlastmodified>Tue, 01 Dec 2026 00:00:00 GMT</D:getlastmodified>'),
      row('/dav/My%20files/Sub', '<D:resourcetype><D:collection/></D:resourcetype>'),
      row('/dav/My%20files/.DS_Store', '<D:resourcetype/>'),
    ].join('')}</D:multistatus>`;
    expect(davEntries(body, 'https://cloud.example/dav/My%20files/')).toEqual([
      { id: 'https://cloud.example/dav/My%20files/Sub/', name: 'Sub', folder: true, bytes: 0, at: null, mine: true },
      { id: 'https://cloud.example/dav/My%20files/%C3%A9t%C3%A9.pdf', name: 'été.pdf', folder: false, bytes: 12, at, mine: true },
    ]);
  });
});

it('never reuses a name and refuses unusable ones', () => {
  expect(freeName('a.pdf', new Set())).toBe('a.pdf');
  expect(freeName('A.pdf', new Set(['a.pdf', 'a 2.pdf']))).toBe('A 3.pdf');
  expect(freeName('LICENSE', new Set(['license']))).toBe('LICENSE 2');
  expect(goodName(' New ')).toBe('New');
  for (const bad of ['', '..', 'a/b', 'a\\b', 'x'.repeat(121)]) expect(() => goodName(bad)).toThrow('bad_name');
});
