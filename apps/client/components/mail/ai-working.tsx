export function Working({ label }: { label: string }) {
  return (
    <span role="status" className="inline-flex items-center gap-2">
      <span className="ai-wave" aria-hidden="true">
        {[0, 1, 2, 3, 4].map((i) => (
          <i key={i} style={{ animationDelay: (i - 5) * 105 + 'ms' }} />
        ))}
      </span>
      {label}
    </span>
  );
}
