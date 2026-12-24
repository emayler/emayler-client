import type { QueryClient } from '@tanstack/react-query';

export type Person = { email: string; name?: string };

/**
 * People in the mail this window has already loaded, for recipient suggestions.
 * ponytail: walks the query cache on focus; use a contacts table if mail stops being the source.
 */
export function knownPeople(queryClient: QueryClient): Person[] {
  const found = new Map<string, Person>();
  const seen = new Set<object>();
  const visit = (value: unknown) => {
    if (!value || typeof value !== 'object' || seen.has(value)) return;
    seen.add(value);
    const { email, name } = value as { email?: unknown; name?: unknown };
    if (typeof email === 'string' && email.includes('@')) {
      const key = email.toLowerCase();
      const known = typeof name === 'string' && name.trim() && name !== email ? name.trim() : undefined;
      if (!found.get(key)?.name) found.set(key, { email, name: known });
    }
    for (const child of Object.values(value)) visit(child);
  };
  for (const [, data] of queryClient.getQueriesData({ queryKey: [['mail']] })) visit(data);
  return [...found.values()];
}

/** Up to six matches: names and addresses that start with the text come first. */
export function suggestPeople(people: Person[], text: string, taken: string[]): Person[] {
  const query = text.trim().toLowerCase();
  if (!query) return [];
  const skip = new Set(taken.map((email) => email.toLowerCase()));
  const starts: Person[] = [];
  const contains: Person[] = [];
  for (const person of people) {
    const email = person.email.toLowerCase();
    const name = person.name?.toLowerCase() ?? '';
    if (skip.has(email) || email === query) continue;
    if (email.startsWith(query) || name.split(/\s+/).some((word) => word.startsWith(query))) starts.push(person);
    else if (email.includes(query) || name.includes(query)) contains.push(person);
  }
  return [...starts, ...contains].slice(0, 6);
}

/** Splits pasted text into addresses, keeping "Ann Smith <ann@example.com>" in one piece. */
export const splitAddresses = (text: string): string[] =>
  text
    .split(/[,;\n\r\t]+/)
    .flatMap((part) => (part.includes('<') ? [part] : part.split(/\s+/)))
    .map((part) => part.trim())
    .filter(Boolean);
