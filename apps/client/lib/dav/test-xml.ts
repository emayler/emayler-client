// Node has no XML reader; this one covers what the sync code asks of it.
class El {
  children: El[] = [];
  text = '';
  constructor(readonly ns: string, readonly name: string, readonly attrs: Record<string, string>) {}
  get textContent(): string { return this.text + this.children.map((c) => c.textContent).join(''); }
  getAttribute(n: string) { return this.attrs[n] ?? null; }
  getElementsByTagNameNS(ns: string, name: string): El[] {
    return this.children.flatMap((c) => [...(c.ns === ns && c.name === name ? [c] : []), ...c.getElementsByTagNameNS(ns, name)]);
  }
}
export class Parser {
  parseFromString(xml: string) {
    const root = new El('', '', {});
    const spaces: Record<string, string> = {};
    const stack = [root];
    const plain = (s: string) => s.replace(/&#(\d+);/g, (_, n) => String.fromCharCode(Number(n))).replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&amp;/g, '&');
    for (const [, close, tag, attrs, self, text] of xml.replace(/<\?.*?\?>/, '').matchAll(/<(\/?)([\w:-]+)([^>]*?)(\/?)>|([^<]+)/g)) {
      if (text !== undefined) { stack.at(-1)!.text += plain(text); continue; }
      if (close) { stack.pop(); continue; }
      const found = Object.fromEntries([...attrs!.matchAll(/([\w:-]+)="([^"]*)"/g)].map((a) => [a[1]!, a[2]!]));
      for (const [k, v] of Object.entries(found)) if (k.startsWith('xmlns:')) spaces[k.slice(6)] = v;
      const [prefix, name] = tag!.split(':') as [string, string];
      const el = new El(spaces[prefix] ?? '', name, found);
      stack.at(-1)!.children.push(el);
      if (!self) stack.push(el);
    }
    return root;
  }
}
