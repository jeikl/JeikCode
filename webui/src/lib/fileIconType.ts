/**
 * 文件与文件夹图标分类器（纯函数，无 Preact/DOM 依赖）。
 *
 * 按精确文件名 -> 前缀 -> 多段后缀 -> 扩展名的优先级返回图标种类，
 * 全部查找表使用 ReadonlyMap 以避免 `constructor` / `__proto__` 等原型键误命中。
 */

export type FileIconKind =
  | 'folder'
  | 'folder_open'
  | 'rust'
  | 'typescript'
  | 'react_ts'
  | 'javascript'
  | 'react'
  | 'markdown'
  | 'json'
  | 'toml'
  | 'yaml'
  | 'html'
  | 'css'
  | 'scss'
  | 'java'
  | 'kotlin'
  | 'python'
  | 'go'
  | 'c'
  | 'cpp'
  | 'csharp'
  | 'swift'
  | 'ruby'
  | 'php'
  | 'vue'
  | 'svelte'
  | 'shell'
  | 'powershell'
  | 'sql'
  | 'docker'
  | 'git'
  | 'xml'
  | 'svg'
  | 'image'
  | 'env'
  | 'lock'
  | 'config'
  | 'pdf'
  | 'table'
  | 'archive'
  | 'audio'
  | 'video'
  | 'text'
  | 'file';

const EXACT_NAME_MAP: ReadonlyMap<string, FileIconKind> = new Map(
  Object.entries({
    // 锁文件
    'cargo.lock': 'lock',
    'package-lock.json': 'lock',
    'pnpm-lock.yaml': 'lock',
    'yarn.lock': 'lock',
    'bun.lock': 'lock',
    'bun.lockb': 'lock',
    'poetry.lock': 'lock',
    'uv.lock': 'lock',
    'gemfile.lock': 'lock',
    'composer.lock': 'lock',
    'go.sum': 'lock',
    // Docker / 容器
    dockerfile: 'docker',
    containerfile: 'docker',
    'compose.yml': 'docker',
    'compose.yaml': 'docker',
    'docker-compose.yml': 'docker',
    'docker-compose.yaml': 'docker',
    '.dockerignore': 'docker',
    // Git
    '.gitignore': 'git',
    '.gitattributes': 'git',
    '.gitmodules': 'git',
    '.gitconfig': 'git',
    '.mailmap': 'git',
    commit_editmsg: 'git',
    // 环境变量
    '.env': 'env',
    // 构建与工具配置
    makefile: 'config',
    gnumakefile: 'config',
    bsdmakefile: 'config',
    'cmakelists.txt': 'config',
    '.editorconfig': 'config',
    '.prettierrc': 'config',
    '.eslintrc': 'config',
    '.npmrc': 'config',
    '.nvmrc': 'config',
    '.yarnrc': 'config',
    '.browserslistrc': 'config',
    // Shell 启动脚本
    '.bashrc': 'shell',
    '.bash_profile': 'shell',
    '.zshrc': 'shell',
    '.zprofile': 'shell',
    '.profile': 'shell',
    // Ruby 项目文件
    gemfile: 'ruby',
    rakefile: 'ruby',
    podfile: 'ruby',
    guardfile: 'ruby',
    // 文档与说明
    readme: 'markdown',
    changelog: 'markdown',
    contributing: 'markdown',
    agents: 'markdown',
    claude: 'markdown',
    // 文本与许可
    license: 'text',
    licence: 'text',
    copying: 'text',
    notice: 'text',
  }),
);

const PREFIX_RULES: readonly (readonly [string, FileIconKind])[] = [
  ['dockerfile.', 'docker'],
  ['.env.', 'env'],
];

const SUFFIX_RULES: readonly (readonly [string, FileIconKind])[] = [
  ['.d.ts', 'typescript'],
  ['.d.mts', 'typescript'],
  ['.d.cts', 'typescript'],
  ['.dockerfile', 'docker'],
];

const EXTENSION_MAP: ReadonlyMap<string, FileIconKind> = new Map(
  Object.entries({
    // Rust
    rs: 'rust',
    // TypeScript / JavaScript / React
    ts: 'typescript',
    mts: 'typescript',
    cts: 'typescript',
    tsx: 'react_ts',
    js: 'javascript',
    mjs: 'javascript',
    cjs: 'javascript',
    jsx: 'react',
    // Markdown / 文档
    md: 'markdown',
    markdown: 'markdown',
    mdx: 'markdown',
    // 数据与配置序列化
    json: 'json',
    jsonc: 'json',
    json5: 'json',
    jsonl: 'json',
    ndjson: 'json',
    webmanifest: 'json',
    toml: 'toml',
    yaml: 'yaml',
    yml: 'yaml',
    // Web 标记与样式
    html: 'html',
    htm: 'html',
    xhtml: 'html',
    css: 'css',
    scss: 'scss',
    sass: 'scss',
    less: 'scss',
    styl: 'scss',
    // JVM / Python / Go / C 系
    java: 'java',
    jar: 'java',
    class: 'java',
    gradle: 'java',
    groovy: 'java',
    kt: 'kotlin',
    kts: 'kotlin',
    py: 'python',
    pyi: 'python',
    pyw: 'python',
    pyx: 'python',
    ipynb: 'python',
    go: 'go',
    c: 'c',
    h: 'c',
    cpp: 'cpp',
    cc: 'cpp',
    cxx: 'cpp',
    hpp: 'cpp',
    hh: 'cpp',
    hxx: 'cpp',
    'c++': 'cpp',
    'h++': 'cpp',
    cs: 'csharp',
    csx: 'csharp',
    swift: 'swift',
    rb: 'ruby',
    gemspec: 'ruby',
    rake: 'ruby',
    php: 'php',
    phtml: 'php',
    // 前端框架
    vue: 'vue',
    svelte: 'svelte',
    // 脚本与终端
    sh: 'shell',
    bash: 'shell',
    zsh: 'shell',
    fish: 'shell',
    ksh: 'shell',
    csh: 'shell',
    bat: 'shell',
    cmd: 'shell',
    ps1: 'powershell',
    psm1: 'powershell',
    psd1: 'powershell',
    // 数据库与查询
    sql: 'sql',
    sqlite: 'sql',
    sqlite3: 'sql',
    db: 'sql',
    prisma: 'sql',
    // XML 与矢量图
    xml: 'xml',
    plist: 'xml',
    xsd: 'xml',
    xsl: 'xml',
    xslt: 'xml',
    csproj: 'xml',
    pom: 'xml',
    svg: 'svg',
    // 位图图片
    png: 'image',
    jpg: 'image',
    jpeg: 'image',
    gif: 'image',
    webp: 'image',
    ico: 'image',
    bmp: 'image',
    avif: 'image',
    heic: 'image',
    heif: 'image',
    tif: 'image',
    tiff: 'image',
    // 环境、锁与通用配置
    env: 'env',
    lock: 'lock',
    ini: 'config',
    cfg: 'config',
    conf: 'config',
    properties: 'config',
    cmake: 'config',
    mk: 'config',
    mak: 'config',
    nix: 'config',
    tf: 'config',
    hcl: 'config',
    // 办公、压缩与媒体
    pdf: 'pdf',
    csv: 'table',
    tsv: 'table',
    xls: 'table',
    xlsx: 'table',
    ods: 'table',
    zip: 'archive',
    tar: 'archive',
    gz: 'archive',
    tgz: 'archive',
    bz2: 'archive',
    xz: 'archive',
    '7z': 'archive',
    rar: 'archive',
    whl: 'archive',
    deb: 'archive',
    rpm: 'archive',
    dmg: 'archive',
    pkg: 'archive',
    mp3: 'audio',
    wav: 'audio',
    ogg: 'audio',
    flac: 'audio',
    m4a: 'audio',
    aac: 'audio',
    opus: 'audio',
    weba: 'audio',
    mp4: 'video',
    mov: 'video',
    webm: 'video',
    mkv: 'video',
    avi: 'video',
    m4v: 'video',
    // 纯文本
    txt: 'text',
    log: 'text',
    rst: 'text',
    adoc: 'text',
    rtf: 'text',
  }),
);

function extractBasename(nameOrPath: string): string {
  const slashIdx = Math.max(nameOrPath.lastIndexOf('/'), nameOrPath.lastIndexOf('\\'));
  return (slashIdx >= 0 ? nameOrPath.slice(slashIdx + 1) : nameOrPath).toLowerCase();
}

export function classifyFileIcon(
  nameOrPath: string,
  isDir = false,
  expanded = false,
): FileIconKind {
  if (isDir) {
    return expanded ? 'folder_open' : 'folder';
  }
  const name = extractBasename(nameOrPath);
  if (!name) return 'file';

  const exact = EXACT_NAME_MAP.get(name);
  if (exact !== undefined) return exact;

  for (const [prefix, kind] of PREFIX_RULES) {
    if (name.startsWith(prefix)) return kind;
  }

  if (
    (name.startsWith('docker-compose.') || name.startsWith('compose.')) &&
    (name.endsWith('.yml') || name.endsWith('.yaml'))
  ) {
    return 'docker';
  }

  for (const [suffix, kind] of SUFFIX_RULES) {
    if (name.endsWith(suffix)) return kind;
  }

  // 仅当 basename 中存在点且不是仅位于首字符（如 `.hidden`），也不位于末尾时提取扩展名
  const dotIdx = name.lastIndexOf('.');
  if (dotIdx > 0 && dotIdx < name.length - 1) {
    const ext = name.slice(dotIdx + 1);
    const byExt = EXTENSION_MAP.get(ext);
    if (byExt !== undefined) return byExt;
  }

  return 'file';
}
