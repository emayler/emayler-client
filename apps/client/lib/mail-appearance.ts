import type { MailAppearance } from '@emayl/contract';

/** Each accent has a light and a dark step in globals.css. */
export const accents = Object.fromEntries(
  (['blue', 'graphite', 'slate', 'mist', 'green', 'orange', 'violet'] as const).map((name) => [
    name,
    `var(--accent-${name})`,
  ]),
) as Record<MailAppearance['accent'], string>;

export function rowHeight(density: MailAppearance['density'] = 'standard', desktop = true) {
  return { compact: 56, standard: desktop ? 66 : 65, roomy: 80 }[density];
}
