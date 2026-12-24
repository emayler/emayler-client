// Static ordered dither. One path keeps the empty state lightweight.
const threshold = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
const dots = Array.from({length: 52 * 36}, (_, i) => {
  const x = i % 52, y = Math.floor(i / 52);
  const radius = Math.hypot((x - 26) / 26, (y - 18) / 18);
  const wave = Math.sin(x / 9 + y / 6) * .14;
  return threshold[(y % 4) * 4 + x % 4] < (1 - radius + wave) * 15
    ? `M${x * 3} ${y * 3}h2v2h-2z` : '';
}).join('');
export function EmptyStateIcon({width, height}: {width:number; height:number}) {
  return <svg width={Math.min(width,156)} height={Math.min(height,108)} aria-hidden="true" viewBox="0 0 156 108">
    <path d={dots} fill="currentColor" opacity=".28" />
    <rect x="49" y="34" width="58" height="40" rx="6" className="fill-panelLight dark:fill-panelDark" stroke="currentColor" strokeWidth="2"/>
    <path d="m51 38 24 19q3 2 6 0l24-19" fill="none" stroke="currentColor" strokeLinejoin="round" strokeWidth="2"/>
  </svg>;
}
