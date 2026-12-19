#!/usr/bin/env node
/**
 * 校验 notifications/ 公告目录的结构与完整性。
 * 用法：node scripts/check-notifications.mjs
 */
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const dir = join(root, 'notifications');
const MAX_MD_BYTES = 512 * 1024;
const LOCALE_FILE_RE = /^[A-Za-z0-9][A-Za-z0-9._-]*\.md$/;
const ID_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,79}$/;

const errors = [];
const fail = (msg) => errors.push(msg);

function main() {
  let manifest;
  try {
    manifest = JSON.parse(readFileSync(join(dir, 'manifest.json'), 'utf8'));
  } catch (err) {
    console.error(`无法解析 notifications/manifest.json: ${err.message}`);
    process.exit(1);
  }

  if (manifest.schema !== 1) fail('schema 必须为 1');
  if (!Number.isInteger(manifest.version) || manifest.version <= 0) {
    fail('version 必须为正整数');
  }
  if (typeof manifest.id !== 'string' || !ID_RE.test(manifest.id)) {
    fail('id 必须是非空的字母/数字/._- 字符串');
  }
  if (typeof manifest.updated_at !== 'string' || Number.isNaN(Date.parse(manifest.updated_at))) {
    fail('updated_at 必须是合法的 RFC 3339 时间字符串');
  }
  if (typeof manifest.default_locale !== 'string' || !manifest.default_locale.trim()) {
    fail('default_locale 不能为空');
  }
  if (!manifest.title || typeof manifest.title !== 'object' || Array.isArray(manifest.title)) {
    fail('title 必须是语言到标题的对象');
  }
  if (!manifest.locales || typeof manifest.locales !== 'object' || Array.isArray(manifest.locales)) {
    fail('locales 必须是语言到文件信息的对象');
  }
  if (errors.length > 0) return;

  const locales = Object.keys(manifest.locales);
  if (locales.length === 0) fail('locales 不能为空');
  if (!locales.includes(manifest.default_locale)) {
    fail(`default_locale "${manifest.default_locale}" 未出现在 locales 中`);
  }

  for (const locale of locales) {
    const entry = manifest.locales[locale];
    const title = manifest.title?.[locale];
    if (typeof title !== 'string' || !title.trim()) {
      fail(`title.${locale} 缺失或为空`);
    }
    if (!entry || typeof entry.file !== 'string' || !LOCALE_FILE_RE.test(entry.file)) {
      fail(`locales.${locale}.file 非法：只允许本目录下的 .md 文件名`);
      continue;
    }
    if (typeof entry.rev !== 'string' || !entry.rev.trim()) {
      fail(`locales.${locale}.rev 不能为空`);
    }
    const filePath = join(dir, entry.file);
    try {
      const stat = statSync(filePath);
      if (!stat.isFile()) fail(`${entry.file} 不是文件`);
      if (stat.size > MAX_MD_BYTES) fail(`${entry.file} 超过 ${MAX_MD_BYTES} 字节上限`);
      const body = readFileSync(filePath, 'utf8');
      if (!body.trim()) fail(`${entry.file} 正文为空`);
    } catch {
      fail(`缺少公告正文文件：${entry.file}`);
    }
  }

  const knownFiles = new Set(['manifest.json', 'README.md']);
  for (const entry of Object.values(manifest.locales)) {
    if (entry && typeof entry.file === 'string') knownFiles.add(entry.file);
  }
  for (const name of readdirSync(dir)) {
    if (name.startsWith('.')) continue;
    if (!knownFiles.has(name)) {
      fail(`未在 manifest.json 中登记的额外文件：${name}`);
    }
  }
}

main();
if (errors.length > 0) {
  for (const e of errors) console.error(`✗ ${e}`);
  process.exit(1);
}
const manifest = JSON.parse(readFileSync(join(dir, 'manifest.json'), 'utf8'));
console.log(
  `✓ notifications manifest v${manifest.version} (${manifest.id}) 校验通过，共 ${Object.keys(manifest.locales).length} 种语言`,
);
