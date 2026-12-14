/**
 * Cloudflare Pages Function: /install.ps1
 *
 * 拉取官方 scripts/install.ps1，注入当前域名作为默认 $env:JEIKCODE_MIRROR，
 * 并保留 UTF-8 BOM 以确保 Windows PowerShell 5.1 正常解析中文提示。
 */

const UPSTREAM_INSTALL_PS1 =
  'https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1';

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
  const injectLine = `if (-not $env:JEIKCODE_MIRROR) { $env:JEIKCODE_MIRROR = "${origin}/releases" }`;
  const body = `\uFEFF${injectLine}\r\n${raw}`;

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
