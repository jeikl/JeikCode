#!/usr/bin/env node
/**
 * 发版清单随 Release 上传，不写回 git。
 *
 * 平台 Job 只上传二进制。本脚本在六个架构都齐之后：
 *   - 把带 SHA256 的 latest.json 写到 dist/，随 Release 上传
 *   - 按 Conventional Commits 写出 release_notes.md，作为 Release 正文
 *
 * 不改仓库文件，不推送。清单不在 main 上，下游不用为发版再 pull。
 *
 *   node scripts/publish-release.js --tag vX.Y.Z [--dist dist] [--root .]
 */
'use strict';

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { execSync } = require('child_process');
const { compareSemVer } = require('./bump-version');
const { CLI_TARGETS, assetName: platformAssetName } = require('./platforms');

// CLI-only: the desktop installers have their own manifest
// (desktop-updater.json) and must never leak into latest.json.
const TARGETS = CLI_TARGETS;

const EN_GROUPS = [
  { type: 'feat', title: 'Features' },
  { type: 'fix', title: 'Bug Fixes' },
  { type: 'perf', title: 'Performance Improvements' },
  { type: 'refactor', title: 'Code Refactoring' },
  { type: 'docs', title: 'Documentation' },
  { type: 'test', title: 'Tests' },
  { type: 'maintenance', title: 'Maintenance' },
  { type: 'other', title: 'Other Changes' },
];

const ZH_GROUPS = [
  { type: 'feat', title: '新特性' },
  { type: 'fix', title: '缺陷修复' },
  { type: 'perf', title: '性能优化' },
  { type: 'refactor', title: '代码重构' },
  { type: 'docs', title: '文档更新' },
  { type: 'test', title: '测试用例' },
  { type: 'maintenance', title: '日常维护' },
  { type: 'other', title: '其他改动' },
];

const TYPE_TO_KEY = {
  feat: 'feat',
  fix: 'fix',
  perf: 'perf',
  refactor: 'refactor',
  docs: 'docs',
  test: 'test',
  chore: 'maintenance',
  ci: 'maintenance',
  build: 'maintenance',
  style: 'maintenance',
};

function assetName(tag, target) {
  return platformAssetName(tag, target);
}

function isStableTag(tag) {
  return !String(tag).includes('-');
}

function hashFile(filePath) {
  const buffer = fs.readFileSync(filePath);
  return {
    sha256: crypto.createHash('sha256').update(buffer).digest('hex'),
    size: buffer.length,
  };
}

function collectBinaries(distDir, tag, options = {}) {
  const binaries = { ...(options.existingManifest?.binaries || {}) };
  const required =
    Array.isArray(options.requireTargets) && options.requireTargets.length > 0
      ? options.requireTargets
      : TARGETS;
  const missing = [];
  for (const target of TARGETS) {
    const name = assetName(tag, target);
    const filePath = path.join(distDir, name);
    if (fs.existsSync(filePath)) {
      binaries[target] = hashFile(filePath);
    } else if (required.includes(target) && !binaries[target]) {
      missing.push(name);
    }
  }
  if (missing.length) {
    throw new Error(`缺少产物，拒绝发布半套清单: ${missing.join(', ')}`);
  }
  return binaries;
}

function isNoise(subject) {
  return /^chore\(release\)\b/.test(subject) || /\[skip ci\]/i.test(subject);
}

function groupKeyOf(subject) {
  const match = String(subject).match(/^(feat|fix|perf|refactor|docs|test|chore|ci|build|style)(\([^)]*\))?!?:/);
  if (!match) return 'other';
  return TYPE_TO_KEY[match[1]] || 'other';
}

function groupOf(subject) {
  const key = groupKeyOf(subject);
  const found = EN_GROUPS.find((g) => g.type === key);
  return found ? found.title : 'Other Changes';
}

function renderChangelogSection(tag, date, commits) {
  const buckets = new Map();
  for (const commit of commits || []) {
    const subject = (commit && commit.subject) || '';
    if (!subject || isNoise(subject)) continue;
    const key = groupKeyOf(subject);
    if (!buckets.has(key)) buckets.set(key, []);
    buckets.get(key).push(commit);
  }

  const enLines = [];
  let any = false;
  for (const group of EN_GROUPS) {
    const items = buckets.get(group.type);
    if (!items || !items.length) continue;
    any = true;
    enLines.push(`### ${group.title}`, '');
    for (const commit of items) {
      const hash = commit.hash ? ` (\`${commit.hash}\`)` : '';
      enLines.push(`- ${commit.subject}${hash}`);
    }
    enLines.push('');
  }
  if (!any) {
    enLines.push('No changes listed for this release.', '');
  }

  const zhLines = [];
  let anyZh = false;
  for (const group of ZH_GROUPS) {
    const items = buckets.get(group.type);
    if (!items || !items.length) continue;
    anyZh = true;
    zhLines.push(`### ${group.title}`, '');
    for (const commit of items) {
      const hash = commit.hash ? ` (\`${commit.hash}\`)` : '';
      zhLines.push(`- ${commit.subject}${hash}`);
    }
    zhLines.push('');
  }
  if (!anyZh) {
    zhLines.push('本次发布没有可列入说明的提交变更。', '');
  }

  const lines = [
    `## ${tag} (${date})`,
    '',
    enLines.join('\n').trim(),
    '',
    '---',
    '',
    zhLines.join('\n').trim(),
  ];

  return `${lines.join('\n').replace(/\n+$/, '')}\n`;
}

function upsertChangelog(existing, section, tag) {
  const text = existing || '';
  if (text.includes(`## ${tag} `) || text.includes(`## ${tag}\n`)) {
    return text.endsWith('\n') ? text : `${text}\n`;
  }
  const body = section.endsWith('\n') ? section : `${section}\n`;
  if (!text.trim()) {
    return `# Changelog\n\n${body}`;
  }
  if (text.startsWith('# Changelog')) {
    const nl = text.indexOf('\n');
    const rest = text.slice(nl + 1).replace(/^\n/, '');
    const tail = rest.endsWith('\n') || rest.length === 0 ? rest : `${rest}\n`;
    return `# Changelog\n\n${body}\n${tail}`;
  }
  const tail = text.endsWith('\n') ? text : `${text}\n`;
  return `${body}\n${tail}`;
}

function splitBilingualReleaseBody(body) {
  const parts = String(body || '').split(/\r?\n---\r?\n/);
  if (parts.length < 2) {
    return { primary: String(body || '').trim(), englishFold: '' };
  }
  const first = parts[0].trim();
  const rest = parts.slice(1).join('\n\n---\n\n').trim();
  const firstHasZh = /[\u4e00-\u9fa5]/.test(first);
  const restHasZh = /[\u4e00-\u9fa5]/.test(rest);
  if (!firstHasZh && restHasZh) {
    return { primary: rest, englishFold: first };
  }
  if (firstHasZh && !restHasZh) {
    return { primary: first, englishFold: rest };
  }
  return { primary: String(body || '').trim(), englishFold: '' };
}

function renderReleaseNotes(tag, section) {
  const body = section.replace(/^## .+\n+/, '').trimEnd();
  const { primary, englishFold } = splitBilingualReleaseBody(body);
  const cleanVer = tag.replace(/^v/, '');
  const downloadBase = `https://github.com/jeikl/JeikCode/releases/download/${tag}`;

  const lines = [
    `## 🚀 Downloads & Installation`,
    '',
    '[👉 **中国大陆点击此处下载**](https://jeikcode.top)',
    '',
    '### 1. One-Line Terminal Installation (Recommended · Desktop + TUI / CLI)',
    '',
    '```bash',
    '# Linux / macOS / OpenWrt',
    'curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh',
    '```',
    '',
    '```powershell',
    '# Windows PowerShell',
    'irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex',
    '```',
    '',
    '### 2. Manual Desktop Application Download',
    '',
    '| Operating System | Desktop Installers (GUI + CLI) | Architecture |',
    '| :--- | :--- | :--- |',
    `| **Windows** | [📥 **Download Windows Installer (.exe)**](${downloadBase}/JeikCode.Desktop_${cleanVer}_x64-setup.exe) | x64 |`,
    `| **macOS** | [🍏 **Download for Apple Silicon (.dmg)**](${downloadBase}/JeikCode.Desktop_${cleanVer}_aarch64.dmg) · [🍏 **Intel (.dmg)**](${downloadBase}/JeikCode.Desktop_${cleanVer}_x64.dmg) | arm64 / x64 |`,
    `| **Linux** | [🐧 **Download (.deb)**](${downloadBase}/JeikCode.Desktop_${cleanVer}_amd64.deb) · [🐧 **Universal (.AppImage)**](${downloadBase}/JeikCode.Desktop_${cleanVer}_amd64.AppImage) | x64 |`,
    '',
    '> 🍎 **macOS tip**: If macOS prompts *"JeikCode Desktop.app is damaged and cannot be opened"*, drag the app into `/Applications`, then run `xattr -cr "/Applications/JeikCode Desktop.app"` in Terminal.',
  ];

  if (englishFold) {
    const branch = isStableTag(tag) ? 'main' : 'beta';
    lines.push(
      '',
      `> 🌐 **English Release Notes**: [Click here to view in CHANGELOG.md](https://github.com/jeikl/JeikCode/blob/${branch}/CHANGELOG.md)（英文版更新公告点击此处查看）`,
    );
  }

  lines.push(
    '',
    '---',
    '',
    primary || '本次发布没有可列入说明的提交变更。',
    '',
  );

  return lines.join('\n');
}

function bumpCargoLock(text, names, version) {
  const set = new Set(names);
  const lines = String(text).split('\n');
  for (let i = 0; i < lines.length; i++) {
    const match = lines[i].match(/^name = "([^"]+)"$/);
    if (!match || !set.has(match[1])) continue;
    if (i + 1 < lines.length && /^version = ".*"/.test(lines[i + 1])) {
      lines[i + 1] = `version = "${version}"`;
    }
  }
  return lines.join('\n');
}

function collectCommits(tag) {
  let range = tag;
  try {
    const prev = execSync(`git describe --tags --abbrev=0 ${tag}^`, {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    if (prev) range = `${prev}..${tag}`;
  } catch {
    range = tag;
  }
  let out = '';
  try {
    out = execSync(`git log --no-merges --format=%h%x09%s ${range}`, {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch {
    return [];
  }
  return out
    .split('\n')
    .filter(Boolean)
    .map((line) => {
      const tab = line.indexOf('\t');
      if (tab === -1) return { hash: '', subject: line };
      return { hash: line.slice(0, tab), subject: line.slice(tab + 1) };
    })
    .filter((commit) => !isNoise(commit.subject));
}

function extractSectionFromMarkdown(filePath, tag) {
  if (!fs.existsSync(filePath)) return '';
  const text = fs.readFileSync(filePath, 'utf8');
  const lines = text.split(/\r?\n/);
  const escaped = tag.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const headerRegex = new RegExp(`^#{2,3}\\s+\\[?${escaped}\\]?(?:\\s*\\([^)]*\\))?\\s*$`);
  let found = false;
  const sectionLines = [];
  for (const line of lines) {
    if (!found) {
      if (headerRegex.test(line)) {
        found = true;
      }
    } else {
      if (/^#{2,3}\s+/.test(line)) {
        break;
      }
      sectionLines.push(line);
    }
  }
  return sectionLines.join('\n').trim();
}

function extractChangelogSection(changelogPath, tag) {
  return extractSectionFromMarkdown(changelogPath, tag);
}

function buildReleaseSection({ root, tag, day, commits }) {
  const changelogPath = path.join(root, 'CHANGELOG.md');
  const changelogDetail = extractChangelogSection(changelogPath, tag);

  if (changelogDetail) {
    // 若 CHANGELOG 内部已包含 '---' 分割线，代表已按「英文一段，分割线，中文一段」组织
    if (/^---\s*$/m.test(changelogDetail)) {
      return `## ${tag} (${day})\n\n${changelogDetail}`;
    }

    const hasChinese = /[\u4e00-\u9fa5]/.test(changelogDetail);
    if (hasChinese) {
      // 当前 CHANGELOG 章节主要为中文，尝试从英文 README.md 提取对应的英文段落
      const enDetail = extractSectionFromMarkdown(path.join(root, 'README.md'), tag);
      if (enDetail) {
        return `## ${tag} (${day})\n\n${enDetail}\n\n---\n\n${changelogDetail}`;
      }
    } else {
      // 当前 CHANGELOG 章节主要为英文，尝试从 README.zh-CN.md 提取中文段落
      const zhDetail = extractSectionFromMarkdown(path.join(root, 'README.zh-CN.md'), tag);
      if (zhDetail) {
        return `## ${tag} (${day})\n\n${changelogDetail}\n\n---\n\n${zhDetail}`;
      }
    }

    return `## ${tag} (${day})\n\n${changelogDetail}`;
  }

  // CHANGELOG 无内容时，退化为从 Conventional Commits 自动生成双语段落
  return renderChangelogSection(tag, day, commits);
}

const SHELL_WATCH_PATHS = [
  'desktop/src-tauri/src',
  'desktop/src-tauri/windows',
  'desktop/src-tauri/capabilities',
  'desktop/src-tauri/icons',
  'desktop/src-tauri/build.rs',
  'desktop/ui',
  'desktop/shell-compat.json',
];

const SHELL_MANIFEST_PATHS = [
  'desktop/src-tauri/Cargo.toml',
  'desktop/src-tauri/tauri.conf.json',
];

function stripLeadingV(ver) {
  return String(ver || '').trim().replace(/^v/i, '');
}

function readShellCompat(root) {
  const compatPath = path.join(root, 'desktop', 'shell-compat.json');
  if (!fs.existsSync(compatPath)) {
    return { minShellVersion: '0.0.0', pinnedLatestShellVersion: null };
  }
  try {
    const parsed = JSON.parse(fs.readFileSync(compatPath, 'utf8'));
    const minShellVersion = parsed.min_shell_version ? stripLeadingV(parsed.min_shell_version) : '0.0.0';
    const pinnedLatestShellVersion = parsed.latest_shell_version ? stripLeadingV(parsed.latest_shell_version) : null;
    return { minShellVersion, pinnedLatestShellVersion };
  } catch {
    return { minShellVersion: '0.0.0', pinnedLatestShellVersion: null };
  }
}

function isVersionBumpOnlyDiff(diffText) {
  const lines = String(diffText || '').split(/\r?\n/);
  for (const line of lines) {
    if (!line || line.startsWith('diff ') || line.startsWith('index ') || line.startsWith('--- ') || line.startsWith('+++ ') || line.startsWith('@@')) {
      continue;
    }
    if (line.startsWith('+') || line.startsWith('-')) {
      const body = line.slice(1).trim();
      if (!body) continue;
      if (/^version\s*=\s*"[^"]*"\s*$/.test(body)) continue;
      if (/^"version"\s*:\s*"[^"]*"\s*,?\s*$/.test(body)) continue;
      return false;
    }
  }
  return true;
}

function hasRealShellDiff(root, prevTag, curTag) {
  try {
    const changed = execSync(
      `git diff --name-only ${prevTag} ${curTag} -- ${SHELL_WATCH_PATHS.join(' ')}`,
      { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] },
    ).trim();
    if (changed.length > 0) return true;

    for (const rel of SHELL_MANIFEST_PATHS) {
      const diffText = execSync(
        `git diff -U0 ${prevTag} ${curTag} -- ${rel}`,
        { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] },
      );
      if (!isVersionBumpOnlyDiff(diffText)) return true;
    }
    return false;
  } catch {
    return false;
  }
}

function listOrderedChannelTags(root, currentTag) {
  if (!fs.existsSync(path.join(root, '.git'))) {
    return [];
  }
  const stableOnly = isStableTag(currentTag);
  try {
    const raw = execSync('git tag -l "v*"', {
      cwd: root,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    });
    const tags = raw
      .split(/\r?\n/)
      .map((t) => t.trim())
      .filter((t) => /^v\d+\.\d+\.\d+/.test(t))
      .filter((t) => (!stableOnly || isStableTag(t)))
      .filter((t) => compareSemVer(t, currentTag) <= 0);
    if (!tags.includes(currentTag)) tags.push(currentTag);
    tags.sort((a, b) => compareSemVer(b, a));
    return tags;
  } catch {
    return [];
  }
}

function resolveDesktopCompat({ root, tag }) {
  const { minShellVersion, pinnedLatestShellVersion } = readShellCompat(root);
  const currentCore = stripLeadingV(tag);
  if (pinnedLatestShellVersion) {
    return {
      min_shell_version: minShellVersion,
      latest_shell_version: pinnedLatestShellVersion,
      shell_changed: compareSemVer(pinnedLatestShellVersion, currentCore) === 0,
      updater_manifest: 'desktop-updater.json',
    };
  }

  const tags = listOrderedChannelTags(root, tag);
  if (tags.length >= 2) {
    let latestShellTag = null;
    const limit = Math.min(tags.length - 1, 30);
    for (let i = 0; i < limit; i++) {
      if (hasRealShellDiff(root, tags[i + 1], tags[i])) {
        latestShellTag = tags[i];
        break;
      }
    }
    if (latestShellTag) {
      return {
        min_shell_version: minShellVersion,
        latest_shell_version: stripLeadingV(latestShellTag),
        shell_changed: latestShellTag === tag,
        updater_manifest: 'desktop-updater.json',
      };
    }
  }

  return {
    min_shell_version: minShellVersion,
    latest_shell_version: currentCore,
    shell_changed: false,
    updater_manifest: 'desktop-updater.json',
  };
}

function publish({ root, distDir, tag, date, commits, requireTargets, mergeManifestPath }) {
  const stable = isStableTag(tag);
  const existingManifest =
    mergeManifestPath && fs.existsSync(mergeManifestPath)
      ? JSON.parse(fs.readFileSync(mergeManifestPath, 'utf8'))
      : null;
  const binaries = collectBinaries(distDir, tag, { requireTargets, existingManifest });
  const day = existingManifest?.released_at || date || new Date().toISOString().slice(0, 10);
  const section = buildReleaseSection({
    root,
    tag,
    day,
    commits: commits || collectCommits(tag),
  });
  const desktop = existingManifest?.desktop || resolveDesktopCompat({ root, tag });
  const notes = renderReleaseNotes(tag, section);
  fs.mkdirSync(distDir, { recursive: true });
  if (!existingManifest) {
    fs.writeFileSync(path.join(root, 'release_notes.md'), notes);
  }
  fs.writeFileSync(
    path.join(distDir, 'latest.json'),
    `${JSON.stringify({ version: tag, released_at: day, binaries, desktop }, null, 2)}\n`,
  );
  return { stable, binaries, desktop, notes };
}

function parseArgs(argv) {
  const out = {
    root: process.cwd(),
    dist: 'dist',
    tag: process.env.TAG_NAME || '',
    requireTargets: null,
    mergeManifest: '',
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--tag') out.tag = argv[++i];
    else if (arg === '--dist') out.dist = argv[++i];
    else if (arg === '--root') out.root = argv[++i];
    else if (arg === '--require-targets') {
      out.requireTargets = String(argv[++i] || '')
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
    } else if (arg === '--merge-manifest') out.mergeManifest = argv[++i];
    else if (!arg.startsWith('-') && !out.tag) out.tag = arg;
  }
  return out;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  if (!args.tag) {
    console.error(
      'Usage: node scripts/publish-release.js --tag vX.Y.Z [--dist dist] [--root .] [--require-targets a,b] [--merge-manifest latest.json]',
    );
    process.exit(1);
  }
  const root = path.resolve(args.root);
  const result = publish({
    root,
    distDir: path.resolve(root, args.dist),
    tag: args.tag,
    requireTargets: args.requireTargets,
    mergeManifestPath: args.mergeManifest ? path.resolve(root, args.mergeManifest) : '',
  });
  const kind = result.stable ? 'stable' : 'prerelease';
  console.log(`release notes written (${kind}), binaries=${Object.keys(result.binaries).length}`);
}

module.exports = {
  TARGETS,
  assetName,
  isStableTag,
  isNoise,
  groupOf,
  renderChangelogSection,
  upsertChangelog,
  renderReleaseNotes,
  bumpCargoLock,
  collectBinaries,
  extractChangelogSection,
  extractSectionFromMarkdown,
  buildReleaseSection,
  isVersionBumpOnlyDiff,
  resolveDesktopCompat,
  publish,
};

if (require.main === module) {
  try {
    main();
  } catch (err) {
    console.error(err.message || err);
    process.exit(1);
  }
}
