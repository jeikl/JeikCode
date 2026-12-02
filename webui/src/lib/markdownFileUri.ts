/** Accept only absolute, local file URIs; never resolve remote authorities. */
export function fileUriToPath(uri: string): string | null {
  if (!/^file:\/\//i.test(uri) || /[\u0000-\u0020\u007f\\?#]/.test(uri)) return null;
  const match = /^file:\/\/([^/]*)(\/.*)$/i.exec(uri);
  if (!match || (match[1] && match[1].toLowerCase() !== 'localhost')) return null;
  try {
    const url = new URL(uri);
    if (url.hostname && url.hostname.toLowerCase() !== 'localhost') return null;
    const path = decodeURIComponent(url.pathname);
    if (!path.startsWith('/') || /[\u0000-\u001f\u007f]/.test(path)) return null;
    return /^\/[a-z]:\//i.test(path) ? path.slice(1) : path;
  } catch {
    return null;
  }
}

/** Move file links into inert data before sanitizing; other URLs retain normal policy. */
export function preserveFileLinks(html: string): string {
  if (!/file:/i.test(html)) return html;
  const doc = new DOMParser().parseFromString(html, 'text/html');
  doc.querySelectorAll('a[href]').forEach((anchor) => {
    const href = anchor.getAttribute('href') || '';
    if (/^file:/i.test(href)) {
      anchor.removeAttribute('href');
      anchor.removeAttribute('target');
      anchor.removeAttribute('rel');
      if (fileUriToPath(href) !== null) {
        anchor.setAttribute('href', '#');
        anchor.setAttribute('data-file-uri', href);
      }
    }
  });
  return doc.body.innerHTML;
}
