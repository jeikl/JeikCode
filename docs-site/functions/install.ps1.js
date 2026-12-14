/**
 * Cloudflare Pages Function: /install.ps1
 *
 * 拉取官方 scripts/install.ps1，并在 param(...) 之后注入当前域名作为默认 $env:JEIKCODE_MIRROR。
 * 必须保持纯 UTF-8（无 BOM）：PowerShell 5.1 的 `irm ... | iex` 不会剥离 U+FEFF，
 * 若保留 BOM 或把语句插在 param(...) 之前会导致 `if` / `param` 命令识别失败。
 */

const UPSTREAM_INSTALL_PS1 =
  'https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1';
const MIRROR_MARKER = '# __JEIKCODE_MIRROR_DEFAULT__';

function injectDefaultMirror(raw, mirrorUrl) {
  const injectLine = `if (-not $env:JEIKCODE_MIRROR) { $env:JEIKCODE_MIRROR = "${mirrorUrl}" }`;
  if (raw.includes(MIRROR_MARKER)) {
    return raw.replace(MIRROR_MARKER, injectLine);
  }
  const paramBlockRe = /(\r?\nparam\s*\([\s\S]*?\r?\n\))/;
  if (paramBlockRe.test(raw)) {
    return raw.replace(paramBlockRe, `$1\r\n\r\n${injectLine}`);
  }
  const errPrefRe = /(\r?\n\$ErrorActionPreference\s*=)/;
  if (errPrefRe.test(raw)) {
    return raw.replace(errPrefRe, `\r\n${injectLine}$1`);
  }
  return `${injectLine}\r\n${raw}`;
}

export async function onRequest(context) {
  const { request } = context;
  if (request.method !== 'GET' && request.method !== 'HEAD') {
    return new Response('Method Not Allowed', { status: 405 });
  }

  const origin = new URL(request.url).origin;
  const upstream = await fetch(UPSTREAM_INSTALL_PS1, {
    headers: { 'User-Agent': 'JeikCode-Cloudflare-Relay' },
    cf: { cacheTtl: 60, cacheEverything: true },
  });

  if (!upstream.ok) {
    return new Response('Failed to load upstream install.ps1', { status: 502 });
  }

  const raw = (await upstream.text()).replace(/^\uFEFF/, '');
  const body = injectDefaultMirror(raw, `${origin}/releases`);

  const headers = new Headers({
    'Content-Type': 'text/plain; charset=utf-8',
    'Cache-Control': 'public, max-age=60',
    'X-JeikCode-Mirror': `${origin}/releases`,
  });

  if (request.method === 'HEAD') {
    return new Response(null, { status: 200, headers });
  }
  return new Response(body, { status: 200, headers });
}
