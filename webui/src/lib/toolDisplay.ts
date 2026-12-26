/** OpenCode-style tool chrome shared by the chat tool rows. */

import { taskArgsSummary } from './subtasks.ts';

export type ToolCategory =
  | 'file'
  | 'edit'
  | 'search'
  | 'terminal'
  | 'globe'
  | 'folder'
  | 'skill'
  | 'todo'
  | 'mcp'
  | 'default';

export function toolCategory(name: string): ToolCategory {
  if (name.startsWith('mcp__')) return 'mcp';
  const norm = name.trim().toLowerCase().replace(/[-_]/g, '');
  if (norm === 'todowrite' || norm === 'todo') return 'todo';
  switch (name.trim().toLowerCase()) {
    case 'read':
    case 'read_file':
      return 'file';
    case 'edit':
    case 'edit_file':
    case 'write':
    case 'write_file':
    case 'create_file':
    case 'search_replace':
    case 'parallel_edit_files':
      return 'edit';
    case 'grep':
    case 'glob':
    case 'code_explore':
      return 'search';
    case 'bash':
    case 'run_command':
      return 'terminal';
    case 'web_fetch':
    case 'web_search':
      return 'globe';
    case 'use_skill':
      return 'skill';
    default:
      return 'default';
  }
}

/** OpenCode inline-tool glyphs: `$` bash, `←` edit, `→` read, `✱` search, `◈` web. */
export function toolGlyph(name: string): string {
  switch (toolCategory(name)) {
    case 'terminal':
      return '$';
    case 'edit':
      return '←';
    case 'file':
      return '→';
    case 'search':
      return '✱';
    case 'globe':
      return '◈';
    default:
      return '⚙';
  }
}

export function jsonArgString(argsJson: string, key: string): string {
  try {
    const parsed = JSON.parse(argsJson) as unknown;
    if (parsed === null || typeof parsed !== 'object') return '';
    const v = (parsed as Record<string, unknown>)[key];
    return typeof v === 'string' ? v : '';
  } catch {
    return '';
  }
}

// Shell tools accept compatibility aliases on the backend (`Command`,
// `CommandLine`, `commandline`, `cmd`; `decripiton`/`description` for
// `summary`; `workdir`/`working_dir` for `cwd`). The wire payload may still
// carry the raw alias, so every display consumer resolves the same set here.
const SHELL_COMMAND_ALIAS_KEYS = ['command', 'cmd', 'commandline', 'script'];
const SHELL_SUMMARY_ALIAS_KEYS = ['summary', 'decripiton', 'description'];
const SHELL_CWD_ALIAS_KEYS = ['cwd', 'workdir', 'working_dir'];
const READ_KEYWORD_ALIAS_KEYS = [
  'keyword', 'keywords', 'keystring', 'key_string', 'key_word', 'KeyString', 'focus', 'anchor', 'query',
];
const TASK_DESCRIPTION_ALIAS_KEYS = ['description', 'desc', 'name', 'title'];

export function pickAliasedString(args: Record<string, unknown>, keys: string[]): string {
  return pickAliasedArgString(args, keys);
}

function pickAliasedArgString(args: Record<string, unknown>, keys: string[]): string {
  for (const key of keys) {
    const exact = args[key];
    if (typeof exact === 'string' && exact.trim()) return exact;
    const foundKey = Object.keys(args).find((candidate) => candidate.toLowerCase() === key.toLowerCase());
    if (!foundKey) continue;
    const value = args[foundKey];
    if (typeof value === 'string' && value.trim()) return value;
  }
  return '';
}


export function shellCommandFromArgsObject(args: Record<string, unknown>): string {
  return pickAliasedString(args, SHELL_COMMAND_ALIAS_KEYS);
}

export function shellSummaryFromArgsObject(args: Record<string, unknown>): string {
  return pickAliasedString(args, SHELL_SUMMARY_ALIAS_KEYS);
}

export function shellCwdFromArgsObject(args: Record<string, unknown>): string {
  return pickAliasedString(args, SHELL_CWD_ALIAS_KEYS);
}

/** Compact lifecycle parameters shown beside the Bash summary. */
export function shellModeParamsFromArgsObject(args: Record<string, unknown>): string[] {
  const out: string[] = [];
  if (args.pty === true) out.push('pty=true');
  const runMode = typeof args.run_mode === 'string' ? args.run_mode.trim() : '';
  if (runMode) out.push(`run_mode=${runMode}`);
  const shell = typeof args.shell === 'string' ? args.shell.trim() : '';
  if (shell && shell !== 'default') out.push(`shell=${shell}`);
  return out;
}

export function jsonShellModeParams(argsJson: string): string[] {
  const obj = parseJsonObject(argsJson);
  return obj ? shellModeParamsFromArgsObject(obj) : [];
}

function parseJsonObject(argsJson: string): Record<string, unknown> | null {
  try {
    const parsed = JSON.parse(argsJson) as unknown;
    if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
    return parsed as Record<string, unknown>;
  } catch {
    return null;
  }
}

export function jsonShellCommand(argsJson: string): string {
  const obj = parseJsonObject(argsJson);
  return obj ? shellCommandFromArgsObject(obj) : '';
}

export function jsonShellSummary(argsJson: string): string {
  const obj = parseJsonObject(argsJson);
  return obj ? shellSummaryFromArgsObject(obj) : '';
}

export type DiffPreviewLine = {
  kind: 'add' | 'del' | 'ctx' | 'meta';
  text: string;
  oldLine?: number;
  newLine?: number;
};

/** Tools whose payload is actually a code change (edit/write/git). Bullet lists
 *  in `code_explore` / skills / grep must never go through the diff highlighter. */
export function toolRendersAsDiff(name: string): boolean {
  switch (name) {
    case 'edit':
    case 'edit_file':
    case 'write':
    case 'write_file':
    case 'create_file':
    case 'search_replace':
    case 'parallel_edit_files':
    case 'bash':
    case 'run_command':
      return true;
    default:
      return false;
  }
}

/** True only for a real unified diff (`diff --git` or `@@ -n,n +n,n @@`).
 *  A leading `-` bullet (`- F3 'memory/…'`) is not a deletion. */
export function looksLikeUnifiedDiff(text: string): boolean {
  if (!text) return false;
  return text.includes('diff --git ') || /(?:^|\n)@@ -\d+/.test(text);
}

function parseHunkStarts(header: string): { oldStart: number; newStart: number } | null {
  let oldStart: number | undefined;
  let newStart: number | undefined;
  for (const tok of header.split(/\s+/)) {
    if (tok.startsWith('-')) {
      const n = Number.parseInt(tok.slice(1).split(',')[0] ?? '', 10);
      if (Number.isFinite(n)) oldStart = n;
    } else if (tok.startsWith('+')) {
      const n = Number.parseInt(tok.slice(1).split(',')[0] ?? '', 10);
      if (Number.isFinite(n)) newStart = n;
    }
  }
  return oldStart != null && newStart != null ? { oldStart, newStart } : null;
}

/** Build a synthetic unified-diff preview from edit args when tool output
 *  has no `@@` hunk (failed edits, write_file stats, etc.). */
export function buildEditArgsDiff(oldStr: string, newStr: string): DiffPreviewLine[] {
  const oldLines = oldStr.replace(/\r\n/g, '\n').split('\n');
  const newLines = newStr.replace(/\r\n/g, '\n').split('\n');
  if (oldLines.length === 0 && newLines.length === 0) return [];
  const header = `@@ -1,${Math.max(oldLines.length, 1)} +1,${Math.max(newLines.length, 1)} @@`;
  const body: string[] = [header];
  for (const line of oldLines) body.push(`-${line}`);
  for (const line of newLines) body.push(`+${line}`);
  return parseDiffPreview(body.join('\n'));
}

/** Format synthetic diff as copyable unified-diff text. */
export function formatEditArgsDiffRaw(oldStr: string, newStr: string): string {
  const oldLines = oldStr.replace(/\r\n/g, '\n').split('\n');
  const newLines = newStr.replace(/\r\n/g, '\n').split('\n');
  const header = `@@ -1,${Math.max(oldLines.length, 1)} +1,${Math.max(newLines.length, 1)} @@`;
  const body: string[] = [header];
  for (const line of oldLines) body.push(`-${line}`);
  for (const line of newLines) body.push(`+${line}`);
  return body.join('\n');
}

export function normalizeToolOutputText(raw: string): string {
  return raw
    .replace(/\\r\\n/g, '\n')
    .replace(/\\n/g, '\n')
    .replace(/\\t/g, '\t')
    .replace(/\\"/g, '"');
}

const DIFF_CACHE_MAX_ENTRIES = 512;
const DIFF_CACHE_MAX_INPUT_CHARS = 256_000;
const DIFF_CACHE_MAX_TOTAL_CHARS = 4 * 1024 * 1024;
const SHELL_AUDIT_CACHE_MAX_ENTRIES = 256;
const SHELL_AUDIT_CACHE_MAX_TOTAL_CHARS = 512 * 1024;

type ResolvedToolDiff = {
  lines: DiffPreviewLine[];
  raw: string;
  source: 'output' | 'args' | 'diagnostic';
};

type LruCharCache<V> = {
  map: Map<string, { value: V; chars: number }>;
  totalChars: number;
  maxEntries: number;
  maxChars: number;
};

function createLruCharCache<V>(maxEntries: number, maxChars: number): LruCharCache<V> {
  return { map: new Map(), totalChars: 0, maxEntries, maxChars };
}

const parseDiffPreviewCache = createLruCharCache<DiffPreviewLine[]>(
  DIFF_CACHE_MAX_ENTRIES,
  DIFF_CACHE_MAX_TOTAL_CHARS,
);
const resolveToolDiffCache = createLruCharCache<ResolvedToolDiff | null>(
  DIFF_CACHE_MAX_ENTRIES,
  DIFF_CACHE_MAX_TOTAL_CHARS,
);

function getLru<V>(cache: LruCharCache<V>, key: string): V | undefined {
  const entry = cache.map.get(key);
  if (entry === undefined) return undefined;
  cache.map.delete(key);
  cache.map.set(key, entry);
  return entry.value;
}

function setLru<V>(cache: LruCharCache<V>, key: string, value: V, weightChars = key.length): void {
  const existing = cache.map.get(key);
  if (existing !== undefined) {
    cache.map.delete(key);
    cache.totalChars -= existing.chars;
  }
  const chars = Math.max(1, weightChars);
  cache.map.set(key, { value, chars });
  cache.totalChars += chars;
  while (
    cache.map.size > cache.maxEntries ||
    (cache.map.size > 1 && cache.totalChars > cache.maxChars)
  ) {
    const oldest = cache.map.keys().next().value;
    if (oldest === undefined) break;
    const evicted = cache.map.get(oldest);
    cache.map.delete(oldest);
    if (evicted) cache.totalChars = Math.max(0, cache.totalChars - evicted.chars);
  }
}

/** Resolve diff lines: prefer real unified diff in output, else old/new args. */
export function resolveToolDiffPreview(
  name: string,
  output: string | undefined,
  args: string | undefined,
  status?: string,
): ResolvedToolDiff | null {
  if (!toolRendersAsDiff(name)) return null;
  const cacheableLen = (output?.length ?? 0) + (args?.length ?? 0);
  const cacheKey =
    cacheableLen <= DIFF_CACHE_MAX_INPUT_CHARS
      ? `${name}\0${status ?? ''}\0${output ?? ''}\0${args ?? ''}`
      : null;
  if (cacheKey !== null && resolveToolDiffCache.map.has(cacheKey)) {
    return getLru(resolveToolDiffCache, cacheKey) ?? null;
  }
  const result = computeResolvedToolDiffPreview(output, args, status);
  if (cacheKey !== null) setLru(resolveToolDiffCache, cacheKey, result, cacheKey.length + (result?.raw.length ?? 0));
  return result;
}

function computeResolvedToolDiffPreview(
  output: string | undefined,
  args: string | undefined,
  status?: string,
): ResolvedToolDiff | null {
  const normalized = output ? normalizeToolOutputText(output) : '';
  // 关键防御：当工具执行成功（status === 'done' 或输出包含明确成功标记 "Edited ... replacements"）时，
  // 哪怕编辑的文件源码中恰好包含字面量字符串 "[Content Mismatch]"（如正在编辑 edit 工具本身），
  // 也绝对不允许将其误判为未写入的失败诊断！
  const isSuccessfulEdit =
    status === 'done' ||
    normalized.includes('> ⏱️ **Cost Time**:') ||
    normalized.includes('Edited ') ||
    /\b\d+\s+replacements?\b/i.test(normalized);
  const isMismatchDiagnostic =
    !isSuccessfulEdit &&
    (normalized.includes('[Content Mismatch]') ||
      normalized.includes('failed. The file was NOT modified'));
  if (normalized && looksLikeUnifiedDiff(normalized)) {
    const lines = parseDiffPreview(normalized);
    if (lines.some((l) => l.kind === 'add' || l.kind === 'del')) {
      return { lines, raw: normalized, source: isMismatchDiagnostic ? 'diagnostic' : 'output' };
    }
  }
  if (!args) return null;
  let oldStr = jsonArgString(args, 'old_string');
  let newStr = jsonArgString(args, 'new_string');
  if (!oldStr && !newStr) {
    // 兼容 `edits` 数组结构（新版 edit 工具支持多处编辑原子提交）
    try {
      const parsed = JSON.parse(args);
      if (Array.isArray(parsed?.edits) && parsed.edits.length > 0) {
        const allOld: string[] = [];
        const allNew: string[] = [];
        for (const e of parsed.edits) {
          if (e && typeof e === 'object') {
            if (typeof e.old_string === 'string') allOld.push(e.old_string);
            if (typeof e.new_string === 'string') allNew.push(e.new_string);
          }
        }
        oldStr = allOld.join('\n');
        newStr = allNew.join('\n');
      }
    } catch {}
  }
  if (!oldStr && !newStr) return null;
  const lines = buildEditArgsDiff(oldStr, newStr);
  if (!lines.some((l) => l.kind === 'add' || l.kind === 'del')) return null;
  return { lines, raw: formatEditArgsDiffRaw(oldStr, newStr), source: isSuccessfulEdit ? 'output' : 'args' };
}

export type ToolDiffStats = {
  additions: number;
  deletions: number;
};

/** Compute additions and deletions (+N -M) for a tool call. */
export function computeToolDiffStats(
  name: string,
  output?: string,
  args?: string,
  status?: string,
): ToolDiffStats | null {
  // 失败/未完成的写工具并未真正修改文件：不得计入折叠行 +N -M 与修改文件汇总。
  // 展开行仍通过 resolveToolDiffPreview(..., status) 展示诊断/失败预览。
  if (status === 'error' || status === 'incomplete') {
    return null;
  }
  const isShell = name === 'bash' || name === 'run_command';
  // 只读 Git 检查（diff/show/log/status）经常和写操作拼在同一命令里，
  // 其 diffstat 输出必须一直留在展开面板，不能污染折叠行统计。
  if (isShell && shellCommandHasReadOnlyGitInspection(args)) return null;
  const diff = resolveToolDiffPreview(name, output, args);
  if (diff && diff.lines.length > 0) {
    let additions = 0;
    let deletions = 0;
    for (const line of diff.lines) {
      if (line.kind === 'add') additions++;
      else if (line.kind === 'del') deletions++;
    }
    if (additions > 0 || deletions > 0) {
      return { additions, deletions };
    }
  }

  // Shell diffstat output (e.g. git commit summary) may only contribute stats
  // when a segment actually writes file CONTENT. Cleanup/fs-only segments like
  // `rm -f msg.txt` after `git commit` must not turn the whole command into a
  // stats source and leak git's summary into folded rows/summaries.
  if (isShell && !shellCommandWritesContent(args)) return null;


  if (output) {
    // 关键防线 2：匹配标准的单行 git diffstat 摘要格式（如 "3 files changed, 15 insertions(+), 2 deletions(-)"）
    // 严禁使用跨换行的 \s+ 导致前一行末尾数字（如 url: .../pull/15）与下一行开头的单词（additions: 3684）发生灾难性跨行拼接！
    const addMatch = /(?:^|[^\w/.-])(\d+)[^\S\r\n]+(?:insertions?|additions?|\(\+\))/im.exec(output);
    const delMatch = /(?:^|[^\w/.-])(\d+)[^\S\r\n]+(?:deletions?|\(-\))/im.exec(output);
    if (addMatch || delMatch) {
      const additions = addMatch ? Number.parseInt(addMatch[1]!, 10) : 0;
      const deletions = delMatch ? Number.parseInt(delMatch[1]!, 10) : 0;
      if (additions > 0 || deletions > 0) {
        return { additions, deletions };
      }
    }
  }

  if (name === 'write' || name === 'write_file' || name === 'create_file') {
    if (args) {
      const content = jsonArgString(args, 'content') || jsonArgString(args, 'code_content');
      if (content) {
        const lineCount = content.replace(/\r\n/g, '\n').split('\n').length;
        return { additions: lineCount, deletions: 0 };
      }
    }
  }

  return null;
}

export type TurnDiffSummary = {
  fileCount: number;
  additions: number;
  deletions: number;
  toolCount: number;
};

/** Shell output that is a unified diff for display only.
 *  `git diff` / `git show` / `git log -p` reuse the edit red/green panel and
 *  must not be counted as files changed. */
export function isViewOnlyShellDiff(
  name: string,
  output?: string,
  args?: string,
): boolean {
  if (name !== 'bash' && name !== 'run_command') return false;
  if (shellCommandWritesContent(args)) return false;
  if (!output) return false;
  return looksLikeUnifiedDiff(normalizeToolOutputText(output));
}

type ShellAuditSegment = {
  words: string[];
  writesFile: boolean;
};

const SHELL_WRITING_COMMANDS = new Set(['patch', 'touch', 'cp', 'mv', 'rm', 'mkdir', 'rmdir']);
const GIT_GLOBAL_OPTIONS_WITH_VALUE = new Set([
  '-C',
  '-c',
  '--git-dir',
  '--work-tree',
  '--namespace',
  '--super-prefix',
  '--config-env',
  '--exec-path',
]);

/**
 * 轻量 shell 分段审计：只识别真正会写工作区文件的命令与未转义重定向。
 * 关键点：尊重单/双引号与 heredoc 正文，避免把 `git commit -F - <<'EOF'` 里的
 * `Co-Authored-By: ... <...>` 或 commit message 中的 `patch/rm/cp` 误判为写文件。
 */
const SHELL_AUDIT_CACHE_MAX_CHARS = 32_000;
const shellAuditCache = createLruCharCache<ShellAuditSegment[]>(
  SHELL_AUDIT_CACHE_MAX_ENTRIES,
  SHELL_AUDIT_CACHE_MAX_TOTAL_CHARS,
);
const writingToolCache = createLruCharCache<boolean>(
  SHELL_AUDIT_CACHE_MAX_ENTRIES,
  SHELL_AUDIT_CACHE_MAX_TOTAL_CHARS,
);

function parseShellAuditSegments(cmd: string): ShellAuditSegment[] {
  const canCache = cmd.length <= SHELL_AUDIT_CACHE_MAX_CHARS;
  if (canCache) {
    const cached = getLru(shellAuditCache, cmd);
    if (cached !== undefined) return cached;
  }
  const segments: ShellAuditSegment[] = [];
  let words: string[] = [];
  let current = '';
  let wordStarted = false;
  let writesFile = false;
  let quote: '"' | "'" | null = null;
  const heredocs: Array<{ delimiter: string; stripTabs: boolean }> = [];
  const pushWord = () => {
    words.push(current);
    current = '';
    wordStarted = false;
  };
  const pushSegment = () => {
    if (wordStarted) pushWord();
    if (words.length > 0 || writesFile) {
      segments.push({ words, writesFile });
    }
    words = [];
    writesFile = false;
  };
  const isNullRedirect = (target: string): boolean => {
    const t = target.trim();
    return t === '/dev/null' || t === '/dev/stdout' || t === '/dev/stderr';
  };
  const n = cmd.length;
  let i = 0;
  while (i < n) {
    const ch = cmd[i]!;
    if (quote) {
      if (ch === '\\' && quote === '"' && i + 1 < n) {
        current += cmd[i + 1];
        i += 2;
        continue;
      }
      if (ch === quote) {
        quote = null;
        i += 1;
        continue;
      }
      current += ch === '\n' ? ' ' : ch;
      i += 1;
      continue;
    }
    if (ch === '\\' && i + 1 < n) {
      current += cmd[i + 1];
      wordStarted = true;
      i += 2;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      wordStarted = true;
      i += 1;
      continue;
    }
    if (ch === '\n') {
      pushSegment();
      i += 1;
      while (heredocs.length > 0 && i < n) {
        const { delimiter, stripTabs } = heredocs.shift()!;
        while (i < n) {
          const lineEnd = cmd.indexOf('\n', i);
          const rawEnd = lineEnd < 0 ? n : lineEnd;
          let line = cmd.slice(i, rawEnd);
          if (stripTabs) line = line.replace(/^\t+/, '');
          i = lineEnd < 0 ? n : lineEnd + 1;
          if (line === delimiter) break;
        }
      }
      continue;
    }
    // heredoc `<<DELIM` / `<<-DELIM`：捕获分隔符并在换行后跳过正文
    if (ch === '<' && cmd[i + 1] === '<' && cmd[i + 2] !== '<') {
      let j = i + 2;
      let stripTabs = false;
      if (cmd[j] === '-') {
        stripTabs = true;
        j += 1;
      }
      while (j < n && (cmd[j] === ' ' || cmd[j] === '\t')) j += 1;
      let delimiter = '';
      let dq: '"' | "'" | null = null;
      while (j < n) {
        const c = cmd[j]!;
        if (dq) {
          if (c === '\\' && dq === '"' && j + 1 < n) {
            delimiter += cmd[j + 1];
            j += 2;
            continue;
          }
          if (c === dq) {
            dq = null;
            j += 1;
            continue;
          }
          delimiter += c;
          j += 1;
          continue;
        }
        if (c === '"' || c === "'") {
          dq = c;
          j += 1;
          continue;
        }
        if (c === '\\' && j + 1 < n) {
          delimiter += cmd[j + 1];
          j += 2;
          continue;
        }
        if (/[\s;&|<>()]/.test(c)) break;
        delimiter += c;
        j += 1;
      }
      if (delimiter) heredocs.push({ delimiter, stripTabs });
      i = j;
      continue;
    }
    if (ch === '>') {
      // 纯 fd 前缀 `2>file` 不进入命令词
      if (wordStarted && /^\d+$/.test(current)) {
        current = '';
        wordStarted = false;
      }
      let j = i + 1;
      if (cmd[j] === '>') j += 1;
      if (cmd[j] === '&') {
        const k = j + 1;
        if (k < n && (/[0-9-]/.test(cmd[k]!))) {
          j = k + 1;
          while (j < n && /[0-9-]/.test(cmd[j]!)) j += 1;
          i = j;
          continue;
        }
        j += 1;
      }
      while (j < n && (cmd[j] === ' ' || cmd[j] === '\t')) j += 1;
      let target = '';
      let tq: '"' | "'" | null = null;
      while (j < n) {
        const c = cmd[j]!;
        if (tq) {
          if (c === '\\' && tq === '"' && j + 1 < n) {
            target += cmd[j + 1];
            j += 2;
            continue;
          }
          if (c === tq) {
            tq = null;
            j += 1;
            continue;
          }
          target += c;
          j += 1;
          continue;
        }
        if (c === '"' || c === "'") {
          tq = c;
          j += 1;
          continue;
        }
        if (c === '\\' && j + 1 < n) {
          target += cmd[j + 1];
          j += 2;
          continue;
        }
        if (/[\s;&|<>()]/.test(c)) break;
        target += c;
        j += 1;
      }
      if (target && !isNullRedirect(target)) writesFile = true;
      i = j;
      continue;
    }
    if (ch === '<') {
      i += 1;
      continue;
    }
    if ((ch === '&' && cmd[i + 1] === '&') || (ch === '|' && cmd[i + 1] === '|')) {
      pushSegment();
      i += 2;
      continue;
    }
    if (ch === ';' || ch === '|' || ch === '&' || ch === '(' || ch === ')') {
      pushSegment();
      i += 1;
      continue;
    }
    if (ch === ' ' || ch === '\t' || ch === '\r') {
      if (wordStarted) pushWord();
      i += 1;
      continue;
    }
    if (ch === '#' && !wordStarted) {
      while (i < n && cmd[i] !== '\n') i += 1;
      continue;
    }
    current += ch;
    wordStarted = true;
    i += 1;
  }
  pushSegment();
  if (canCache) setLru(shellAuditCache, cmd, segments);
  return segments;
}

function stripShellPrefixes(words: string[]): string[] {
  let i = 0;
  while (i < words.length) {
    const w = words[i]!;
    if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(w)) {
      i += 1;
      continue;
    }
    const base = w.split(/[\\/]/).pop()?.toLowerCase() ?? '';
    if (base === 'env' || base === 'sudo' || base === 'command' || base === 'exec' || base === 'time' || base === 'nohup') {
      i += 1;
      while (i < words.length) {
        const next = words[i]!;
        if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(next) || next.startsWith('-')) {
          i += 1;
          if (next === '--') break;
          continue;
        }
        break;
      }
      continue;
    }
    break;
  }
  return words.slice(i);
}

function gitCommandWritesFiles(rest: string[]): boolean {
  let i = 0;
  while (i < rest.length) {
    const w = rest[i]!;
    if (w.startsWith('-')) {
      if (w === '--') {
        i += 1;
        continue;
      }
      if (GIT_GLOBAL_OPTIONS_WITH_VALUE.has(w)) {
        i += 2;
        continue;
      }
      if (/^--(?:git-dir|work-tree|namespace|super-prefix|config-env|exec-path)=/.test(w)) {
        i += 1;
        continue;
      }
      i += 1;
      continue;
    }
    const sub = w.toLowerCase();
    const args = rest.slice(i + 1);
    if (sub === 'apply') {
      // Index-only / inspection apply does not modify the working tree.
      return !args.some((a) =>
        ['--cached', '--stat', '--numstat', '--check', '--summary'].includes(a),
      );
    }
    if (sub === 'restore' || sub === 'mv' || sub === 'rm') return true;
    if (sub === 'checkout') return args.includes('--');
    return false;
  }
  return false;
}

function shellSegmentWritesFiles(segment: ShellAuditSegment): boolean {
  const { command, rest } = shellSegmentCommand(segment);
  if (command === 'git') {
    const parsed = gitSegmentSubcommand(rest);
    // 只读 Git 检查即使把输出重定向到临时文件，也不是工作区内容修改。
    if (parsed && READ_ONLY_GIT_SUBCOMMANDS.has(parsed.sub)) return false;
    return gitCommandWritesFiles(rest);
  }
  if (command === 'diff') return false;
  if (segment.writesFile) return true;
  if (!command) return false;
  if (command === 'sed') {
    return rest.some((w) => /^-[a-zA-Z]*i/.test(w) || w === '--in-place' || w.startsWith('--in-place='));
  }
  return SHELL_WRITING_COMMANDS.has(command);
}

const READ_ONLY_GIT_SUBCOMMANDS = new Set(['diff', 'show', 'log', 'status', 'blame', 'grep']);

function shellSegmentCommand(segment: ShellAuditSegment): { command: string; rest: string[] } {
  const words = stripShellPrefixes(segment.words);
  if (words.length === 0) return { command: '', rest: [] };
  const command = words[0]!.split(/[\\/]/).pop()?.toLowerCase() ?? '';
  return { command, rest: words.slice(1) };
}

function shellCommandHasReadOnlyGitInspection(args?: string): boolean {
  if (!args) return false;
  const cmd = jsonShellCommand(args).trim();
  if (!cmd) return false;
  return parseShellAuditSegments(cmd).some((segment) => {
    const { command, rest } = shellSegmentCommand(segment);
    if (command !== 'git') return false;
    const parsed = gitSegmentSubcommand(rest);
    return parsed !== null && READ_ONLY_GIT_SUBCOMMANDS.has(parsed.sub);
  });
}

function gitSegmentSubcommand(rest: string[]): { sub: string; args: string[] } | null {
  let i = 0;
  while (i < rest.length) {
    const w = rest[i]!;
    if (w === '--') {
      i += 1;
      continue;
    }
    if (w.startsWith('-')) {
      if (GIT_GLOBAL_OPTIONS_WITH_VALUE.has(w)) {
        i += 2;
        continue;
      }
      if (/^--(?:git-dir|work-tree|namespace|super-prefix|config-env|exec-path)=/.test(w)) {
        i += 1;
        continue;
      }
      i += 1;
      continue;
    }
    return { sub: w.toLowerCase(), args: rest.slice(i + 1) };
  }
  return null;
}

/**
 * Segments that write file CONTENT (so shell diffstat output may belong to them),
 * as opposed to cleanup/fs-only mutations like `rm -f temp` or `mkdir`.
 * Keeps `git commit/add/status/diff/log/show` and temp cleanup out of folded stats.
 */
function shellSegmentWritesContent(segment: ShellAuditSegment): boolean {
  const { command, rest } = shellSegmentCommand(segment);
  if (command === 'git') {
    const parsed = gitSegmentSubcommand(rest);
    if (!parsed) return false;
    if (READ_ONLY_GIT_SUBCOMMANDS.has(parsed.sub)) return false;
    if (parsed.sub === 'apply') {
      return !parsed.args.some((a) =>
        ['--stat', '--numstat', '--check', '--summary', '--cached'].includes(a),
      );
    }
    return (
      parsed.sub === 'restore' ||
      parsed.sub === 'mv' ||
      parsed.sub === 'rm' ||
      (parsed.sub === 'checkout' && parsed.args.includes('--'))
    );
  }
  if (command === 'diff') return false;
  if (segment.writesFile) return true;
  if (!command) return false;
  if (command === 'sed') {
    return rest.some((w) => /^-[a-zA-Z]*i/.test(w) || w === '--in-place' || w.startsWith('--in-place='));
  }
  return command === 'patch';
}

function shellCommandWritesContent(args?: string): boolean {
  if (!args) return false;
  const cmd = jsonShellCommand(args).trim();
  if (!cmd) return false;
  return parseShellAuditSegments(cmd).some(shellSegmentWritesContent);
}

/** True only for tools or shell commands that actually mutate/write to the filesystem.
 *  Read-only inspectors like `git diff`, `git log`, `git commit`, `grep`, `read_file` are strictly excluded. */
export function isWritingTool(name: string, args?: string): boolean {
  switch (name) {
    case 'edit':
    case 'edit_file':
    case 'write':
    case 'write_file':
    case 'create_file':
    case 'global_search_replace':
    case 'search_replace':
    case 'parallel_edit_files':
      return true;
    case 'bash':
    case 'run_command': {
      if (!args) return false;
      const canCache = args.length <= SHELL_AUDIT_CACHE_MAX_CHARS;
      const cacheKey = canCache ? `${name}\0${args}` : null;
      if (cacheKey !== null && writingToolCache.map.has(cacheKey)) {
        return getLru(writingToolCache, cacheKey) ?? false;
      }
      const cmd = jsonShellCommand(args).trim();
      const writes = cmd ? parseShellAuditSegments(cmd).some(shellSegmentWritesFiles) : false;
      if (cacheKey !== null) setLru(writingToolCache, cacheKey, writes);
      return writes;
    }
    default:
      return false;
  }
}

/** Collect aggregated diff metrics (total files changed, +N -M) across turn message parts. */
export function collectTurnDiffSummary(
  parts: Array<{
    kind: string;
    tool?: { name: string; output?: string; args?: string; id?: string; status?: string };
  }>,
): TurnDiffSummary | null {
  const toolParts = parts.filter((p) => p.kind === 'tool' && p.tool);
  if (toolParts.length === 0) return null;

  let totalAdditions = 0;
  let totalDeletions = 0;
  let hasDiff = false;
  const editedFiles = new Set<string>();

  for (const p of toolParts) {
    const tool = p.tool!;
    // 只有真正的写/编辑类工具才计入修改文件数与修改行数统计；git diff 等只读检查绝不计入
    if (!isWritingTool(tool.name, tool.args)) {
      continue;
    }
    if (tool.status === 'error' || tool.status === 'incomplete') {
      continue;
    }
    const stats = computeToolDiffStats(tool.name, tool.output, tool.args, tool.status);
    if (stats && (stats.additions > 0 || stats.deletions > 0)) {
      totalAdditions += stats.additions;
      totalDeletions += stats.deletions;
      hasDiff = true;
    }
    const filePath = tool.args
      ? jsonArgString(tool.args, 'file_path') || jsonArgString(tool.args, 'path')
      : '';
    if (filePath) {
      editedFiles.add(filePath);
    } else if (tool.id) {
      editedFiles.add(tool.id);
    }
  }

  if (editedFiles.size === 0) return null;

  return {
    fileCount: editedFiles.size,
    additions: totalAdditions,
    deletions: totalDeletions,
    toolCount: toolParts.length,
  };
}

/** Best-effort unified-diff preview with per-line numbers from `@@` hunks.
 *  `+/-` lines are only colored after a real diff header — never on first sight. */
export function parseDiffPreview(output: string, maxLines = 2000): DiffPreviewLine[] {
  const cacheKey =
    output.length <= DIFF_CACHE_MAX_INPUT_CHARS ? `${maxLines}\0${output}` : null;
  if (cacheKey !== null) {
    const cached = getLru(parseDiffPreviewCache, cacheKey);
    if (cached !== undefined) return cached;
  }
  const raw = output.replace(/\r\n/g, '\n').split('\n');
  const out: DiffPreviewLine[] = [];
  let sawDiff = false;
  let oldLn = 0;
  let newLn = 0;
  let inHunk = false;
  for (const line of raw) {
    if (out.length >= maxLines) break;
    if (
      line.startsWith('diff --git') ||
      line.startsWith('index ') ||
      line.startsWith('--- ') ||
      line.startsWith('+++ ') ||
      line.startsWith('@@')
    ) {
      sawDiff = true;
      if (line.startsWith('@@')) {
        const starts = parseHunkStarts(line);
        if (starts) {
          oldLn = starts.oldStart;
          newLn = starts.newStart;
          inHunk = true;
        }
      } else {
        inHunk = false;
      }
      out.push({ kind: 'meta', text: line });
      continue;
    }
    if (!sawDiff) continue;
    if (line.startsWith('+') && !line.startsWith('+++ ')) {
      out.push({
        kind: 'add',
        text: line,
        newLine: inHunk ? newLn : undefined,
      });
      if (inHunk) newLn += 1;
      continue;
    }
    if (line.startsWith('-') && !line.startsWith('--- ')) {
      out.push({
        kind: 'del',
        text: line,
        oldLine: inHunk ? oldLn : undefined,
      });
      if (inHunk) oldLn += 1;
      continue;
    }
    const isCtx = line.startsWith(' ') || line === '';
    out.push({
      kind: 'ctx',
      text: line,
      oldLine: inHunk && isCtx ? oldLn : undefined,
      newLine: inHunk && isCtx ? newLn : undefined,
    });
    if (inHunk && isCtx) {
      oldLn += 1;
      newLn += 1;
    }
  }
  const result = sawDiff ? out : [];
  if (cacheKey !== null) setLru(parseDiffPreviewCache, cacheKey, result);
  return result;
}

export type StructuredField = {
  key: string;
  value: string;
  multiline: boolean;
};

function tryParseJson(text: string): unknown | undefined {
  const trimmed = text.trim();
  if (!trimmed) return undefined;
  const starts = trimmed[0];
  if (starts !== '{' && starts !== '[' && starts !== '"') return undefined;
  try {
    return JSON.parse(trimmed) as unknown;
  } catch {
    return undefined;
  }
}

function prettyUnknown(value: unknown): string {
  if (typeof value === 'string') {
    const nested = tryParseJson(value);
    if (nested !== undefined && typeof nested !== 'string') {
      return JSON.stringify(nested, null, 2);
    }
    return value;
  }
  if (value === null || value === undefined) return String(value);
  if (typeof value === 'object') return JSON.stringify(value, null, 2);
  return String(value);
}

/** Turn a raw tool-args JSON blob into readable key/value fields.
 * Nested JSON strings and `\n` escapes become real formatted text. */
export function structuredToolFields(raw: string): StructuredField[] | null {
  const parsed = tryParseJson(raw);
  if (parsed === undefined || parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    return null;
  }
  return Object.entries(parsed as Record<string, unknown>).map(([key, val]) => {
    const value = prettyUnknown(val);
    return { key, value, multiline: value.includes('\n') };
  });
}

/** Pretty-print tool args/output: unescape JSON, expand nested strings. */
export function formatToolPayload(raw: string): string {
  if (!raw) return raw;
  const pretty = prettyToolText(raw);
  return pretty.text;
}

/** Copyable code-block body: pretty JSON when the payload parses, else unescaped text. */
export function prettyToolText(raw: string): { text: string; lang: 'json' | 'text' } {
  if (!raw) return { text: '', lang: 'text' };
  const parsed = tryParseJson(raw);
  if (parsed !== undefined && typeof parsed === 'object' && parsed !== null) {
    const copy = { ...(parsed as Record<string, unknown>) };
    if (
      typeof copy.description === 'string' &&
      typeof copy.command === 'string' &&
      copy.description.trim() === copy.command.trim()
    ) {
      delete copy.description;
    }
    return { text: JSON.stringify(copy, null, 2), lang: 'json' };
  }
  if (parsed !== undefined) {
    return { text: JSON.stringify(parsed, null, 2), lang: 'json' };
  }
  return {
    text: raw.replace(/\\r\\n/g, '\n').replace(/\\n/g, '\n').replace(/\\t/g, '\t').replace(/\\"/g, '"'),
    lang: 'text',
  };
}

/** Lower rank is shown first. Unknown keys keep their original order after these. */
const KEY_RANK: Record<string, number> = {
  summary: 0,
  command: 1,
  query: 3,
  keyword: 3,
  pattern: 4,
  file_path: 5,
  path: 6,
  target_directory: 7,
  url: 8,
  name: 9,
  title: 9,
  topic: 10,
  question: 10,
  header: 10,
  symbol: 10,
  action: 11,
  glob: 12,
  plan: 12,
  tasks: 12,
  update: 12,
  lang: 13,
  type: 13,
  context: 15,
  include_ignored: 16,
  offset: 20,
  limit: 21,
  upward: 22,
  downward: 23,
  max_matches: 24,
  line_start: 25,
  line_end: 26,
  confidence: 27,
  priority: 28,
  subagent_type: 29,
  shell: 30,
  run_mode: 31,
  background: 31,
  task_id: 33,
  reason: 34,
  mode: 35,
  options: 36,
  literal: 37,
  case_insensitive: 38,
  word_match: 39,
  old_string: 70,
  new_string: 71,
  content: 72,
  prompt: 73,
  instruction: 74,
  code_content: 75,
  replacement: 76,
  patch: 77,
  diff: 78,
  suggestion: 79,
  suggested_code: 80,
};

const UNKNOWN_KEY_RANK = 40;

/** Map every built-in tool/serde alias key onto its canonical ranking key. */
const CANONICAL_ARG_KEYS: Record<string, string> = {
  decripiton: 'summary',
  description: 'summary',
  cmd: 'command',
  commandline: 'command',
  script: 'command',
  keywords: 'keyword',
  keystring: 'keyword',
  key_string: 'keyword',
  key_word: 'keyword',
  focus: 'keyword',
  anchor: 'keyword',
  filepath: 'file_path',
  filename: 'file_path',
  target_file: 'file_path',
  file: 'file_path',
  cwd: 'path',
  workdir: 'path',
  working_dir: 'path',
  head_limit: 'limit',
  max_results: 'limit',
  match_count: 'max_matches',
  updates: 'update',
  actions: 'update',
  language: 'lang',
  locale: 'lang',
  old_str: 'old_string',
  oldtext: 'old_string',
  search: 'old_string',
  new_str: 'new_string',
  newtext: 'new_string',
  replace: 'new_string',
  file_type: 'type',
  ignore_case: 'case_insensitive',
  i: 'case_insensitive',
  '-i': 'case_insensitive',
  is_regex: 'literal',
  regex: 'literal',
  word: 'word_match',
  '-w': 'word_match',
  whole_word: 'word_match',
  '-c': 'context',
  no_ignore: 'include_ignored',
  show_filtered: 'include_ignored',
  include_filtered: 'include_ignored',
  logs: 'include_logs',
  include_log: 'include_logs',
  agent_type: 'subagent_type',
  role: 'subagent_type',
  tier: 'difficulty',
  level: 'difficulty',
  model_tier: 'difficulty',
  desc: 'title',
};

/** Rank alias keys exactly like their canonical built-in tool parameter names. */
function argKeyRank(key: string): number {
  if (Object.prototype.hasOwnProperty.call(KEY_RANK, key)) return KEY_RANK[key]!;
  const lower = key.toLowerCase();
  const canonical = CANONICAL_ARG_KEYS[lower] ?? lower;
  if (Object.prototype.hasOwnProperty.call(KEY_RANK, canonical)) return KEY_RANK[canonical]!;
  if (SHELL_SUMMARY_ALIAS_KEYS.includes(lower)) return KEY_RANK.summary!;
  if (SHELL_COMMAND_ALIAS_KEYS.includes(lower)) return KEY_RANK.command!;
  if (SHELL_CWD_ALIAS_KEYS.includes(lower)) return KEY_RANK.path!;
  return UNKNOWN_KEY_RANK;
}

function stringifyCompactJson(val: unknown): string {
  if (val === null || val === undefined) return 'null';
  if (typeof val === 'number' || typeof val === 'boolean') return String(val);
  if (typeof val === 'string') return JSON.stringify(val);
  if (Array.isArray(val)) {
    return '[' + val.map(stringifyCompactJson).join(', ') + ']';
  }
  if (typeof val === 'object') {
    const rawEntries = Object.entries(val as Record<string, unknown>);
    const formatted = rawEntries.map(([k, v], idx) => ({
      fieldStr: `${JSON.stringify(k)}: ${stringifyCompactJson(v)}`,
      idx,
      rank: argKeyRank(k),
    }));
    formatted.sort((a, b) => a.rank - b.rank || a.idx - b.idx);
    return '{' + formatted.map((f) => f.fieldStr).join(', ') + '}';
  }
  return JSON.stringify(String(val));
}

/**
 * Format a tool argument JSON blob into a single-line, key-sorted JSON string.
 * Values are never shortened: the collapsed header relies on CSS ellipsis, and
 * the expanded body shows the same full payload.
 */
export function formatToolCompactJson(argsJson: string): string {
  const trimmed = argsJson.trim();
  if (!trimmed) return '';

  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return trimmed.replace(/\s+/g, ' ');
  }

  if (parsed === null || parsed === undefined) return '';
  if (typeof parsed !== 'object') return String(parsed);

  if (Array.isArray(parsed) && parsed.length === 0) return '';
  if (!Array.isArray(parsed) && Object.keys(parsed).length === 0) return '';

  return stringifyCompactJson(parsed);
}

/**
 * Returns a human-friendly single-line summary of a tool call's arguments
 * for the tool header row. Renders as a single-line JSON with long values
 * abbreviated, making offset, limit, and file paths immediately visible
 * across repeated calls so users don't mistake iterative reading for a loop.
 */
export type JsonTone = 'punct' | 'key' | 'string' | 'number' | 'boolean' | 'null';

export interface JsonSpan {
  text: string;
  tone: JsonTone;
}

/** Split a single-line JSON preview into key/value spans. Non-JSON returns null. */
export function colorizeInlineJson(line: string): JsonSpan[] | null {
  const start = line.trimStart();
  if (!start.startsWith('{') && !start.startsWith('[')) return null;
  const out: JsonSpan[] = [];
  const push = (text: string, tone: JsonTone) => {
    if (!text) return;
    const last = out[out.length - 1];
    if (last && last.tone === tone) last.text += text;
    else out.push({ text, tone });
  };
  const n = line.length;
  let i = 0;
  while (i < n) {
    const c = line[i]!;
    if (c === ' ' || c === '\t' || c === '\n' || c === '\r') {
      push(c, 'punct');
      i += 1;
      continue;
    }
    if (c === '{' || c === '}' || c === '[' || c === ']' || c === ',' || c === ':') {
      push(c, 'punct');
      i += 1;
      continue;
    }
    if (c === '"') {
      let j = i + 1;
      while (j < n) {
        if (line[j] === '\\') {
          j += 2;
          continue;
        }
        if (line[j] === '"') {
          j += 1;
          break;
        }
        j += 1;
      }
      let k = j;
      while (k < n && (line[k] === ' ' || line[k] === '\t')) k += 1;
      push(line.slice(i, j), line[k] === ':' ? 'key' : 'string');
      i = j;
      continue;
    }
    let j = i;
    while (j < n && !' \t\n\r{}[],:'.includes(line[j]!)) j += 1;
    const word = line.slice(i, j);
    const tone: JsonTone =
      word === 'true' || word === 'false'
        ? 'boolean'
        : word === 'null'
          ? 'null'
          : /^-?\d/.test(word)
            ? 'number'
            : 'punct';
    push(word, tone);
    i = j;
  }
  return out;
}

export function formatToolDetail(name: string, argsJson: string): string {
  if (name === 'task') {
    const summary = taskArgsSummary(argsJson);
    if (summary) {
      try {
        const v = JSON.parse(argsJson) as Record<string, unknown>;
        const n = (v.tasks as unknown[])?.length ?? 0;
        return n > 0 ? `${n} subagents` : summary;
      } catch {
        return summary;
      }
    }
  }
  return formatToolCompactJson(argsJson);
}

function basenameOfPath(value: string): string {
  // Normalize both separators, then keep the rightmost non-empty segment.
  // Works for directories, file paths and slash/backslash-shaped artifact ids.
  const clean = value.trim().replace(/[\\/]+$/, '');
  if (!clean) return '';
  const parts = clean.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || clean;
}

function displayBool(value: unknown): boolean | null {
  if (typeof value === 'boolean') return value;
  if (typeof value === 'string') {
    const s = value.trim().toLowerCase();
    if (s === 'true' || s === '1' || s === 'yes' || s === 'on') return true;
    if (s === 'false' || s === '0' || s === 'no' || s === 'off') return false;
  }
  return null;
}

function finiteNumber(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (typeof value === 'string' && value.trim() !== '') {
    const n = Number(value);
    return Number.isFinite(n) ? n : null;
  }
  return null;
}

/**
 * Mobile / compact tool-row summary: only the parameter a developer needs at a glance.
 * - Read: `app.css 123-567` (file name + requested line range)
 * - Edit / Write: `app.css` (last path segment)
 * - Shell: the first command line
 * - Other tools: path/query/url if present, else a short compact JSON preview.
 * The expanded body still renders the complete argument payload.
 */
export function compactToolDetail(name: string, argsJson: string): string {
  const trimmed = argsJson.trim();
  if (!trimmed) return '';
  let args: Record<string, unknown>;
  try {
    const parsed = JSON.parse(trimmed) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return trimmed.replace(/\s+/g, ' ').slice(0, 80);
    }
    args = parsed as Record<string, unknown>;
  } catch {
    return trimmed.replace(/\s+/g, ' ').slice(0, 80);
  }

  const norm = name.trim().toLowerCase().replace(/[-_]/g, '');
  const pathKeys = [
    'path', 'file_path', 'filepath', 'filePath', 'file', 'target_file', 'targetFile',
    'filename', 'fileName', 'dir', 'directory', 'cwd', 'workdir', 'working_dir', 'artifact_id', 'artifactid', 'artifact',
  ];
  let path = '';
  for (const key of pathKeys) {
    const value = args[key];
    if (typeof value === 'string' && value.trim()) { path = value; break; }
  }
  if (!path) path = shellCwdFromArgsObject(args);
  // Some edit tools only put the path inside the edits array.
  if (!path && Array.isArray(args.edits)) {
    for (const edit of args.edits) {
      if (edit && typeof edit === 'object') {
        const row = edit as Record<string, unknown>;
        const value = row.path ?? row.file_path ?? row.filePath ?? row.file;
        if (typeof value === 'string' && value.trim()) { path = value; break; }
      }
    }
  }
  const base = path ? basenameOfPath(path) : '';

  if (norm === 'read' || norm === 'readfile') {
    const offset =
      finiteNumber(args.offset) ?? finiteNumber(args.start_line) ?? finiteNumber(args.start) ?? finiteNumber(args.line_start);
    const limit = finiteNumber(args.limit);
    const end =
      finiteNumber(args.end_line) ?? finiteNumber(args.end) ?? finiteNumber(args.line_end) ??
      (offset != null && offset >= 0 && limit != null ? offset + limit - 1 : null);
    const keyword = pickAliasedArgString(args, READ_KEYWORD_ALIAS_KEYS).trim();
    const keywordText = keyword ? keyword.split(/\r?\n/)[0].slice(0, 50) : '';
    if (base) {
      if (offset != null && end != null) return `${base} ${offset}-${end}`;
      if (offset != null) return `${base} ${offset}+`;
      if (limit != null) return `${base} 1-${limit}`;
      if (keywordText) return `${base} ${keywordText}`;
      return base;
    }
    if (keywordText) return keywordText;
  }

  if (base && [
    'edit', 'editfile', 'write', 'writefile', 'createfile',
    'searchreplace', 'paralleleditfiles',
  ].includes(norm)) {
    const edits = objectArray(args.edits);
    return edits.length > 1 ? `${base} ×${edits.length}` : base;
  }

  // Todo / ask / config / report rows use the same compact display logic.
  if (norm === 'todowrite' || norm === 'todo') {
    const text = compactToolDisplay(name, argsJson).params.map((part) => part.text).join('').trim();
    if (text) return text;
  }
  if (norm === 'requestuserinput') {
    const questions = objectArray(args.questions);
    const first = questions[0] ?? args;
    const header = pickAliasedArgString(first, ['header']).trim();
    const question = pickAliasedArgString(first, ['question']).trim();
    const text = header && question ? `${header}: ${question}` : header || question;
    if (text) return text.slice(0, 100);
  }
  if (norm === 'jeikcodeconfig' || norm === 'jeikcodeconfigguide' || norm === 'jeikcodeconfigreload') {
    const action = pickAliasedArgString(args, ['action', 'actions']).trim() || (args.topic ? 'guide' : '');
    const topic = pickAliasedArgString(args, ['topic']).trim();
    const lang = pickAliasedArgString(args, ['lang', 'language', 'locale']).trim();
    return [action, topic, lang ? `(${lang})` : ''].filter(Boolean).join(' ');
  }
  if (norm === 'reportfinding') {
    const priority = pickAliasedArgString(args, ['priority']).trim();
    const title = pickAliasedArgString(args, ['title']).trim();
    const text = [priority, title].filter(Boolean).join(' ');
    if (text) return text.slice(0, 100);
  }

  // Search tools: the pair that matters is the scanned directory and the matcher.
  if (['grep', 'glob', 'codeexplore', 'codesearch', 'search'].includes(norm)) {
    const matcher = args.pattern ?? args.query ?? args.glob ?? args.expression;
    let matcherText = typeof matcher === 'string' ? matcher.trim().split(/\r?\n/)[0].slice(0, 80) : '';
    const globFilter = norm === 'grep' && typeof args.glob === 'string' ? args.glob.trim() : '';
    if (globFilter && matcherText && matcherText !== globFilter) {
      matcherText = `${matcherText} [${globFilter}]`;
    }
    if (base && matcherText) return `${base} · ${matcherText}`;
    if (matcherText) return matcherText;
    if (base) return base;
  }

  if (norm === 'taskctl') {
    const text = taskCtlParamParts(args).map((p) => p.text).join('');
    if (text) return text;
  }

  const command = shellCommandFromArgsObject(args);
  if (command.trim()) {
    return command.trim().split(/\r?\n/)[0].slice(0, 80);
  }

  const query = args.query ?? args.pattern ?? args.url ?? args.expression;
  if (typeof query === 'string' && query.trim()) {
    return `${base ? base + ' · ' : ''}${query.trim().split(/\r?\n/)[0].slice(0, 80)}`;
  }

  if (base) return base;
  return formatToolDetail(name, argsJson).slice(0, 100);
}

/** Semantic tones for the one-line tool header. Only the key value is tinted. */
export type ToolTone =
  | 'name'
  | 'summary'
  | 'path'
  | 'range'
  | 'pattern'
  | 'command'
  | 'url'
  | 'count'
  | 'priority'
  | 'title'
  | 'meta'
  | 'mcp'
  | 'danger'
  | 'punct';

export interface ToolTextPart {
  text: string;
  tone: ToolTone;
}

export interface ToolDisplay {
  /** Description first: front-end alias, bash summary, or first task label. */
  description: ToolTextPart[];
  /** Key parameter second; long values are ellipsized by the container. */
  params: ToolTextPart[];
  /** Short-name priority computed from the formal tool alias so `-ing` verbs never lose `is-short` priority. */
  isShort?: boolean;
}

export interface CompactToolDisplayOptions {
  /** Task rows may only have SubtaskPanel data, not the raw `tasks` args. */
  subtaskCount?: number;
  firstSubtaskDescription?: string;
  /** When true, swap the leading tool alias to its progressive `-ing` verb while keeping `isShort` locked to the formal alias. */
  running?: boolean;
}

/** Progressive running verbs aligned across WebUI and TUI; `Task` stays concise (`Running`) for narrow mobile rows. */
const FRONTEND_RUNNING_VERBS: Record<string, string> = {
  read: 'Reading',
  read_file: 'Reading',
  edit: 'Editing',
  edit_file: 'Editing',
  apply_patch: 'Editing',
  search_replace: 'Editing',
  global_search_replace: 'Editing',
  parallel_edit_files: 'Editing',
  write: 'Writing',
  write_file: 'Writing',
  create_file: 'Writing',
  bash: 'Running',
  run_command: 'Running',
  shell: 'Running',
  task_ctl: 'Running',
  taskctl: 'Running',
  grep: 'Searching',
  glob: 'Searching',
  code_explore: 'Searching',
  repo_map: 'Searching',
  web_search: 'Searching',
  web_fetch: 'Fetching',
  request_user_input: 'Asking',
  todo_write: 'Updating',
  todowrite: 'Updating',
  todo: 'Updating',
  jeikcode_config: 'Reading',
  jeikcode_config_guide: 'Reading',
  jeikcode_config_reload: 'Reloading',
  report_finding: 'Reporting',
  wait: 'Waiting',
  task: 'Running',
};

export function frontendToolRunningLabel(name: string): string | null {
  const lower = name.trim().toLowerCase();
  if (!lower || lower.startsWith('mcp__')) return null;
  return FRONTEND_RUNNING_VERBS[lower] ?? null;
}

/** Front-end-only aliases. Backend tool names are never rewritten. */
const FRONTEND_TOOL_ALIASES: Record<string, string> = {
  read: 'Read',
  read_file: 'Read',
  edit: 'Edit',
  edit_file: 'Edit',
  write: 'Write',
  write_file: 'Write',
  create_file: 'Write',
  bash: 'Bash',
  run_command: 'Bash',
  task_ctl: 'TaskCtl',
  taskctl: 'TaskCtl',
  long_bash_keyword_actions: 'Keywords',
  grep: 'Grep',
  glob: 'Glob',
  code_explore: 'Explore',
  todo_write: 'Todo',
  todowrite: 'Todo',
  todo: 'Todo',
  jeikcode_config: 'Config',
  jeikcode_config_guide: 'Config',
  jeikcode_config_reload: 'Config',
  request_user_input: 'Ask',
  task: 'Task',
  use_skill: 'Skill',
  web_fetch: 'Fetch',
  web_search: 'Search',
  report_finding: 'Finding',
};

function pascalToolName(name: string): string {
  const trimmed = name.trim();
  return trimmed
    .split('_')
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join('') || trimmed;
}

/**
 * Display identity for a tool. MCP names become the real `server / tool`
 * instead of a dead "MCP" string. Unknown names fall back to PascalCase.
 */
export function frontendToolAlias(name: string): string {
  const trimmed = name.trim();
  const lower = trimmed.toLowerCase();
  if (lower.startsWith('mcp__')) {
    const rest = trimmed.slice('mcp__'.length);
    const parts = rest.split('__');
    if (parts.length >= 2) {
      return `${parts[0]} / ${parts.slice(1).join('__')}`;
    }
    return rest || 'MCP';
  }
  return FRONTEND_TOOL_ALIASES[lower] ?? pascalToolName(trimmed);
}

function mcpDescription(name: string): ToolTextPart[] {
  const rest = name.trim().slice('mcp__'.length);
  const parts = rest.split('__');
  if (parts.length >= 2) {
    return [
      { text: parts[0]!, tone: 'mcp' },
      { text: ' / ', tone: 'punct' },
      { text: parts.slice(1).join('__'), tone: 'mcp' },
    ];
  }
  return [{ text: rest || 'MCP', tone: 'name' }];
}

/**
 * 计算显示字符串的近似半角视觉宽度（ASCII 计 1，CJK / 全角 / emoji 计 2）。
 */
function displayWidthUnits(text: string): number {
  let units = 0;
  for (const ch of text) {
    const cp = ch.codePointAt(0) ?? 0;
    const isWide =
      cp >= 0x1100 &&
      (cp <= 0x115f ||
        cp === 0x2329 ||
        cp === 0x232a ||
        (cp >= 0x2e80 && cp <= 0xa4cf && cp !== 0x303f) ||
        (cp >= 0xac00 && cp <= 0xd7a3) ||
        (cp >= 0xf900 && cp <= 0xfaff) ||
        (cp >= 0xfe10 && cp <= 0xfe6f) ||
        (cp >= 0xff00 && cp <= 0xff60) ||
        (cp >= 0xffe0 && cp <= 0xffe6) ||
        cp >= 0x1f000);
    units += isWide ? 2 : 1;
  }
  return units;
}

/**
 * 短名判定：按渲染后显示名去掉空白与分隔符（` ` `/` `·` `_` `-`）后的视觉宽度 <= 8。
 * 覆盖所有内置短别名（Read/Grep/Bash/Edit/Write/Fetch/Skill/Config/Search/Explore/Finding/Keywords 等）
 * 及短 MCP 名（如 `fs / read`），在折叠行内绝对优先展示完整，绝不被长参数挤压；
 * 更长的名称（如 `CodeExplore`、带中文摘要的 `Bash · 构建项目`、长 MCP `server / tool`）
 * 则在必要时按自然宽度让位于参数可读底线。
 */
export function isShortToolName(displayText: string): boolean {
  const stripped = displayText.replace(/[\s/·_-]+/g, '');
  const units = displayWidthUnits(stripped);
  return units > 0 && units <= 8;
}

export function isShortToolDescription(parts: ToolTextPart[]): boolean {
  return isShortToolName(parts.map((p) => p.text).join(''));
}

function firstLine(text: string, max = 120): string {
  const line = text.trim().split(/\r?\n/, 1)[0] ?? '';
  return line.length > max ? line.slice(0, max - 1) + '…' : line;
}

function displayFetchUrl(raw: string): string {
  return raw.replace(/^https?:\/\//i, '').replace(/\/+$/, '');
}

function toneForKey(key: string): ToolTone {
  switch (key) {
    case 'path':
    case 'file_path':
    case 'filepath':
    case 'filePath':
    case 'file':
    case 'target_file':
    case 'targetFile':
    case 'filename':
    case 'fileName':
    case 'dir':
    case 'directory':
      return 'path';
    case 'url':
      return 'url';
    case 'command':
    case 'cmd':
      return 'command';
    case 'query':
    case 'pattern':
    case 'glob':
    case 'expression':
    case 'name':
    case 'prompt':
      return 'pattern';
    default:
      return 'meta';
  }
}

function firstMappedString(
  args: Record<string, unknown>,
  keys: string[],
): { key: string; value: string } | null {
  for (const key of keys) {
    const value = args[key];
    if (typeof value === 'string' && value.trim()) {
      return { key, value };
    }
  }
  return null;
}

function objectArray(value: unknown): Record<string, unknown>[] {
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is Record<string, unknown> =>
    Boolean(item) && typeof item === 'object' && !Array.isArray(item),
  );
}

/** Todo payloads may arrive as arrays or as one stringified array layer. */
function todoArray(value: unknown): unknown[] {
  if (Array.isArray(value)) return value;
  if (typeof value === 'string' && value.trim().startsWith('[')) {
    try {
      const parsed = JSON.parse(value) as unknown;
      if (Array.isArray(parsed)) return parsed;
    } catch {
      // fall through
    }
  }
  return [];
}

function todoItemLabel(item: unknown): string {
  if (typeof item === 'string') return item.trim();
  if (!item || typeof item !== 'object' || Array.isArray(item)) return '';
  const row = item as Record<string, unknown>;
  for (const key of ['content', 'title', 'task', 'new_content', 'new_title', 'add']) {
    const value = row[key];
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return '';
}

function separator(text = ' · '): ToolTextPart {
  return { text, tone: 'punct' };
}

function taskCtlParamParts(args: Record<string, unknown>): ToolTextPart[] {
  const out: ToolTextPart[] = [];
  const action = typeof args.action === 'string' ? args.action.trim() : '';
  const taskId = typeof args.task_id === 'string' ? args.task_id.trim() : '';
  const reason = typeof args.reason === 'string' ? firstLine(args.reason.trim(), 90) : '';
  if (action) out.push({ text: action, tone: 'command' });
  if (taskId) {
    if (out.length) out.push(separator());
    out.push({ text: taskId, tone: 'meta' });
  }
  if (reason) {
    if (out.length) out.push(separator());
    out.push({ text: reason, tone: 'summary' });
  }
  return out;
}

function finalizeToolDisplay(
  name: string,
  description: ToolTextPart[],
  params: ToolTextPart[],
  running?: boolean,
): ToolDisplay {
  // 始终基于正式别名判定短名优先级，避免进入 `-ing`（如 `Searching` 宽于 8）后丢失 `is-short`。
  const isShort = isShortToolDescription(description);
  if (running) {
    const runningLabel = frontendToolRunningLabel(name);
    if (runningLabel && description[0]?.tone === 'name') {
      const next = description.slice();
      next[0] = { ...next[0], text: runningLabel };
      return { description: next, params, isShort };
    }
  }
  return { description, params, isShort };
}

/**
 * Collapsed-row display: description first, key parameter second. The returned
 * parts carry semantic tones; CSS ellipsizes the parameter container as a whole,
 * so the right-side status/time never wrap to another line.
 */
export function compactToolDisplay(
  name: string,
  argsJson: string,
  opts: CompactToolDisplayOptions = {},
): ToolDisplay {
  const base = compactToolDisplayFormal(name, argsJson, opts);
  return finalizeToolDisplay(name, base.description, base.params, opts.running);
}

function compactToolDisplayFormal(
  name: string,
  argsJson: string,
  opts: CompactToolDisplayOptions = {},
): ToolDisplay {
  const description: ToolTextPart[] = [{ text: frontendToolAlias(name), tone: 'name' }];
  const params: ToolTextPart[] = [];
  const trimmed = (argsJson ?? '').trim();
  if (!trimmed) {
    // Task rows can be rendered from SubtaskPanel data alone (no raw args).
    if (name.trim().toLowerCase() === 'task') {
      if (opts.firstSubtaskDescription) {
        description.push(separator());
        description.push({ text: opts.firstSubtaskDescription, tone: 'summary' });
      }
      if ((opts.subtaskCount ?? 0) > 1) {
        params.push({ text: `×${opts.subtaskCount}`, tone: 'count' });
      }
    }
    return { description, params };
  }

  let args: Record<string, unknown>;
  try {
    const parsed = JSON.parse(trimmed) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { description, params };
    }
    args = parsed as Record<string, unknown>;
  } catch {
    return { description, params };
  }

  const norm = name.trim().toLowerCase().replace(/[-_]/g, '');
  if (name.trim().toLowerCase().startsWith('mcp__')) {
    description.splice(0, description.length, ...mcpDescription(name));
    const arg = firstMappedString(args, [
      'query', 'pattern', 'url', 'path', 'file_path', 'file', 'name', 'prompt', 'command',
    ]);
    if (arg) {
      params.push({
        text: arg.key === 'url' ? displayFetchUrl(arg.value) : arg.value,
        tone: toneForKey(arg.key),
      });
    }
    return { description, params };
  }

  const pathKeys = [
    'path', 'file_path', 'filepath', 'filePath', 'file', 'target_file', 'targetFile',
    'filename', 'fileName', 'dir', 'directory', 'cwd', 'workdir', 'working_dir', 'artifact_id', 'artifactid', 'artifact',
  ];
  let path = '';
  for (const key of pathKeys) {
    const value = args[key];
    if (typeof value === 'string' && value.trim()) { path = value; break; }
  }
  if (!path) path = shellCwdFromArgsObject(args);
  if (!path && Array.isArray(args.edits)) {
    for (const edit of args.edits) {
      if (edit && typeof edit === 'object') {
        const row = edit as Record<string, unknown>;
        const value = row.path ?? row.file_path ?? row.filePath ?? row.file;
        if (typeof value === 'string' && value.trim()) { path = value; break; }
      }
    }
  }
  const base = path ? basenameOfPath(path) : '';

  if (norm === 'bash' || norm === 'runcommand') {
    const summary = shellSummaryFromArgsObject(args).trim();
    if (summary) {
      description.push({ text: ' ', tone: 'punct' });
      description.push({ text: summary, tone: 'summary' });
    }
    const modeParams = shellModeParamsFromArgsObject(args);
    if (modeParams.length) {
      modeParams.forEach((text, index) => {
        if (index) params.push({ text: ' ', tone: 'punct' });
        params.push({ text, tone: 'meta' });
      });
    } else {
      const command = shellCommandFromArgsObject(args);
      if (command.trim()) {
        params.push({ text: firstLine(command), tone: 'command' });
      }
    }
    return { description, params };
  }

  if (norm === 'taskctl') {
    params.push(...taskCtlParamParts(args));
    return { description, params };
  }

  if (norm === 'longbashkeywordactions') {
    const action = typeof args.action === 'string' ? args.action.toLowerCase() : '';
    const keyword = args.keyword;
    const mark = action === 'delete' ? '−' : action === 'add' ? '+' : (action || '');
    if (mark) params.push({ text: mark, tone: action === 'delete' ? 'danger' : 'command' });
    if (typeof keyword === 'string' && keyword.trim()) {
      if (params.length) params.push({ text: ' ', tone: 'punct' });
      params.push({ text: keyword.trim(), tone: 'pattern' });
    }
    if (args.global === true) {
      params.push(separator());
      params.push({ text: 'global', tone: 'meta' });
    }
    return { description, params };
  }

  if (norm === 'read' || norm === 'readfile') {
    if (base) params.push({ text: base, tone: 'path' });
    const offset =
      finiteNumber(args.offset) ?? finiteNumber(args.start_line) ?? finiteNumber(args.start) ?? finiteNumber(args.line_start);
    const limit = finiteNumber(args.limit);
    const end =
      finiteNumber(args.end_line) ?? finiteNumber(args.end) ?? finiteNumber(args.line_end) ??
      (offset != null && offset >= 0 && limit != null ? offset + limit - 1 : null);
    const range = offset != null && end != null ? `${offset}-${end}` : offset != null ? `${offset}+` : limit != null ? `1-${limit}` : '';
    if (range) {
      if (params.length) params.push({ text: ' ', tone: 'punct' });
      params.push({ text: range, tone: 'range' });
    }
    const keyword = pickAliasedArgString(args, READ_KEYWORD_ALIAS_KEYS).trim();
    if (keyword) {
      if (params.length) params.push(separator());
      params.push({ text: firstLine(keyword, 80), tone: 'pattern' });
    }
    return { description, params };
  }

  if (['edit', 'editfile', 'write', 'writefile', 'createfile', 'searchreplace', 'paralleleditfiles'].includes(norm)) {
    if (base) params.push({ text: base, tone: 'path' });
    const edits = objectArray(args.edits);
    if (edits.length > 1) {
      if (params.length) params.push({ text: ' ', tone: 'punct' });
      params.push({ text: `×${edits.length}`, tone: 'count' });
    }
    return { description, params };
  }

  if (['grep', 'glob', 'codeexplore', 'codesearch', 'search'].includes(norm)) {
    const matcher = args.pattern ?? args.query ?? args.glob ?? args.expression;
    const matcherText = typeof matcher === 'string' ? firstLine(matcher.trim(), 160) : '';
    const showPath = base && path.trim() !== '.' && path.trim() !== './';
    if (showPath) params.push({ text: base, tone: 'path' });
    if (matcherText) {
      if (params.length) params.push(separator());
      params.push({ text: matcherText, tone: 'pattern' });
    }
    if (norm === 'grep') {
      const globFilter = typeof args.glob === 'string' ? args.glob.trim() : '';
      if (globFilter && globFilter !== matcherText) {
        if (params.length) params.push({ text: ' ', tone: 'punct' });
        params.push({ text: `[${globFilter}]`, tone: 'meta' });
      }
      const fileType = pickAliasedArgString(args, ['type', 'file_type']).trim();
      if (fileType) {
        if (params.length) params.push({ text: ' ', tone: 'punct' });
        params.push({ text: `<${fileType}>`, tone: 'meta' });
      }
      const flags: string[] = [];
      if (pickAliasedArgString(args, ['output_mode']).trim() && pickAliasedArgString(args, ['output_mode']).trim() !== 'content') {
        flags.push(pickAliasedArgString(args, ['output_mode']).trim());
      }
      const caseInsensitive = displayBool(args.case_insensitive ?? args.ignore_case ?? args.i ?? args['-i']);
      if (caseInsensitive === true) flags.push('-i');
      const wordMatch = displayBool(args.word_match ?? args.whole_word ?? args.word ?? args['-w']);
      if (wordMatch === true) flags.push('-w');
      const literalRaw = displayBool(args.literal);
      const legacyRegexRaw = displayBool(args.is_regex ?? args.regex);
      const literalMode = literalRaw ?? (legacyRegexRaw == null ? null : !legacyRegexRaw);
      if (literalMode === true) flags.push('literal');
      else if (literalRaw === false || legacyRegexRaw === true) flags.push('regex');
      const limit = finiteNumber(args.limit) ?? finiteNumber(args.max_results) ?? finiteNumber(args.head_limit);
      if (limit != null && limit !== 100) flags.push(`limit ${limit}`);
      const context = finiteNumber(args.context ?? args['-C']);
      if (context != null) flags.push(`-C${context}`);
      const offset = finiteNumber(args.offset);
      if (offset != null && offset > 0) flags.push(`offset ${offset}`);
      if (flags.length) {
        if (params.length) params.push({ text: ' ', tone: 'punct' });
        params.push({ text: flags.join(' '), tone: 'meta' });
      }
    }
    if (norm === 'glob') {
      const limit = finiteNumber(args.limit);
      if (limit != null && limit !== 100) {
        if (params.length) params.push(separator());
        params.push({ text: `limit ${limit}`, tone: 'meta' });
      }
    }
    return { description, params };
  }

  if (norm === 'todo' || norm === 'todowrite') {
    const plan = todoArray(args.plan);
    const todos = todoArray(args.todos);
    const update = todoArray(args.update).length ? todoArray(args.update) : todoArray(args.updates);
    const actions = todoArray(args.actions);
    const rows = plan.length ? plan : todos.length ? todos : update.length ? update : actions;
    const labels = rows.map(todoItemLabel).filter(Boolean);
    if (labels[0]) {
      params.push({ text: firstLine(labels[0], 90), tone: 'title' });
    } else if (args.list === true || args.action === 'list') {
      params.push({ text: 'list', tone: 'command' });
    } else if (args.clear === true || args.action === 'clear') {
      params.push({ text: 'clear', tone: 'danger' });
    } else if (typeof args.action === 'string' && args.action.trim()) {
      params.push({ text: args.action.trim(), tone: 'command' });
    } else if (typeof args.content === 'string' && args.content.trim()) {
      params.push({ text: firstLine(args.content.trim(), 90), tone: 'title' });
    }
    if (rows.length > 1) {
      if (params.length) params.push(separator());
      params.push({ text: `×${rows.length}`, tone: 'count' });
    }
    if (plan.length && update.length) {
      params.push(separator());
      params.push({ text: `${update.length} update${update.length > 1 ? 's' : ''}`, tone: 'meta' });
    }
    return { description, params };
  }

  if (norm === 'jeikcodeconfig' || norm === 'jeikcodeconfigguide' || norm === 'jeikcodeconfigreload') {
    const action =
      pickAliasedArgString(args, ['action', 'actions']).trim() || (args.topic ? 'guide' : '');
    const topic = pickAliasedArgString(args, ['topic']).trim();
    const lang = pickAliasedArgString(args, ['lang', 'language', 'locale']).trim();
    if (action) params.push({ text: action, tone: 'command' });
    if (topic) {
      if (params.length) params.push({ text: ' ', tone: 'punct' });
      params.push({ text: topic, tone: 'meta' });
    }
    if (lang) {
      if (params.length) params.push({ text: ' ', tone: 'punct' });
      params.push({ text: `(${lang})`, tone: 'meta' });
    }
    return { description, params };
  }

  if (norm === 'requestuserinput') {
    const questions = objectArray(args.questions);
    const first = questions[0] ?? args;
    const header = pickAliasedArgString(first, ['header']).trim();
    const question = pickAliasedArgString(first, ['question']).trim();
    const text = header && question ? `${header}: ${question}` : header || question;
    if (text) params.push({ text: firstLine(text, 100), tone: 'title' });
    if (questions.length > 1) {
      if (params.length) params.push(separator());
      params.push({ text: `×${questions.length}`, tone: 'count' });
    }
    return { description, params };
  }

  if (norm === 'task') {
    const tasks = objectArray(args.tasks);
    const firstTask = tasks[0] ?? {};
    const firstDescription = pickAliasedArgString(firstTask, TASK_DESCRIPTION_ALIAS_KEYS);
    const promptFirstLine = pickAliasedArgString(firstTask, ['prompt']).trim().split(/\r?\n/)[0];
    const taskDescription = (firstDescription.trim() || promptFirstLine || (opts.firstSubtaskDescription || '')).trim();
    if (taskDescription) {
      description.push(separator());
      description.push({ text: firstLine(taskDescription, 90), tone: 'summary' });
    }
    const count = tasks.length || opts.subtaskCount || 0;
    if (count > 1) params.push({ text: `×${count}`, tone: 'count' });
    return { description, params };
  }

  if (norm === 'useskill') {
    const skill = args.name;
    if (typeof skill === 'string' && skill.trim()) params.push({ text: skill.trim(), tone: 'pattern' });
    return { description, params };
  }

  if (norm === 'webfetch') {
    const url = args.url;
    if (typeof url === 'string' && url.trim()) params.push({ text: displayFetchUrl(url.trim()), tone: 'url' });
    return { description, params };
  }

  if (norm === 'websearch') {
    const query = args.query;
    if (typeof query === 'string' && query.trim()) params.push({ text: firstLine(query.trim(), 120), tone: 'pattern' });
    return { description, params };
  }

  if (norm === 'reportfinding') {
    const priority = typeof args.priority === 'string' ? args.priority.trim() : '';
    const title = typeof args.title === 'string' ? args.title.trim() : '';
    if (priority) params.push({ text: priority, tone: 'priority' });
    if (title) {
      if (params.length) params.push(separator());
      params.push({ text: title, tone: 'title' });
    }
    return { description, params };
  }

  const fallback = firstMappedString(args, [
    'query', 'pattern', 'url', 'command', 'path', 'file_path', 'name',
    'title', 'topic', 'question', 'prompt',
  ]);
  if (fallback) {
    params.push({
      text: fallback.key === 'url' ? displayFetchUrl(fallback.value) : firstLine(fallback.value),
      tone: toneForKey(fallback.key),
    });
  }
  return { description, params };
}

