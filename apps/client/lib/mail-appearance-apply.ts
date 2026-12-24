import { appearanceSchema, defaultAppearance, type MailAppearance } from '@emayl/contract';
import { accents, rowHeight } from './mail-appearance';

/**
 * Appearance application, split from lib/mail-appearance.ts because it pulls
 * the contract's zod schema: the root providers only need `rowHeight` /
 * `accents` (list measurements) on the first-screen path, so this module is
 * loaded lazily there, while the appearance settings page imports it
 * statically on its own route.
 */
export function readAppearance(value: unknown) {
  if (!value) return defaultAppearance;
  return appearanceSchema.safeParse(value).data ?? defaultAppearance;
}

export function applyAppearance(value?: MailAppearance) {
  const root = document.documentElement;
  const {
    accent,
    listText,
    density,
    typeface,
    avatars,
    previews,
    dimRead,
    folderCounts,
    readerWidth,
    composeSide,
    composeSize,
  } = readAppearance(value);
  root.style.setProperty('--mail-accent', accents[accent]);
  root.style.setProperty(
    '--list-size',
    { standard: '14px', medium: '15px', large: '16px' }[listText],
  );
  root.style.setProperty('--row-height', rowHeight(density) + 'px');
  root.style.setProperty('--mobile-row-height', rowHeight(density, false) + 'px');
  Object.assign(root.dataset, {
    typeface,
    density,
    avatars,
    previews,
    dimRead,
    folderCounts,
    readerWidth,
    composeSide,
    composeSize,
  });
}
