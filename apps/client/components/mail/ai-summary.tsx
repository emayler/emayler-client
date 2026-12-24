const bullet = /^(?:[-*•–]|\d+[.)])\s+/;
const subjectLike = /^\*{0,2}\s*(?:subject|re|fwd?|aw)\s*(?:\*{0,2}\s*[:：]\s*\*{0,2}|-\s+)/i;

function cleanLine(line: string): string {
  return line
    .replace(/^#{1,6}\s+/, '')
    .replace(/\*\*\*([^*]+)\*\*\*/g, '$1')
    .replace(/\*\*([^*]+)\*\*/g, '$1')
    .replace(/__([^_]+)__/g, '$1')
    .replace(/~~([^~]+)~~/g, '$1');
}

export function AISummary({ text }: { text: string }) {
  const lines = text
    .split(/\r?\n/)
    .map((line) => cleanLine(line.trim()))
    .filter(Boolean);
  if (lines[0] && subjectLike.test(lines[0])) lines.shift();
  const items: string[] = [];
  for (const line of lines) {
    if (bullet.test(line) || !items.length) items.push(line.replace(bullet, ''));
    else items[items.length - 1] += ' ' + line;
  }
  return (
    <div
      role="status"
      className="max-w-[80ch] select-text py-1 text-sm leading-relaxed [overflow-wrap:anywhere]"
    >
      {items.length <= 1 ? (
        <p>{items[0]}</p>
      ) : (
        <ul className="list-disc space-y-1.5 pl-5 marker:text-muted-foreground">
          {items.map((item, index) => (
            <li className="pl-1" key={index}>
              {item}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
