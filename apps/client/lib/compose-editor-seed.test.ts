import { describe, expect, it } from 'vitest';
import { shouldSeedEditorContent } from './compose-editor-seed';

describe('shouldSeedEditorContent', () => {
  it('seeds restored content into an empty editor', () => {
    expect(shouldSeedEditorContent(null, '<p>draft body</p>', '')).toBe(true);
  });

  it('does not reseed the same value', () => {
    expect(shouldSeedEditorContent('<p>draft body</p>', '<p>draft body</p>', '')).toBe(false);
  });

  it('never overwrites text the user already typed', () => {
    expect(shouldSeedEditorContent(null, '<p>draft body</p>', 'typed by user')).toBe(false);
  });

  it('skips empty or missing restored content', () => {
    expect(shouldSeedEditorContent(null, '', '')).toBe(false);
    expect(shouldSeedEditorContent(null, null, '')).toBe(false);
    expect(shouldSeedEditorContent(null, undefined, '')).toBe(false);
  });

  it('seeds when the editor only holds whitespace', () => {
    expect(shouldSeedEditorContent('old', '<p>new</p>', '  \n ')).toBe(true);
  });
});
