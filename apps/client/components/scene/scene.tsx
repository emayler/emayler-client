import { useId, type CSSProperties } from 'react';
import './scene.css';

// The dusk landscape behind the first-run screens, the same drawing as the web app's
// . The ridges go by at their own depth;
// reduced motion holds them still.

const W = 1600;
const H = 400;
const RIDGES = 5;
const ROW = Array.from({ length: RIDGES }, (_, i) => i);
// How jagged they are, and the number the outlines grow from.
const ROUGH = 0.46;
const SEED = 11;

type Ridge = { body: string; edge: string; shade: string };
type Line = ReadonlyArray<readonly [x: number, y: number]>;
const drawn = new Map<number, Ridge>();
const clamp = (n: number) => Math.min(1, Math.max(0, n));

function drawRidge(index: number): Ridge {
  const made = drawn.get(index);
  if (made) return made;
  let seed = SEED * 7919 + index * 104729;
  const random = () => {
    seed = (seed * 1664525 + 1013904223) >>> 0;
    return seed / 4294967296;
  };
  // Peaks and valleys take turns, unevenly spaced, so no ridge comes out flat
  // or regular.
  const ends = 8;
  let points: Array<[x: number, p: number]> = Array.from({ length: ends + 1 }, (_, i) => [
    i === 0 || i === ends ? i / ends : (i + (random() - 0.5) * 0.7) / ends,
    i % 2 === index % 2 ? 0.58 + random() * 0.42 : 0.1 + random() * 0.34,
  ]);
  // The same height at both ends: the picture repeats as it goes by.
  points[ends]![1] = points[0]![1];
  // Halve every gap and nudge its middle: the usual way to draw mountains.
  for (let step = 0, size = 0.26; step < 6; step++, size *= ROUGH) {
    points = points.flatMap(([x, p], i) => {
      const next = points[i + 1];
      return next ? [[x, p], [(x + next[0]) / 2, (p + next[1]) / 2 + (random() - 0.5) * size]] : [[x, p]];
    });
  }
  const xy = points.map(([x, p]) => [x * W, (1 - clamp(p)) * H * 0.6] as const);
  const line = (list: Line) => list.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join('L');
  const edge = `M${line(xy)}`;
  const body = `M0 ${H}L${line(xy)}L${W} ${H}Z`;
  const ridge = { body, edge, shade: shadeOf(xy, random) };
  drawn.set(index, ridge);
  return ridge;
}

// The sun is to the right, so every slope that faces left is in shade: from
// the ridge line down to a spine that wanders away from the peak. Smaller spurs
// break up the lit side the same way.
function shadeOf(xy: Line, random: () => number): string {
  const last = xy.length - 1;
  const reach = Math.max(8, Math.round(last / 26));
  const peaks = xy.flatMap(([, y], i) => {
    const near = xy.slice(Math.max(0, i - reach), i + reach + 1);
    return i > 0 && i < last && near.every(([, other], k) => other > y || (other === y && k >= Math.min(i, reach))) ? [i] : [];
  });
  const lowest = (from: number, to: number) => {
    let at = from;
    for (let i = from; i <= to; i++) if (xy[i]![1] > xy[at]![1]) at = i;
    return at;
  };
  let d = '';
  const face = (from: number, to: number, deep: number, lean: number) => {
    const [fx, fy] = xy[from]!;
    const [tx, ty] = xy[to]!;
    const steps = 9;
    const ex = tx + lean;
    const ey = ty + deep;
    const wander = (ax: number, ay: number, bx: number, by: number, size: number) => Array.from({ length: steps }, (_, k) => {
      const t = (k + 1) / steps;
      const bend = (random() - 0.5) * size * (1 - t * 0.4);
      return [Math.min(W, Math.max(0, ax + (bx - ax) * t + bend)), ay + (by - ay) * t] as const;
    });
    const path = [...xy.slice(from, to + 1), ...wander(tx, ty, ex, ey, 26), ...wander(ex, ey, fx, fy, 14)];
    d += `M${path.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join('L')}Z`;
  };
  peaks.forEach((peak, n) => {
    const from = lowest(n ? peaks[n - 1]! : 0, peak);
    const to = lowest(peak, peaks[n + 1] ?? last);
    const drop = xy[from]![1] - xy[peak]![1];
    const wide = xy[peak]![0] - xy[from]![0];
    if (drop < 8) return;
    face(from, peak, drop * 1.1 + 70, wide * (random() * 0.5 - 0.35));
    for (const share of [0.3, 0.62]) {
      const at = Math.round(peak + (to - peak) * (share + random() * 0.12));
      const back = Math.max(peak, at - Math.round((to - peak) * 0.16));
      if (at - back > 2) face(back, at, 40 + random() * 60, 6 + random() * 22);
    }
  });
  return d;
}

export function Scene() {
  const id = useId();
  return (
    <div className="scene" aria-hidden="true">
      <span className="land-stars" />
      <span className="land-sun" />
      <span className="land-clouds" />
      {ROW.map((i) => {
        const ridge = drawRidge(i);
        return [
          <span key={i} className="land-ridge" style={{ '--i': i } as CSSProperties}>
            <svg viewBox={`0 0 ${W * 2} ${H}`} preserveAspectRatio="none">
              <defs>
                <linearGradient id={`${id}${i}`} x1="0" y1="0" x2="0" y2="1">
                  <stop offset="0" stopColor={`color-mix(in srgb, var(--r${i + 1}) ${76 + i * 5}%, var(--sun))`} />
                  <stop offset="0.35" stopColor={`var(--r${i + 1})`} />
                  <stop offset="0.9" stopColor={`color-mix(in srgb, var(--r${i + 1}) ${34 + i * 13}%, var(--haze))`} />
                </linearGradient>
                <linearGradient id={`${id}${i}s`} gradientUnits="userSpaceOnUse" x1="0" y1={H * 0.05} x2="0" y2={H * 0.8}>
                  <stop offset="0" stopColor={`color-mix(in srgb, var(--r${i + 1}) 25%, var(--r${Math.min(5, i + 3)}))`} stopOpacity={0.62} />
                  <stop offset="1" stopColor={`var(--r${i + 1})`} stopOpacity={0} />
                </linearGradient>
                <g id={`${id}${i}g`}>
                  <path d={ridge.body} fill={`url(#${id}${i})`} />
                  <path d={ridge.shade} fill={`url(#${id}${i}s)`} />
                  <path className="land-edge" d={ridge.edge} />
                </g>
              </defs>
              {/* Twice over, so it can go by forever without a seam. */}
              <use href={`#${id}${i}g`} />
              <use href={`#${id}${i}g`} x={W} />
            </svg>
          </span>,
          // Mist lies in the valleys between them.
          i === 1 || i === 3 ? <span key={`mist${i}`} className="land-mist" style={{ '--i': i } as CSSProperties} /> : null,
        ];
      })}
    </div>
  );
}
