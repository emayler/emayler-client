export function mailPreview(value: unknown) {
  const row = value as { snippet?: unknown; hasAttachment?: boolean } | null;
  return {
    text: typeof row?.snippet === 'string' ? row.snippet.trim() : '',
    attached: row?.hasAttachment === true,
  };
}
