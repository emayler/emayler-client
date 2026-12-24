import { describe, expect, it } from 'vitest';
import { labelDot } from './label-color';

describe('labelDot', () => {
  it('takes the stronger of the two colours, or a neutral one', () => {
    expect(labelDot({ backgroundColor: '#dbeafe', textColor: '#1e40af' })).toBe('#1e40af');
    expect(labelDot({ backgroundColor: '#205dad', textColor: '#ffffff' })).toBe('#205dad');
    expect(labelDot({ backgroundColor: '#eeeeee', textColor: '#222222' })).toBe('var(--muted-foreground)');
    expect(labelDot()).toBe('var(--muted-foreground)');
  });
});
