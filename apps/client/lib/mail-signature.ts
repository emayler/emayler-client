export function signatureHtml(value?: string) {
  const text = value?.trim();
  return text ? '<p>' + text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replace(/\r?\n/g, '<br>') + '</p>' : '';
}
