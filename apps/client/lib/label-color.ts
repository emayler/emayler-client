/**
 * One readable colour for a label's dot. Mail servers send a pale background
 * with dark text; the dot takes whichever of the two has the most colour.
 */
export function labelDot(color?: { backgroundColor?: string; textColor?: string } | null) {
  const best = [color?.backgroundColor, color?.textColor]
    .filter((value): value is string => /^#[0-9a-f]{6}$/i.test(value ?? ''))
    .map((value) => {
      const [r = 0, g = 0, b = 0] = [1, 3, 5].map((i) => parseInt(value.slice(i, i + 2), 16));
      return { value, chroma: Math.max(r, g, b) - Math.min(r, g, b) };
    })
    .sort((a, b) => b.chroma - a.chroma)[0];
  return best && best.chroma > 24 ? best.value : 'var(--muted-foreground)';
}
