// Browser-only stand-in for the native side of Files: a small Dryve and a small
// WebDAV server, so the demo runs the real client code.
import { mockCommand } from './dav';

interface Item { id: string; name: string; parent: string | null; folder: boolean; bytes: number; days: number; mine: boolean; trashed?: boolean; data?: Uint8Array }
const item = (id: string, name: string, parent: string | null, bytes: number, days: number, mine = true): Item => ({ id, name, parent, folder: id.startsWith('dir'), bytes, days, mine });
const dryve: Item[] = [
  item('dir_1', 'Winter catalogue', null, 0, 1), item('dir_2', 'Invoices', null, 0, 6), item('dir_3', 'Covers', 'dir_1', 0, 2),
  item('fil_1', 'Print schedule.pdf', null, 248_000, 0), item('fil_2', 'North room.jpg', null, 3_420_000, 2), item('fil_3', 'Price list 2027.csv', null, 18_400, 9),
  item('fil_4', 'Layout v4.pdf', 'dir_1', 8_900_000, 1), item('fil_5', 'Cobalt.png', 'dir_3', 1_900_000, 2), item('fil_6', 'December.pdf', 'dir_2', 92_000, 6),
  item('fil_7', 'Studio film.mov', null, 640_000_000, 12), item('fil_8', 'Contract, signed.pdf', null, 310_000, 4, false),
];
const HOME = 'https://cloud.example.com/remote.php/webdav/';
const cloud: Item[] = [
  item('dir_a', 'Photos', null, 0, 3), item('dir_b', 'Recipes', null, 0, 20), item('fil_a', 'House plan.pdf', null, 1_240_000, 5), item('fil_b', 'Ridge hike.jpg', 'dir_a', 2_800_000, 3),
];
let servers: { id: string; url: string; username: string }[] = [];
let next = 100;
const when = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString();
const waiting = new Map<string, { item: Item; pieces: Uint8Array[] }>();

function picture(name: string): Uint8Array {
  const canvas = document.createElement('canvas');
  Object.assign(canvas, { width: 1200, height: 800 });
  const c = canvas.getContext('2d')!;
  const sky = c.createLinearGradient(0, 0, 0, 800);
  sky.addColorStop(0, name.includes('Cobalt') ? '#1d3f8f' : '#8fa6bd');
  sky.addColorStop(1, '#dfe6ea');
  c.fillStyle = sky;
  c.fillRect(0, 0, 1200, 800);
  for (let layer = 0; layer < 4; layer++) {
    c.fillStyle = `rgb(${70 - layer * 14}, ${92 - layer * 16}, ${116 - layer * 18})`;
    c.beginPath();
    c.moveTo(0, 800);
    for (let x = 0; x <= 1200; x += 20) c.lineTo(x, 400 + layer * 95 - Math.sin(x / (150 - layer * 20) + layer * 2) * 60);
    c.lineTo(1200, 800);
    c.fill();
  }
  return Uint8Array.from(atob(canvas.toDataURL('image/jpeg').split(',')[1]!), (ch) => ch.charCodeAt(0));
}

function mockDryve(method: string, path: string, body: Record<string, unknown>): unknown {
  if (path === 'dryve') {
    return {
      owner: 'usr_demo', can_create_links: true,
      folders: dryve.filter((i) => i.folder).map((i) => ({ id: i.id, name: i.name, parent_id: i.parent, updated_at: when(i.days), trashed: !!i.trashed })),
      files: dryve.filter((i) => !i.folder).map((i) => ({ id: i.id, name: i.name, bytes: i.bytes, updated_at: when(i.days), folder_id: i.parent, mine: i.mine, trashed: !!i.trashed, scan: 'clean' })),
    };
  }
  if (path === 'file-folders') {
    if (dryve.some((i) => i.folder && !i.trashed && i.parent === body.parent_id && i.name.toLowerCase() === String(body.name).toLowerCase())) throw 'folder_name_taken';
    dryve.push(item(`dir_${++next}`, String(body.name), body.parent_id as string | null, 0, 0));
    return null;
  }
  if (path === 'files/uploads') {
    const id = `fil_${++next}`;
    waiting.set(id, { item: item(id, String(body.name), (body.folder_id as string) ?? null, Number(body.bytes), 0), pieces: [] });
    return { file_id: id, part_bytes: 16 * 1024 * 1024, parts: Math.ceil(Number(body.bytes) / (16 * 1024 * 1024)) };
  }
  const [, id, action] = path.replace('files/uploads/', 'files/').split('/');
  if (action === 'finish') {
    const up = waiting.get(id!)!;
    waiting.delete(id!);
    dryve.push({ ...up.item, data: up.pieces[0] });
    return null;
  }
  const it = dryve.find((i) => i.id === id);
  if (!it) throw 'not_found';
  if (method === 'PATCH') {
    if (body.name) it.name = String(body.name);
    if ('folder_id' in body || 'parent_id' in body) it.parent = (body.folder_id ?? body.parent_id ?? null) as string | null;
  }
  if (action === 'trash') it.trashed = true;
  if (action === 'restore') it.trashed = false;
  return action === 'share' ? { url: `https://files.emayler.com/f/demo-${it.id}`, expires_at: when(-30) } : null;
}

const pathOf = (i: Item): string => (i.parent ? pathOf(cloud.find((p) => p.id === i.parent)!) : HOME) + encodeURIComponent(i.name) + (i.folder ? '/' : '');
const cloudAt = (url: string) => cloud.find((i) => pathOf(i).replace(/\/$/, '') === url.replace(/\/$/, ''));
const parentOf = (url: string) => cloudAt(new URL(url.endsWith('/') ? '..' : '.', url).href)?.id ?? null;
const nameOf = (url: string) => decodeURIComponent(url.split('/').filter(Boolean).pop()!);

function mockWebdav({ method, url, to, trial }: { method: string; url: string; to?: string; trial?: { password: string } }) {
  const reply = (status: number, body = '') => ({ status, location: null, body });
  if (trial?.password === 'wrong') return reply(401);
  if (method === 'PROPFIND') {
    if (!url.startsWith(HOME)) return reply(405);
    const here = cloudAt(url)?.id ?? null;
    const row = (href: string, i?: Item) => `<d:response><d:href>${new URL(href).pathname}</d:href><d:propstat><d:prop>${i && !i.folder ? `<d:resourcetype/><d:getcontentlength>${i.bytes}</d:getcontentlength>` : '<d:resourcetype><d:collection/></d:resourcetype>'}${i ? `<d:getlastmodified>${new Date(when(i.days)).toUTCString()}</d:getlastmodified>` : ''}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>`;
    return reply(207, `<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">${row(url)}${cloud.filter((i) => i.parent === here).map((i) => row(pathOf(i), i)).join('')}</d:multistatus>`);
  }
  if (method === 'MKCOL') {
    if (cloudAt(url)) return reply(405);
    cloud.push(item(`dir_${++next}`, nameOf(url), parentOf(url), 0, 0));
    return reply(201);
  }
  const it = cloudAt(url);
  if (!it) return reply(404);
  if (method === 'DELETE') cloud.splice(cloud.indexOf(it), 1);
  if (method === 'MOVE') {
    if (cloudAt(to!)) return reply(412);
    const parent = parentOf(to!);
    Object.assign(it, { name: nameOf(to!), parent });
  }
  return reply(204);
}

export async function mockFiles(command: string, args: Record<string, unknown>): Promise<unknown> {
  if (command === 'dryve') return mockDryve(String(args.method), String(args.path), (args.body ?? {}) as Record<string, unknown>);
  if (command === 'webdav_servers') return servers;
  if (command === 'webdav_request') return mockWebdav(args.request as Parameters<typeof mockWebdav>[0]);
  if (command === 'webdav_connect') {
    const trial = args.trial as { url: string; username: string };
    servers = [{ id: 'demo', ...trial }];
    return 'demo';
  }
  if (command === 'webdav_disconnect') return (servers = []);
  if (command === 'files_save') return args.name;
  if (command === 'files_open') {
    const { id, url } = args.source as { id?: string; url?: string };
    const it = id ? dryve.find((i) => i.id === id)! : cloudAt(url!)!;
    return (it.data ?? (/\.(png|jpe?g)$/i.test(it.name) ? picture(it.name) : new Uint8Array(64))).slice().buffer;
  }
  return mockCommand(command, args);
}

export async function mockBytes(command: string, headers: Record<string, string>, bytes: Uint8Array): Promise<number> {
  await new Promise((resolve) => setTimeout(resolve, 150));
  if (command === 'dryve_part') waiting.get(headers.file!)?.pieces.push(bytes);
  else if (headers.step === 'start') waiting.set(headers.upload!, { item: item(`fil_${++next}`, nameOf(headers.url!), parentOf(headers.url!), Number(headers.size), 0), pieces: [] });
  else if (headers.step === 'piece') waiting.get(headers.upload!)?.pieces.push(bytes);
  else {
    const up = waiting.get(headers.upload!);
    waiting.delete(headers.upload!);
    if (headers.step === 'end' && up) cloud.push({ ...up.item, data: up.pieces[0] });
    return 201;
  }
  return 0;
}
