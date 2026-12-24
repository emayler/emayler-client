const LABELS: Record<string, string> = {
  inbox: 'INBOX', sent: 'SENT', draft: 'DRAFT', spam: 'SPAM', bin: 'TRASH', archive: 'ARCHIVE',
};

/** `waiting` is syncStatus.downloading: folder labels, or `*` before the folders are known. */
export function stillDownloading(folder: string | undefined, waiting: string[] | undefined): boolean {
  const label = LABELS[folder ?? ''];
  return Boolean(label && waiting?.some((w) => w === '*' || w === label));
}
