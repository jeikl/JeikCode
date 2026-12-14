#!/usr/bin/env node
/**
 * Sync release assets to Cloudflare R2 and prune older versions so storage
 * stays within the free tier (default: keep latest 10 versions).
 *
 * Usage:
 *   node scripts/sync-r2.js --tag vX.Y.Z --dir r2-stage [--keep 10]
 *
 * Required env:
 *   R2_ACCOUNT_ID
 *   R2_ACCESS_KEY_ID
 *   R2_SECRET_ACCESS_KEY
 * Optional env:
 *   R2_BUCKET (default: jeikcode-releases)
 */
'use strict';

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { compareSemVer } = require('./bump-version');

function sha256Hex(data) {
  return crypto.createHash('sha256').update(data).digest('hex');
}

function hmacSha256(key, data) {
  return crypto.createHmac('sha256', key).update(data).digest();
}

function encodeRfc3986(str) {
  return encodeURIComponent(str).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
}

function canonicalUriFromKey(bucket, key) {
  const parts = [bucket, ...String(key).split('/').filter(Boolean)].map(encodeRfc3986);
  return `/${parts.join('/')}`;
}

function signS3Request({
  method,
  host,
  canonicalUri,
  query = {},
  body = Buffer.alloc(0),
  contentType = '',
  accessKeyId,
  secretAccessKey,
  now = new Date(),
}) {
  const iso = now.toISOString().replace(/[:-]|\.\d{3}/g, '');
  const amzDate = iso;
  const dateStamp = iso.slice(0, 8);
  const region = 'auto';
  const service = 's3';

  const payloadHash = sha256Hex(body);
  const sortedQuery = Object.keys(query)
    .sort()
    .map((k) => `${encodeRfc3986(k)}=${encodeRfc3986(query[k])}`)
    .join('&');

  const headersMap = {
    host,
    'x-amz-content-sha256': payloadHash,
    'x-amz-date': amzDate,
  };
  if (contentType) {
    headersMap['content-type'] = contentType;
  }

  const signedHeaderNames = Object.keys(headersMap).sort();
  const canonicalHeaders = signedHeaderNames.map((k) => `${k}:${headersMap[k]}\n`).join('');
  const signedHeaders = signedHeaderNames.join(';');

  const canonicalRequest = [
    method,
    canonicalUri,
    sortedQuery,
    canonicalHeaders,
    signedHeaders,
    payloadHash,
  ].join('\n');

  const scope = `${dateStamp}/${region}/${service}/aws4_request`;
  const stringToSign = [
    'AWS4-HMAC-SHA256',
    amzDate,
    scope,
    sha256Hex(canonicalRequest),
  ].join('\n');

  const kDate = hmacSha256(`AWS4${secretAccessKey}`, dateStamp);
  const kRegion = hmacSha256(kDate, region);
  const kService = hmacSha256(kRegion, service);
  const kSigning = hmacSha256(kService, 'aws4_request');
  const signature = crypto.createHmac('sha256', kSigning).update(stringToSign).digest('hex');

  const authorization =
    `AWS4-HMAC-SHA256 Credential=${accessKeyId}/${scope}, SignedHeaders=${signedHeaders}, Signature=${signature}`;

  const url = `https://${host}${canonicalUri}${sortedQuery ? `?${sortedQuery}` : ''}`;
  const outHeaders = {
    ...headersMap,
    Authorization: authorization,
  };
  delete outHeaders.host;

  return { url, headers: outHeaders };
}

function contentTypeForFile(filename) {
  if (filename.endsWith('.json')) return 'application/json; charset=utf-8';
  if (filename.endsWith('.sig') || filename.endsWith('.zsync')) return 'text/plain; charset=utf-8';
  return 'application/octet-stream';
}

function parseCommonPrefixes(xml) {
  const prefixes = [];
  for (const match of String(xml).matchAll(/<CommonPrefixes>\s*<Prefix>([^<]+)<\/Prefix>\s*<\/CommonPrefixes>/g)) {
    prefixes.push(match[1]);
  }
  return prefixes;
}

function parseObjectKeys(xml) {
  const keys = [];
  for (const match of String(xml).matchAll(/<Contents>[\s\S]*?<Key>([^<]+)<\/Key>[\s\S]*?<\/Contents>/g)) {
    keys.push(match[1]);
  }
  const truncated = /<IsTruncated>true<\/IsTruncated>/.test(String(xml));
  const tokenMatch = String(xml).match(/<NextContinuationToken>([^<]+)<\/NextContinuationToken>/);
  return {
    keys,
    truncated,
    nextToken: tokenMatch ? tokenMatch[1] : '',
  };
}

function isBetaTag(tag) {
  return String(tag).includes('-');
}

function selectTagsToPrune(tags, { keepStable = 4, keepBeta = 6 } = {}, currentTag = '') {
  const valid = [...new Set(tags.filter((t) => /^v\d+\.\d+\.\d+/.test(t)))];
  if (currentTag && !valid.includes(currentTag)) valid.push(currentTag);
  valid.sort((a, b) => compareSemVer(b, a));

  const stable = valid.filter((t) => !isBetaTag(t));
  const beta = valid.filter((t) => isBetaTag(t));

  const kept = new Set([
    ...stable.slice(0, Math.max(1, Number(keepStable) || 4)),
    ...beta.slice(0, Math.max(0, Number(keepBeta) ?? 6)),
  ]);
  if (currentTag) kept.add(currentTag);
  return valid.filter((tag) => !kept.has(tag));
}

async function s3Request(cfg, { method, key = '', query = {}, body = Buffer.alloc(0), contentType = '' }) {
  const canonicalUri = key ? canonicalUriFromKey(cfg.bucket, key) : `/${encodeRfc3986(cfg.bucket)}`;
  const { url, headers } = signS3Request({
    method,
    host: cfg.host,
    canonicalUri,
    query,
    body,
    contentType,
    accessKeyId: cfg.accessKeyId,
    secretAccessKey: cfg.secretAccessKey,
  });
  const resp = await fetch(url, {
    method,
    headers,
    body: method === 'GET' || method === 'HEAD' || method === 'DELETE' ? undefined : body,
  });
  if (!resp.ok) {
    const errText = await resp.text().catch(() => '');
    throw new Error(`R2 ${method} ${canonicalUri} failed (${resp.status}): ${errText.slice(0, 300)}`);
  }
  return resp;
}

async function putFile(cfg, key, filePath) {
  const body = fs.readFileSync(filePath);
  await s3Request(cfg, {
    method: 'PUT',
    key,
    body,
    contentType: contentTypeForFile(path.basename(filePath)),
  });
  console.log(`Uploaded ${key} (${body.length} bytes)`);
}

async function listReleaseTags(cfg) {
  const resp = await s3Request(cfg, {
    method: 'GET',
    query: { 'list-type': '2', prefix: 'download/', delimiter: '/' },
  });
  const xml = await resp.text();
  return parseCommonPrefixes(xml)
    .map((p) => p.replace(/^download\//, '').replace(/\/$/, ''))
    .filter(Boolean);
}

async function listObjectsWithPrefix(cfg, prefix) {
  const allKeys = [];
  let token = '';
  for (;;) {
    const query = { 'list-type': '2', prefix };
    if (token) query['continuation-token'] = token;
    const resp = await s3Request(cfg, { method: 'GET', query });
    const parsed = parseObjectKeys(await resp.text());
    allKeys.push(...parsed.keys);
    if (!parsed.truncated || !parsed.nextToken) break;
    token = parsed.nextToken;
  }
  return allKeys;
}

async function deletePrefix(cfg, prefix) {
  const keys = await listObjectsWithPrefix(cfg, prefix);
  for (const key of keys) {
    await s3Request(cfg, { method: 'DELETE', key });
  }
  return keys.length;
}

async function syncReleaseToR2({ tag, dir, keepStable = 4, keepBeta = 6, cfg }) {
  const stageDir = path.resolve(dir);
  if (!fs.existsSync(stageDir)) {
    throw new Error(`Stage directory does not exist: ${stageDir}`);
  }
  const files = fs
    .readdirSync(stageDir, { withFileTypes: true })
    .filter((e) => e.isFile())
    .map((e) => e.name)
    .sort();

  if (files.length === 0) {
    throw new Error(`No files found in ${stageDir}`);
  }

  for (const name of files) {
    await putFile(cfg, `download/${tag}/${name}`, path.join(stageDir, name));
  }

  const isStable = !String(tag).includes('-');
  if (isStable) {
    for (const manifestName of ['latest.json', 'desktop-updater.json']) {
      const full = path.join(stageDir, manifestName);
      if (fs.existsSync(full)) {
        await putFile(cfg, `latest/download/${manifestName}`, full);
      }
    }
  }

  const existingTags = await listReleaseTags(cfg);
  const toPrune = selectTagsToPrune(existingTags, { keepStable, keepBeta }, tag);
  for (const oldTag of toPrune) {
    const deleted = await deletePrefix(cfg, `download/${oldTag}/`);
    console.log(`Pruned ${oldTag} (${deleted} object(s))`);
  }
  console.log(
    `R2 sync complete: tag=${tag}, uploaded=${files.length}, pruned=${toPrune.length}, keepStable=${keepStable}, keepBeta=${keepBeta}`,
  );
}

function parseArgs(argv) {
  const out = { tag: process.env.TAG_NAME || '', dir: 'r2-stage', keepStable: 4, keepBeta: 6 };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--tag') out.tag = argv[++i];
    else if (arg === '--dir') out.dir = argv[++i];
    else if (arg === '--keep-stable') out.keepStable = Number(argv[++i]);
    else if (arg === '--keep-beta') out.keepBeta = Number(argv[++i]);
  }
  return out;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (!args.tag) {
    console.error(
      'Usage: node scripts/sync-r2.js --tag vX.Y.Z --dir r2-stage [--keep-stable 4] [--keep-beta 6]',
    );
    process.exit(1);
  }
  const accountId = (process.env.R2_ACCOUNT_ID || '').trim();
  const accessKeyId = (process.env.R2_ACCESS_KEY_ID || '').trim();
  const secretAccessKey = (process.env.R2_SECRET_ACCESS_KEY || '').trim();
  const bucket = (process.env.R2_BUCKET || 'jeikcode-releases').trim();

  if (!accountId || !accessKeyId || !secretAccessKey) {
    console.error('Missing R2 credentials (R2_ACCOUNT_ID, R2_ACCESS_KEY_ID, R2_SECRET_ACCESS_KEY).');
    process.exit(1);
  }

  await syncReleaseToR2({
    tag: args.tag,
    dir: args.dir,
    keepStable: args.keepStable,
    keepBeta: args.keepBeta,
    cfg: {
      bucket,
      host: `${accountId}.r2.cloudflarestorage.com`,
      accessKeyId,
      secretAccessKey,
    },
  });
}

module.exports = {
  signS3Request,
  canonicalUriFromKey,
  contentTypeForFile,
  parseCommonPrefixes,
  parseObjectKeys,
  selectTagsToPrune,
  syncReleaseToR2,
};

if (require.main === module) {
  main().catch((err) => {
    console.error(err.message || err);
    process.exit(1);
  });
}
