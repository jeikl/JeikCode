/**
 * Cloudflare Pages Function: /releases/*
 *
 * 严格白名单镜像（仅限 jeikl/JeikCode 仓库发布产物，防滥用、防路径穿越）：
 *   1. 优先从绑定的 Cloudflare R2 (`env.RELEASES_BUCKET`) 读取（近 10 个版本零出站流量费）
 *   2. R2 未绑定或未命中（例如更早的历史版本）时，流式回源 GitHub Releases（跟完 302 重定向）
 */

const GITHUB_RELEASES_BASE = 'https://github.com/jeikl/JeikCode/releases';

const TAG_RE = /^v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const LATEST_FILE_RE = /^(?:latest\.json|desktop-updater\.json)$/;
const ASSET_FILE_RE =
  /^(?:latest\.json|desktop-updater\.json|jeikcode-v[0-9A-Za-z._-]+(?:\.exe)?|JeikCode\.Desktop_[0-9A-Za-z._-]+(?:\.exe|\.dmg|\.deb|\.AppImage|\.app\.tar\.gz|\.zsync|\.sig))$/;

function resolveAllowedTarget(rawSegments) {
  const parts = Array.isArray(rawSegments)
    ? rawSegments.filter(Boolean)
    : typeof rawSegments === 'string'
      ? rawSegments.split('/').filter(Boolean)
      : [];

  for (const seg of parts) {
    if (seg === '.' || seg === '..' || seg.includes('\\')) return null;
  }

  if (parts.length === 3 && parts[0] === 'latest' && parts[1] === 'download') {
    const filename = parts[2];
    if (!LATEST_FILE_RE.test(filename)) return null;
    return {
      r2Key: `latest/download/${filename}`,
      upstreamUrl: `${GITHUB_RELEASES_BASE}/latest/download/${filename}`,
      cacheControl: 'public, max-age=60',
      edgeTtl: 60,
      isManifest: true,
      isDesktopUpdater: filename === 'desktop-updater.json',
      tag: null,
    };
  }

  if (parts.length === 3 && parts[0] === 'download') {
    const [, tag, filename] = parts;
    if (!TAG_RE.test(tag) || !ASSET_FILE_RE.test(filename)) return null;
    const isManifest = LATEST_FILE_RE.test(filename);
    return {
      r2Key: `download/${tag}/${filename}`,
      upstreamUrl: `${GITHUB_RELEASES_BASE}/download/${tag}/${filename}`,
      cacheControl: isManifest
        ? 'public, max-age=300'
        : 'public, max-age=31536000, immutable',
      edgeTtl: isManifest ? 300 : 86400 * 30,
      isManifest,
      isDesktopUpdater: filename === 'desktop-updater.json',
      tag,
    };
  }

  return null;
}

function rewriteDesktopUpdaterJson(rawText, origin, tagHint) {
  try {
    const parsed = JSON.parse(rawText);
    const resolvedTag = tagHint || (parsed.version ? (String(parsed.version).startsWith('v') ? parsed.version : `v${parsed.version}`) : '');
    if (!resolvedTag) return rawText;
    const base = `${origin}/releases/download/${resolvedTag}`;
    if (parsed.installers && typeof parsed.installers === 'object') {
      for (const entry of Object.values(parsed.installers)) {
        if (entry && typeof entry === 'object' && typeof entry.filename === 'string' && entry.filename) {
          entry.url = `${base}/${entry.filename}`;
        }
      }
    }
    if (parsed.platforms && typeof parsed.platforms === 'object') {
      for (const plat of Object.values(parsed.platforms)) {
        if (plat && typeof plat === 'object' && typeof plat.url === 'string') {
          const fname = plat.url.split('/').pop();
          if (fname) plat.url = `${base}/${fname}`;
        }
      }
    }
    return `${JSON.stringify(parsed, null, 2)}\n`;
  } catch {
    return rawText;
  }
}

function contentTypeFor(key, isManifest) {
  if (isManifest) return 'application/json; charset=utf-8';
  if (key.endsWith('.sig') || key.endsWith('.zsync')) return 'text/plain; charset=utf-8';
  return 'application/octet-stream';
}

async function tryServeFromR2(bucket, request, target) {
  if (!bucket) return null;

  if (request.method === 'HEAD') {
    const headObj = await bucket.head(target.r2Key);
    if (!headObj) return null;
    const headers = new Headers();
    headObj.writeHttpMetadata(headers);
    headers.set('Content-Type', headers.get('Content-Type') || contentTypeFor(target.r2Key, target.isManifest));
    headers.set('Content-Length', String(headObj.size));
    headers.set('Accept-Ranges', 'bytes');
    headers.set('Cache-Control', target.cacheControl);
    headers.set('ETag', headObj.httpEtag);
    headers.set('X-JeikCode-Source', 'r2');
    return new Response(null, { status: 200, headers });
  }

  const rangeHeader = request.headers.get('range');
  const obj = await bucket.get(target.r2Key, rangeHeader ? { range: request.headers } : undefined);
  if (!obj) return null;

  const headers = new Headers();
  obj.writeHttpMetadata(headers);
  headers.set('Content-Type', headers.get('Content-Type') || contentTypeFor(target.r2Key, target.isManifest));
  headers.set('Accept-Ranges', 'bytes');
  headers.set('Cache-Control', target.cacheControl);
  headers.set('ETag', obj.httpEtag);
  headers.set('X-JeikCode-Source', 'r2');

  if (obj.range && typeof obj.range.offset === 'number' && typeof obj.range.length === 'number') {
    const end = obj.range.offset + obj.range.length - 1;
    headers.set('Content-Range', `bytes ${obj.range.offset}-${end}/${obj.size}`);
    headers.set('Content-Length', String(obj.range.length));
    return new Response(obj.body, { status: 206, headers });
  }

  headers.set('Content-Length', String(obj.size));
  return new Response(obj.body, { status: 200, headers });
}

export async function onRequest(context) {
  const { request, env, params } = context;
  if (request.method !== 'GET' && request.method !== 'HEAD') {
    return new Response('Method Not Allowed', { status: 405 });
  }

  const target = resolveAllowedTarget(params.path);
  if (!target) {
    return new Response('Forbidden', { status: 403 });
  }

  const origin = new URL(request.url).origin;
  const r2Response = await tryServeFromR2(env && env.RELEASES_BUCKET, request, target);
  if (r2Response) {
    if (target.isDesktopUpdater && request.method === 'GET') {
      const rewritten = rewriteDesktopUpdaterJson(await r2Response.text(), origin, target.tag);
      const h = new Headers(r2Response.headers);
      h.delete('content-length');
      return new Response(rewritten, { status: r2Response.status, headers: h });
    }
    return r2Response;
  }

  const upstreamHeaders = new Headers({
    'User-Agent': 'JeikCode-Cloudflare-Mirror',
  });
  const range = request.headers.get('range');
  if (range) upstreamHeaders.set('Range', range);

  const upstream = await fetch(target.upstreamUrl, {
    method: request.method,
    headers: upstreamHeaders,
    redirect: 'follow',
    cf: { cacheTtl: target.edgeTtl, cacheEverything: true },
  });

  const headers = new Headers(upstream.headers);
  headers.set('Cache-Control', target.cacheControl);
  headers.set('X-JeikCode-Source', 'github-relay');
  headers.delete('set-cookie');

  if (target.isDesktopUpdater && upstream.ok && request.method === 'GET') {
    const rewritten = rewriteDesktopUpdaterJson(await upstream.text(), origin, target.tag);
    headers.delete('content-length');
    return new Response(rewritten, { status: upstream.status, headers });
  }

  return new Response(request.method === 'HEAD' ? null : upstream.body, {
    status: upstream.status,
    headers,
  });
}
