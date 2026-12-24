const NON_FOLDER_MAIL_SEGMENTS = new Set(['compose', 'create', 'unified']);

/** Returns the folder segment for /mail/:folder routes (null for other routes). */
export function folderFromMailPathname(pathname: string | undefined | null): string | undefined {
  if (!pathname) return undefined;
  const match = /^\/mail\/([^/]+)\/?$/.exec(pathname);
  if (!match?.[1]) return undefined;
  let segment = match[1];
  try {
    segment = decodeURIComponent(segment);
  } catch {
    // keep raw segment
  }
  if (NON_FOLDER_MAIL_SEGMENTS.has(segment)) return undefined;
  return segment;
}
