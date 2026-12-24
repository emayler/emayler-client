import { describe, expect, it, vi } from 'vitest';
import {
  appearanceSchema,
  defaultAppearance,
  userSettingsSchema,
  defaultUserSettings,
} from '@emayl/contract';
import { accents, rowHeight } from './mail-appearance';
import { applyAppearance } from './mail-appearance-apply';

describe('mail appearance', () => {
  it('supports old profiles and safely fills missing or invalid options', () => {
    expect(userSettingsSchema.parse(defaultUserSettings).appearance).toBeUndefined();
    expect(appearanceSchema.parse({ density: 'tiny', accent: 'invalid', avatars: false })).toEqual({
      ...defaultAppearance,
      avatars: false,
    });
  });

  it('keeps accents saved under their old names', () => {
    expect(appearanceSchema.parse({ accent: 'teal' }).accent).toBe('mist');
    expect(appearanceSchema.parse({ accent: 'indigo' }).accent).toBe('blue');
  });

  it('matches list measurements to density and restores defaults', () => {
    const root = { dataset: {}, style: { setProperty: vi.fn() } };
    vi.stubGlobal('document', { documentElement: root });
    try {
      for (const density of ['compact', 'standard', 'roomy'] as const) {
        applyAppearance({ ...defaultAppearance, accent: 'mist', composeSide: 'left', density });
        expect(root.style.setProperty).toHaveBeenCalledWith(
          '--row-height',
          rowHeight(density) + 'px',
        );
        expect(root.style.setProperty).toHaveBeenCalledWith(
          '--mobile-row-height',
          rowHeight(density, false) + 'px',
        );
      }
      expect(root.dataset).toMatchObject({ composeSide: 'left', density: 'roomy' });
      applyAppearance();
      expect(root.dataset).toMatchObject({ composeSide: 'right', density: 'standard' });
      expect(root.style.setProperty).toHaveBeenCalledWith('--mail-accent', accents.blue);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
