#!/usr/bin/env node
/**
 * Single source of truth for release platforms.
 *
 * `scripts/platforms.json` is the only place that lists CLI targets, desktop
 * bundles, updater keys, npm platform tags and installer arch aliases.
 *
 *   node scripts/platforms.js --check              # CI gate, never mutates files
 *   node scripts/platforms.js --write              # regenerate marked blocks
 *   node scripts/platforms.js --emit-github-matrix # plan-job outputs for build.yml
 *
 * Marked blocks in installers/docs are generated; edit the JSON and re-run
 * `--write` instead of editing inside the markers.
 */
'use strict';

const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..');
const DATA_FILE = path.join(__dirname, 'platforms.json');

function load() {
  return JSON.parse(fs.readFileSync(DATA_FILE, 'utf8'));
}

const data = load();

const CLI = data.cli;
const CLI_BY_ID = new Map(CLI.map((entry) => [entry.id, entry]));
const CLI_TARGETS = CLI.map((entry) => entry.id);
const DESKTOP_BUILDS = data.desktopBuilds;
const DESKTOP_INSTALLERS = data.desktopInstallers;
const NPM_PLATFORMS = data.npm.platforms;
const POLICY = data.policy;

const OS_LABEL = { darwin: 'macOS', macos: 'macOS', linux: 'Linux', windows: 'Windows' };
const ARCH_LABEL = { arm64: 'ARM64', x64: 'x64' };

const PLATFORM_DOC_I18N = {
  en: {
    cliHeader: ['| Headless binary | OS | Architecture | Notes |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| Desktop package | OS | Architecture | Formats |', '| --- | --- | --- | --- |'],
    notes: { linux: 'Static musl binary', darwin: 'Mach-O binary', windows: '`.exe` binary' },
  },
  vi: {
    cliHeader: ['| Binary headless | Hệ điều hành | Kiến trúc | Ghi chú |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| Gói Desktop | Hệ điều hành | Kiến trúc | Định dạng |', '| --- | --- | --- | --- |'],
    notes: { linux: 'Binary musl tĩnh', darwin: 'Binary Mach-O', windows: 'Binary `.exe`' },
  },
  zh: {
    cliHeader: ['| 无头二进制 | 操作系统 | 架构 | 说明 |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| 桌面安装包 | 操作系统 | 架构 | 格式 |', '| --- | --- | --- | --- |'],
    notes: { linux: '静态 musl 单文件', darwin: 'Mach-O 单文件', windows: '`.exe` 单文件' },
  },
  'zh-TW': {
    cliHeader: ['| 無頭二進位檔 | 作業系統 | 架構 | 說明 |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| 桌面安裝包 | 作業系統 | 架構 | 格式 |', '| --- | --- | --- | --- |'],
    notes: { linux: '靜態 musl 單檔', darwin: 'Mach-O 單檔', windows: '`.exe` 單檔' },
  },
  ja: {
    cliHeader: ['| ヘッドレスバイナリ | OS | アーキテクチャ | 備考 |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| デスクトップパッケージ | OS | アーキテクチャ | 形式 |', '| --- | --- | --- | --- |'],
    notes: { linux: '静的 musl バイナリ', darwin: 'Mach-O バイナリ', windows: '`.exe` バイナリ' },
  },
  ko: {
    cliHeader: ['| 헤드리스 바이너리 | OS | 아키텍처 | 비고 |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| 데스크톱 패키지 | OS | 아키텍처 | 형식 |', '| --- | --- | --- | --- |'],
    notes: { linux: '정적 musl 바이너리', darwin: 'Mach-O 바이너리', windows: '`.exe` 바이너리' },
  },
  ru: {
    cliHeader: ['| Headless-бинарник | ОС | Архитектура | Примечание |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| Десктоп-пакет | ОС | Архитектура | Форматы |', '| --- | --- | --- | --- |'],
    notes: { linux: 'Статический musl-бинарник', darwin: 'Бинарник Mach-O', windows: 'Бинарник `.exe`' },
  },
  fr: {
    cliHeader: ['| Binaire headless | OS | Architecture | Notes |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| Paquet Desktop | OS | Architecture | Formats |', '| --- | --- | --- | --- |'],
    notes: { linux: 'Binaire musl statique', darwin: 'Binaire Mach-O', windows: 'Binaire `.exe`' },
  },
  es: {
    cliHeader: ['| Binario headless | SO | Arquitectura | Notas |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| Paquete Desktop | SO | Arquitectura | Formatos |', '| --- | --- | --- | --- |'],
    notes: { linux: 'Binario musl estático', darwin: 'Binario Mach-O', windows: 'Binario `.exe`' },
  },
  de: {
    cliHeader: ['| Headless-Binary | OS | Architektur | Hinweise |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| Desktop-Paket | OS | Architektur | Formate |', '| --- | --- | --- | --- |'],
    notes: { linux: 'Statisches musl-Binary', darwin: 'Mach-O-Binary', windows: '`.exe`-Binary' },
  },
  ar: {
    cliHeader: ['| الملف الثنائي Headless | نظام التشغيل | المعمارية | ملاحظات |', '| --- | --- | --- | --- |'],
    desktopHeader: ['| حزمة سطح المكتب | نظام التشغيل | المعمارية | الصيغ |', '| --- | --- | --- | --- |'],
    notes: { linux: 'ملف musl ثابت', darwin: 'ملف Mach-O', windows: 'ملف `.exe`' },
  },
};

function fail(message) {
  throw new Error(message);
}

function validate() {
  if (data.schemaVersion !== 1) fail(`platforms.json: unsupported schemaVersion ${data.schemaVersion}`);
  if (!Array.isArray(CLI) || !CLI.length) fail('platforms.json: cli must be a non-empty array');

  const ids = new Set();
  const triples = new Set();
  for (const entry of CLI) {
    for (const field of ['id', 'buildFamily', 'os', 'arch', 'rustOs', 'rustArch', 'triple', 'runner', 'support']) {
      if (typeof entry[field] !== 'string' || !entry[field]) {
        fail(`platforms.json: cli entry ${entry.id || '<unknown>'} is missing ${field}`);
      }
    }
    if (ids.has(entry.id)) fail(`platforms.json: duplicate cli id ${entry.id}`);
    if (triples.has(entry.triple)) fail(`platforms.json: duplicate cli triple ${entry.triple}`);
    if (!['macos', 'linux', 'windows'].includes(entry.buildFamily)) {
      fail(`platforms.json: ${entry.id} has unknown buildFamily ${entry.buildFamily}`);
    }
    if (entry.tier !== undefined && !['primary', 'secondary'].includes(entry.tier)) {
      fail(`platforms.json: ${entry.id} has unknown tier ${entry.tier}`);
    }
    if (!['arm64', 'x64'].includes(entry.arch)) {
      fail(`platforms.json: ${entry.id} has unknown arch ${entry.arch}`);
    }
    if (!Array.isArray(entry.unameArch) || !entry.unameArch.length) {
      fail(`platforms.json: ${entry.id} needs unameArch aliases`);
    }
    ids.add(entry.id);
    triples.add(entry.triple);
  }

  const desktopCliTargets = new Set();
  for (const build of DESKTOP_BUILDS) {
    const cliEntry = CLI_BY_ID.get(build.cliTarget);
    if (!cliEntry) {
      fail(`platforms.json: desktop build ${build.key} points at unknown cli target ${build.cliTarget}`);
    }
    if (desktopCliTargets.has(build.cliTarget)) {
      fail(`platforms.json: duplicate desktop cliTarget ${build.cliTarget}`);
    }
    if (build.os !== cliEntry.runner) {
      fail(`platforms.json: desktop build ${build.key} os (${build.os}) must match cli ${build.cliTarget} runner (${cliEntry.runner}) for runner reuse`);
    }
    desktopCliTargets.add(build.cliTarget);
  }

  const installerKeys = new Set();
  for (const installer of DESKTOP_INSTALLERS) {
    if (installerKeys.has(installer.installerKey)) {
      fail(`platforms.json: duplicate installerKey ${installer.installerKey}`);
    }
    if (!Array.isArray(installer.assetSuffixes) || !installer.assetSuffixes.length) {
      fail(`platforms.json: installer ${installer.installerKey} needs assetSuffixes`);
    }
    if (!['windows', 'macos', 'linux'].includes(installer.hostOs)) {
      fail(`platforms.json: installer ${installer.installerKey} has unknown hostOs`);
    }
    installerKeys.add(installer.installerKey);
  }

  for (const npm of NPM_PLATFORMS) {
    if (!CLI_BY_ID.has(npm.cli)) fail(`platforms.json: npm entry points at unknown cli target ${npm.cli}`);
    if (!npm.tag) fail(`platforms.json: npm entry for ${npm.cli} needs a tag`);
  }
}

function uniqueAliases(predicate) {
  const seen = [];
  for (const entry of CLI.filter(predicate)) {
    for (const alias of entry.unameArch || []) {
      if (!seen.includes(alias)) seen.push(alias);
    }
  }
  return seen;
}

function groupUnsupported() {
  return POLICY.unsupportedArches.map((group) => ({
    aliases: group.aliases,
    message: group.message,
  }));
}

function renderInstallOs() {
  const byOs = new Map();
  for (const entry of CLI) {
    if (!byOs.has(entry.os)) byOs.set(entry.os, { aliases: [], ext: entry.ext });
    for (const alias of entry.unameOs || []) {
      if (!byOs.get(entry.os).aliases.includes(alias)) byOs.get(entry.os).aliases.push(alias);
    }
  }
  const lines = ['case "$uname_s" in'];
  for (const os of ['darwin', 'linux', 'windows']) {
    const info = byOs.get(os);
    if (!info) continue;
    const pattern = info.aliases.join('|');
    const assign = os === 'windows'
      ? `os="windows"; ext="${info.ext}"`
      : `os="${os}"`;
    lines.push(`    ${pattern}) ${assign} ;;`);
  }
  lines.push('    *) echo "Unsupported OS: $uname_s (Windows users: download the release binary)" >&2; exit 1 ;;');
  lines.push('esac');
  return lines.join('\n');
}

function renderInstallArch() {
  const arm = uniqueAliases((entry) => entry.arch === 'arm64');
  const x64 = uniqueAliases((entry) => entry.arch === 'x64');
  const lines = ['case "$uname_m" in'];
  if (arm.length) lines.push(`    ${arm.join('|')}) arch="arm64" ;;`);
  if (x64.length) lines.push(`    ${x64.join('|')}) arch="x64" ;;`);
  for (const group of groupUnsupported()) {
    lines.push(`    ${group.aliases.join('|')})`);
    lines.push(`        echo "Error: $uname_m: ${group.message}" >&2`);
    lines.push('        exit 1');
    lines.push('        ;;');
  }
  lines.push('    *) echo "Unsupported architecture: $uname_m (supported: x86_64, aarch64)" >&2; exit 1 ;;');
  lines.push('esac');
  return lines.join('\n');
}

function renderInstallPs1Arch() {
  const lines = ['switch ($RealArch) {'];
  for (const entry of CLI.filter((item) => item.os === 'windows')) {
    for (const alias of entry.windowsEnvArch || []) {
      lines.push(`    "${alias}" { $arch = "${entry.arch}" }`);
    }
  }
  lines.push('    default {');
  lines.push('        Write-Host "Unsupported architecture: $RealArch (supported: AMD64, ARM64)" -ForegroundColor Red');
  lines.push('        exit 1');
  lines.push('    }');
  lines.push('}');
  return lines.join('\n');
}

function renderInstallDesktop() {
  const targets = DESKTOP_BUILDS.map((build) => build.cliTarget);
  const lines = ['has_desktop_package=0', 'case "${os}-${arch}" in'];
  if (targets.length) {
    lines.push(`    ${targets.join('|')}) has_desktop_package=1 ;;`);
  }
  lines.push('esac');
  return lines.join('\n');
}

function renderInstallPs1Desktop() {
  const targets = DESKTOP_BUILDS
    .map((build) => build.cliTarget)
    .filter((target) => target.startsWith('windows-'));
  const lines = ['$HasDesktopPackage = $false', 'switch ("windows-$arch") {'];
  for (const target of targets) {
    lines.push(`    "${target}" { $HasDesktopPackage = $true }`);
  }
  lines.push('}');
  return lines.join('\n');
}

function cliNotes(entry, lang) {
  const dict = PLATFORM_DOC_I18N[lang] || PLATFORM_DOC_I18N.en;
  if (entry.os === 'linux') return dict.notes.linux;
  if (entry.os === 'darwin') return dict.notes.darwin;
  return dict.notes.windows;
}

function renderMarkdownCli(lang) {
  const dict = PLATFORM_DOC_I18N[lang] || PLATFORM_DOC_I18N.en;
  const rows = CLI.map((entry) => {
    const os = OS_LABEL[entry.os] || entry.os;
    return `| \`${entry.id}\` | ${os} | ${ARCH_LABEL[entry.arch]} | ${cliNotes(entry, lang)} |`;
  });
  return [...dict.cliHeader, ...rows].join('\n');
}

function desktopDocFields(key) {
  const [os, arch] = key.split('-');
  return { os, arch, label: key };
}

function renderMarkdownDesktop(lang) {
  const dict = PLATFORM_DOC_I18N[lang] || PLATFORM_DOC_I18N.en;
  const rows = DESKTOP_BUILDS.map((build) => {
    const fields = desktopDocFields(build.key);
    const os = OS_LABEL[fields.os] || fields.os;
    return `| \`${build.key}\` | ${os} | ${ARCH_LABEL[fields.arch]} | ${build.formats} |`;
  });
  return [...dict.desktopHeader, ...rows].join('\n');
}

const DOC_PLATFORM_LOCALES = ['en', 'vi', 'zh', 'zh-TW', 'ja', 'ko', 'ru', 'fr', 'es', 'de', 'ar'];

const BLOCKS = [
  {
    file: 'scripts/install.sh',
    name: 'os',
    prefix: '#',
    render: () => renderInstallOs(),
  },
  {
    file: 'scripts/install.sh',
    name: 'arch',
    prefix: '#',
    render: () => renderInstallArch(),
  },
  {
    file: 'scripts/install.sh',
    name: 'desktop',
    prefix: '#',
    render: () => renderInstallDesktop(),
  },
  {
    file: 'scripts/install.ps1',
    name: 'arch',
    prefix: '#',
    render: () => renderInstallPs1Arch(),
  },
  {
    file: 'scripts/install.ps1',
    name: 'desktop',
    prefix: '#',
    render: () => renderInstallPs1Desktop(),
  },
  ...DOC_PLATFORM_LOCALES.flatMap((lang) => {
    const file =
      lang === 'en'
        ? 'docs-site/guide/supported-platforms.md'
        : `docs-site/${lang}/guide/supported-platforms.md`;
    return [
      {
        file,
        name: 'cli',
        prefix: '<!--',
        suffix: '-->',
        render: () => renderMarkdownCli(lang),
      },
      {
        file,
        name: 'desktop',
        prefix: '<!--',
        suffix: '-->',
        render: () => renderMarkdownDesktop(lang),
      },
    ];
  }),
];

function marker(prefix, suffix, name, close) {
  const arrow = close ? '<<<' : '>>>';
  return `${prefix} ${arrow} platforms:${name}${suffix ? ` ${suffix}` : ''}`;
}

function replaceBlock(text, block) {
  const start = marker(block.prefix, block.suffix, block.name, false);
  const end = marker(block.prefix, block.suffix, block.name, true);
  const startIndex = text.indexOf(start);
  const endIndex = text.indexOf(end);
  if (startIndex === -1 || endIndex === -1 || endIndex < startIndex) {
    fail(`${block.file}: missing generated block markers for platforms:${block.name}`);
  }
  const bodyStart = startIndex + start.length;
  // `.gitattributes` checks out `*.ps1` with CRLF on every OS. Preserve the
  // file's EOL when writing the generated block, and normalize only for the
  // staleness comparison so Windows and Linux reach the same verdict.
  const eol = text.includes('\r\n') ? '\r\n' : '\n';
  const rendered = block.render();
  const renderedForFile = rendered.replace(/\n/g, eol);
  const currentBody = text.slice(bodyStart, endIndex);
  return {
    text: `${text.slice(0, bodyStart)}${eol}${renderedForFile}${eol}${text.slice(endIndex)}`,
    changed: currentBody.replace(/\r\n/g, '\n').trim() !== rendered.trim(),
  };
}

function writeBlocks() {
  validate();
  const byFile = new Map();
  for (const block of BLOCKS) {
    if (!byFile.has(block.file)) byFile.set(block.file, []);
    byFile.get(block.file).push(block);
  }
  let changed = 0;
  for (const [file, blocks] of byFile) {
    const absolute = path.join(ROOT, file);
    let text = fs.readFileSync(absolute, 'utf8');
    for (const block of blocks) {
      const result = replaceBlock(text, block);
      text = result.text;
      if (result.changed) changed += 1;
    }
    fs.writeFileSync(absolute, text);
  }
  console.log(`platforms: regenerated ${changed} block(s) across ${byFile.size} file(s)`);
}

function extractNpmTags() {
  const binFile = path.join(ROOT, 'packages/npm/bin/jeikcode.js');
  const buildFile = path.join(ROOT, 'packages/npm/scripts/build_npm_package.sh');
  const bin = fs.readFileSync(binFile, 'utf8');
  const build = fs.readFileSync(buildFile, 'utf8');

  const binTags = new Set();
  for (const match of bin.matchAll(/jeikcode-([a-z0-9]+-[a-z0-9]+)/g)) {
    const tag = match[1];
    if (/^(darwin|linux|win32)-/.test(tag)) binTags.add(tag);
  }

  const buildTags = new Set();
  for (const match of build.matchAll(/^\s*"([a-z0-9]+-[a-z0-9]+):([a-z0-9]+):([a-z0-9]+)"/gm)) {
    buildTags.add(match[1]);
  }

  return { binTags, buildTags, bin, build };
}

function checkNpm() {
  const expected = new Set(NPM_PLATFORMS.map((entry) => entry.tag));
  const { binTags, buildTags, bin, build } = extractNpmTags();
  const errors = [];

  const sameSet = (actual, label) => {
    for (const tag of expected) if (!actual.has(tag)) errors.push(`${label}: missing npm platform ${tag}`);
    for (const tag of actual) if (!expected.has(tag)) errors.push(`${label}: unexpected npm platform ${tag}`);
  };
  sameSet(binTags, 'packages/npm/bin/jeikcode.js');
  sameSet(buildTags, 'packages/npm/scripts/build_npm_package.sh');

  for (const [file, text] of [
    ['packages/npm/bin/jeikcode.js', bin],
    ['packages/npm/scripts/build_npm_package.sh', build],
    ['packages/npm/README.md', fs.readFileSync(path.join(ROOT, 'packages/npm/README.md'), 'utf8')],
  ]) {
    if (/ohos|HarmonyOS/i.test(text)) errors.push(`${file}: still mentions HarmonyOS/ohos`);
  }
  return errors;
}

function checkConsumers() {
  const errors = [];

  // publish-release.js must derive its list instead of hardcoding one.
  const publishRelease = require(path.join(ROOT, 'scripts/publish-release.js'));
  const releaseTargets = publishRelease.TARGETS || [];
  if (JSON.stringify(releaseTargets) !== JSON.stringify(CLI_TARGETS)) {
    errors.push(`scripts/publish-release.js: TARGETS (${releaseTargets.join(',')}) != platforms.json cli (${CLI_TARGETS.join(',')})`);
  }

  // The desktop manifest specs must come from desktopInstallers.
  const desktopManifest = require(path.join(ROOT, 'scripts/publish-desktop-manifest.js'));
  const specs = desktopManifest.DESKTOP_SPECS || [];
  const expectedKeys = DESKTOP_INSTALLERS.map((entry) => entry.installerKey);
  const actualKeys = specs.map((entry) => entry.installerKey);
  if (JSON.stringify(actualKeys) !== JSON.stringify(expectedKeys)) {
    errors.push(`scripts/publish-desktop-manifest.js: installer keys (${actualKeys.join(',')}) != platforms.json (${expectedKeys.join(',')})`);
  }

  // Installers must not advertise dropped platforms.
  for (const file of ['scripts/install.sh', 'scripts/install.ps1']) {
    const text = fs.readFileSync(path.join(ROOT, file), 'utf8');
    if (/HarmonyOS|ohos/i.test(text)) errors.push(`${file}: still mentions HarmonyOS/ohos`);
  }

  errors.push(...checkNpm());
  return errors;
}

function checkBlocks() {
  const errors = [];
  const cache = new Map();
  for (const block of BLOCKS) {
    const absolute = path.join(ROOT, block.file);
    if (!cache.has(absolute)) cache.set(absolute, fs.readFileSync(absolute, 'utf8'));
    try {
      const result = replaceBlock(cache.get(absolute), block);
      if (result.changed) {
        errors.push(`${block.file}: generated block platforms:${block.name} is stale; run node scripts/platforms.js --write`);
      }
    } catch (error) {
      errors.push(error.message);
    }
  }
  return errors;
}

function collectErrors() {
  validate();
  return [...checkBlocks(), ...checkConsumers()];
}

function check() {
  const errors = collectErrors();
  if (errors.length) {
    console.error('Platform consistency check failed:\n- ' + errors.join('\n- '));
    process.exit(1);
  }
  console.log(`Platform consistency OK: ${CLI_TARGETS.length} CLI targets, ${DESKTOP_BUILDS.length} desktop bundles, ${NPM_PLATFORMS.length} npm platforms.`);
}

function githubMatrices() {
  validate();
  const desktopByCli = new Map(DESKTOP_BUILDS.map((entry) => [entry.cliTarget, entry]));
  const families = {};
  const primaryFamilies = {};
  const secondaryFamilies = {};
  const primaryTargets = [];
  const secondaryTargets = [];
  for (const entry of CLI) {
    const tier = entry.tier || 'primary';
    const desktop = desktopByCli.get(entry.id);
    const row = {
      target: entry.triple,
      arch: entry.arch,
      runner: entry.runner,
      cli_id: entry.id,
      ext: entry.ext,
      tier,
      desktop_key: desktop ? desktop.key : '',
      desktop_bundles: desktop ? desktop.bundles : '',
      desktop_rust_target: desktop ? desktop.rust_target : '',
      desktop_mac_arch: desktop ? desktop.mac_arch : '',
    };
    if (!families[entry.buildFamily]) families[entry.buildFamily] = [];
    families[entry.buildFamily].push(row);
    if (tier === 'secondary') {
      if (!secondaryFamilies[entry.buildFamily]) secondaryFamilies[entry.buildFamily] = [];
      secondaryFamilies[entry.buildFamily].push(row);
      secondaryTargets.push(entry.id);
    } else {
      if (!primaryFamilies[entry.buildFamily]) primaryFamilies[entry.buildFamily] = [];
      primaryFamilies[entry.buildFamily].push(row);
      primaryTargets.push(entry.id);
    }
  }
  const matrices = {};
  for (const [family, include] of Object.entries(families)) {
    matrices[family] = { include };
  }
  for (const [family, include] of Object.entries(primaryFamilies)) {
    matrices[`${family}_primary`] = { include };
  }
  for (const [family, include] of Object.entries(secondaryFamilies)) {
    matrices[`${family}_secondary`] = { include };
  }
  matrices.desktop = { include: DESKTOP_BUILDS };
  matrices.primary_targets = primaryTargets.join(',');
  matrices.secondary_targets = secondaryTargets.join(',');
  for (const entry of CLI) {
    if ((entry.tier || 'primary') === 'secondary') {
      const key = entry.id.replace(/-/g, '_');
      const desktop = desktopByCli.get(entry.id);
      matrices[key] = {
        include: [
          {
            target: entry.triple,
            arch: entry.arch,
            runner: entry.runner,
            cli_id: entry.id,
            ext: entry.ext,
            tier: 'secondary',
            desktop_key: desktop ? desktop.key : '',
            desktop_bundles: desktop ? desktop.bundles : '',
            desktop_rust_target: desktop ? desktop.rust_target : '',
            desktop_mac_arch: desktop ? desktop.mac_arch : '',
          },
        ],
      };
    }
  }
  return matrices;
}

function emitGithubMatrix() {
  const matrices = githubMatrices();
  for (const [name, value] of Object.entries(matrices)) {
    console.log(`${name}=${typeof value === 'string' ? value : JSON.stringify(value)}`);
  }
}

function main() {
  const args = process.argv.slice(2);
  if (args.includes('--write')) return writeBlocks();
  if (args.includes('--check')) return check();
  if (args.includes('--emit-github-matrix')) return emitGithubMatrix();
  console.error('Usage: node scripts/platforms.js --check | --write | --emit-github-matrix');
  process.exit(1);
}

module.exports = {
  ROOT,
  DATA_FILE,
  data,
  POLICY,
  CLI,
  CLI_TARGETS,
  CLI_BY_ID,
  DESKTOP_BUILDS,
  DESKTOP_INSTALLERS,
  NPM_PLATFORMS,
  validate,
  collectErrors,
  check,
  writeBlocks,
  githubMatrices,
  emitGithubMatrix,
  assetName(tag, target) {
    const entry = CLI_BY_ID.get(target);
    if (!entry) fail(`unknown CLI target: ${target}`);
    return `jeikcode-${tag}-${target}${entry.ext}`;
  },
  matrix(family) {
    return {
      include: CLI.filter((entry) => entry.buildFamily === family).map((entry) => ({
        target: entry.triple,
        arch: entry.arch,
      })),
    };
  },
};

if (require.main === module) {
  try {
    main();
  } catch (error) {
    console.error(error.message || error);
    process.exit(1);
  }
}
