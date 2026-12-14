/**
 * Cloudflare Pages Function: /install.sh
 *
 * 拉取官方 scripts/install.sh，并在顶部注入当前域名作为默认 JEIKCODE_MIRROR，
 * 让用户只需 `curl -fsSL https://jeikcode.top/install.sh | sh` 即可全程走镜像加速。
 */

const UPSTREAM_INSTALL_SH =
  'https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh';

export async function onRequest(context) {
  const { request } = context;
  if (request.method !== 'GET' && request.method !== 'HEAD') {
    return new Response('Method Not Allowed', { status: 405 });
  }

  const origin = new URL(request.url).origin;
  const upstream = await fetch(UPSTREAM_INSTALL_SH, {
    headers: { 'User-Agent': 'JeikCode-Cloudflare-Relay' },
    cf: { cacheTtl: 60, cacheEverything: true },
  });

  if (!upstream.ok) {
    return new Response('Failed to load upstream install.sh', { status: 502 });
  }

  const raw = await upstream.text();
  const mirrorSnippet = [
    `JEIKCODE_MIRROR="\${JEIKCODE_MIRROR:-${origin}/releases}"`,
    'export JEIKCODE_MIRROR',
  ].join('\n');

  const injected = raw.includes('\nset -eu\n')
    ? raw.replace('\nset -eu\n', `\nset -eu\n\n${mirrorSnippet}\n`)
    : `${mirrorSnippet}\n${raw}`;

  const headers = new Headers({
    'Content-Type': 'text/x-shellscript; charset=utf-8',
    'Cache-Control': 'public, max-age=60',
    'X-JeikCode-Mirror': `${origin}/releases`,
  });

  if (request.method === 'HEAD') {
    return new Response(null, { status: 200, headers });
  }
  return new Response(injected, { status: 200, headers });
}
