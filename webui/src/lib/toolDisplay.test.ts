import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  jsonArgString,
  looksLikeUnifiedDiff,
  parseDiffPreview,
  buildEditArgsDiff,
  resolveToolDiffPreview,
  formatToolPayload,
  prettyToolText,
  structuredToolFields,
  toolCategory,
  toolGlyph,
  toolRendersAsDiff,
  isWritingTool,
  jsonShellCommand,
  jsonShellSummary,
  computeToolDiffStats,
  collectTurnDiffSummary,
  isViewOnlyShellDiff,
  formatToolCompactJson,
  formatToolDetail,
  compactToolDetail,
  compactToolDisplay,
  frontendToolAlias,
  isShortToolName,
  isShortToolDescription,
  colorizeInlineJson,
} from './toolDisplay.ts';

test('tool glyphs match OpenCode classes', () => {
  assert.equal(toolGlyph('bash'), '$');
  assert.equal(toolGlyph('edit_file'), '←');
  assert.equal(toolGlyph('write_file'), '←');
  assert.equal(toolGlyph('read_file'), '→');
  assert.equal(toolGlyph('grep'), '✱');
  assert.equal(toolGlyph('code_explore'), '✱');
  assert.equal(toolGlyph('web_search'), '◈');
  assert.equal(toolCategory('bash'), 'terminal');
  assert.equal(toolCategory('mcp__srv__tool'), 'mcp');
});

test('jsonArgString reads a string field', () => {
  assert.equal(jsonArgString('{"command":"ls -la"}', 'command'), 'ls -la');
  assert.equal(jsonArgString('not-json', 'command'), '');
});

test('compactToolDetail uses the last path segment and keeps read ranges / grep pairs', () => {
  assert.equal(
    compactToolDetail('edit', JSON.stringify({ path: 'xx/xxx/xxx.rs', edits: [] })),
    'xxx.rs',
  );
  assert.equal(
    compactToolDetail('read', JSON.stringify({ path: 'webui/src/styles/app.css', offset: 4808, limit: 150 })),
    'app.css 4808-4957',
  );
  assert.equal(
    compactToolDetail('read', JSON.stringify({ path: String.raw`C:\foo\bar.rs`, start_line: 123, end_line: 567 })),
    'bar.rs 123-567',
  );
  assert.equal(
    compactToolDetail('read', JSON.stringify({ path: 'artifacts/run_42/output.json' })),
    'output.json',
  );
  assert.equal(
    compactToolDetail('grep', JSON.stringify({ pattern: 'TODO', path: 'webui/src/components' })),
    'components · TODO',
  );
});

test('frontend aliases shorten long tool names without touching backend names', () => {
  assert.equal(frontendToolAlias('run_command'), 'Bash');
  assert.equal(frontendToolAlias('bash'), 'Bash');
  assert.equal(frontendToolAlias('task_ctl'), 'TaskCtl');
  assert.equal(frontendToolAlias('code_explore'), 'Explore');
  assert.equal(frontendToolAlias('long_bash_keyword_actions'), 'Keywords');
  assert.equal(frontendToolAlias('request_user_input'), 'Ask');
  assert.equal(frontendToolAlias('todo_write'), 'Todo');
  assert.equal(frontendToolAlias('jeikcode_config'), 'Config');
  assert.equal(
    frontendToolAlias('mcp__brave-search__brave_web_search'),
    'brave-search / brave_web_search',
  );
  assert.equal(frontendToolAlias('mcp__lonely'), 'lonely');
});

test('isShortToolName protects built-in short aliases including Explore up to 8 visual units', () => {
  // 短名：去空白/分隔符后视觉宽度 <= 8，覆盖全部内置短别名。
  assert.equal(isShortToolName('Grep'), true);
  assert.equal(isShortToolName('Read'), true);
  assert.equal(isShortToolName('Bash'), true);
  assert.equal(isShortToolName('Task'), true);
  assert.equal(isShortToolName('Edit'), true);
  assert.equal(isShortToolName('Ask'), true);
  assert.equal(isShortToolName('Todo'), true);
  assert.equal(isShortToolName('Write'), true);
  assert.equal(isShortToolName('Fetch'), true);
  assert.equal(isShortToolName('Skill'), true);
  assert.equal(isShortToolName('Config'), true);
  assert.equal(isShortToolName('Search'), true);
  assert.equal(isShortToolName('Explore'), true);
  assert.equal(isShortToolName('Finding'), true);
  assert.equal(isShortToolName('Keywords'), true);
  assert.equal(isShortToolName('fs / read'), true);
  assert.equal(isShortToolName(''), false);
  assert.equal(isShortToolName('----'), false);
  // 长名：视觉宽度 > 8 时参与自然宽度退让，避免挤占参数底线。
  assert.equal(isShortToolName('CodeExplore'), false);
  assert.equal(isShortToolName('brave-search / brave_web_search'), false);
  assert.equal(isShortToolName('playwright / browser_navigate'), false);
  assert.equal(isShortToolName(frontendToolAlias('grep')), true);
  assert.equal(isShortToolName(frontendToolAlias('run_command')), true);
  assert.equal(isShortToolName(frontendToolAlias('code_explore')), true);
  // Bash 中文摘要混排（宽字符按 2 单位计）按整体判定为长名，不触发无限防收缩。
  assert.equal(isShortToolName('Bash · 构建项目'), false);
  assert.equal(
    isShortToolDescription(
      compactToolDisplay('code_explore', JSON.stringify({ query: 'ProbeStockChecker '.repeat(12) })).description,
    ),
    true,
  );
  assert.equal(
    isShortToolDescription(
      compactToolDisplay('bash', JSON.stringify({ summary: '构建并验证项目', command: 'cargo build' })).description,
    ),
    false,
  );
});

test('collapsed tool row CSS keeps parameter flex-basis at 0 and protects short tool names', () => {
  const css = readFileSync(join(process.cwd(), 'src/styles/app.css'), 'utf8');
  const toolViews = readFileSync(join(process.cwd(), 'src/components/chat/ToolViews.tsx'), 'utf8');
  const processCard = readFileSync(join(process.cwd(), 'src/components/chat/TurnProcessCard.tsx'), 'utf8');

  // .tool-key-param 必须使用 flex-basis: 0，避免超长参数触发 Flexbox 同步压缩 .tool-name。
  assert.match(css, /\.tool-header \.tool-key-param\s*\{[^}]*flex:\s*1 1 0\s*!important;[^}]*min-width:\s*6ch\s*!important;/s);
  assert.match(css, /\.tool-header \.tool-name\.is-short\s*\{[^}]*flex:\s*0 0 auto\s*!important;[^}]*max-width:\s*none\s*!important;/s);
  assert.match(css, /\.tool-body\.kind-terminal \.tool-name\.is-short\s*\{[^}]*flex:\s*0 0 auto\s*!important;[^}]*max-width:\s*none\s*!important;/s);
  assert.match(css, /\.process-live-tool-desc\s*\{[^}]*flex:\s*0 0 auto;/s);
  assert.match(css, /\.process-live-tool-desc\.is-short\s*\{[^}]*flex:\s*0 0 auto;[^}]*max-width:\s*none;/s);
  assert.match(toolViews, /isShortToolDescription\(compactDisplay\.description\)/);
  assert.match(processCard, /isShortToolDescription\(compactDisplay\.description\)/);
});

test('compactToolDisplay puts description first and tones the key parameter', () => {
  const read = compactToolDisplay(
    'read',
    JSON.stringify({ path: 'webui/src/styles/app.css', offset: 4808, limit: 150 }),
  );
  assert.deepEqual(read.description, [{ text: 'Read', tone: 'name' }]);
  assert.deepEqual(read.params, [
    { text: 'app.css', tone: 'path' },
    { text: ' ', tone: 'punct' },
    { text: '4808-4957', tone: 'range' },
  ]);

  const grep = compactToolDisplay('grep', JSON.stringify({ pattern: 'TODO', path: '.' }));
  assert.deepEqual(grep.params, [{ text: 'TODO', tone: 'pattern' }]);

  const edit = compactToolDisplay('edit', JSON.stringify({ path: 'a/b/app.tsx' }));
  assert.deepEqual(edit.params, [{ text: 'app.tsx', tone: 'path' }]);
});

test('bash summary is the description; command is the key parameter', () => {
  const display = compactToolDisplay(
    'run_command',
    JSON.stringify({ summary: '运行测试', command: 'npm test' }),
  );
  assert.deepEqual(display.description, [
    { text: 'Bash', tone: 'name' },
    { text: ' ', tone: 'punct' },
    { text: '运行测试', tone: 'summary' },
  ]);
  assert.deepEqual(display.params, [{ text: 'npm test', tone: 'command' }]);

  const noSummary = compactToolDisplay('bash', JSON.stringify({ command: 'git status' }));
  assert.deepEqual(noSummary.description, [{ text: 'Bash', tone: 'name' }]);
  assert.deepEqual(noSummary.params, [{ text: 'git status', tone: 'command' }]);
});

test('bash compact display shows lifecycle params beside the summary', () => {
  const display = compactToolDisplay(
    'bash',
    JSON.stringify({
      summary: '查一下文件',
      command: 'ls -la',
      run_mode: 'handoff',
      pty: true,
    }),
  );
  assert.deepEqual(display.description, [
    { text: 'Bash', tone: 'name' },
    { text: ' ', tone: 'punct' },
    { text: '查一下文件', tone: 'summary' },
  ]);
  assert.deepEqual(display.params, [
    { text: 'pty=true', tone: 'meta' },
    { text: ' ', tone: 'punct' },
    { text: 'run_mode=handoff', tone: 'meta' },
  ]);
});

test('MCP display uses the real server/tool and task uses its first label', () => {
  const mcp = compactToolDisplay(
    'mcp__brave-search__brave_web_search',
    JSON.stringify({ query: 'rust async' }),
  );
  assert.deepEqual(mcp.description, [
    { text: 'brave-search', tone: 'mcp' },
    { text: ' / ', tone: 'punct' },
    { text: 'brave_web_search', tone: 'mcp' },
  ]);
  assert.deepEqual(mcp.params, [{ text: 'rust async', tone: 'pattern' }]);

  const todoPlan = compactToolDisplay(
    'todo_write',
    JSON.stringify({ plan: [{ content: '修复登录' }, { content: '补测试' }] }),
  );
  assert.deepEqual(todoPlan.params, [
    { text: '修复登录', tone: 'title' },
    { text: ' · ', tone: 'punct' },
    { text: '×2', tone: 'count' },
  ]);
  const todoActions = compactToolDisplay(
    'todo_write',
    JSON.stringify({ actions: [{ action: 'add', content: '检查发布资产' }] }),
  );
  assert.deepEqual(todoActions.params, [{ text: '检查发布资产', tone: 'title' }]);

  const task = compactToolDisplay(
    'task',
    JSON.stringify({ tasks: [{ description: 'Fix parser' }, { description: 'Add tests' }] }),
  );
  assert.deepEqual(task.description, [
    { text: 'Task', tone: 'name' },
    { text: ' · ', tone: 'punct' },
    { text: 'Fix parser', tone: 'summary' },
  ]);
  assert.deepEqual(task.params, [{ text: '×2', tone: 'count' }]);
});

test('built-in tool display supports latest params and backend aliases', () => {
  const read = compactToolDisplay(
    'read',
    JSON.stringify({ path: 'src/main.rs', keywords: 'fn main' }),
  );
  assert.deepEqual(read.params, [
    { text: 'main.rs', tone: 'path' },
    { text: ' · ', tone: 'punct' },
    { text: 'fn main', tone: 'pattern' },
  ]);
  assert.equal(
    compactToolDetail('read', JSON.stringify({ path: 'src/main.rs', focus: 'main' })),
    'main.rs main',
  );
  assert.equal(
    compactToolDetail(
      'edit',
      JSON.stringify({ path: 'src/lib.rs', edits: [{ old_string: 'a', new_string: 'b' }, { old_string: 'c', new_string: 'd' }] }),
    ),
    'lib.rs ×2',
  );
  const todo = compactToolDisplay(
    'todo_write',
    JSON.stringify({ plan: [{ content: 'a' }, { content: 'b' }], update: [{ id: 2, status: 'completed' }] }),
  );
  assert.deepEqual(todo.params, [
    { text: 'a', tone: 'title' },
    { text: ' · ', tone: 'punct' },
    { text: '×2', tone: 'count' },
    { text: ' · ', tone: 'punct' },
    { text: '1 update', tone: 'meta' },
  ]);
  const task = compactToolDisplay(
    'task',
    JSON.stringify({ tasks: [{ name: 'Fix parser' }, { title: 'Add tests' }] }),
  );
  assert.deepEqual(task.description, [
    { text: 'Task', tone: 'name' },
    { text: ' · ', tone: 'punct' },
    { text: 'Fix parser', tone: 'summary' },
  ]);
  const ask = compactToolDisplay(
    'request_user_input',
    JSON.stringify({ header: 'Pick', question: 'Red or blue?', mode: 'single', options: [{ label: 'Red' }] }),
  );
  assert.deepEqual(ask.params, [{ text: 'Pick: Red or blue?', tone: 'title' }]);
  const cfg = compactToolDisplay(
    'jeikcode_config',
    JSON.stringify({ actions: 'guide', topic: 'models', language: 'zh' }),
  );
  assert.deepEqual(cfg.params, [
    { text: 'guide', tone: 'command' },
    { text: ' ', tone: 'punct' },
    { text: 'models', tone: 'meta' },
    { text: ' ', tone: 'punct' },
    { text: '(zh)', tone: 'meta' },
  ]);
  const grep = compactToolDisplay(
    'grep',
    JSON.stringify({ pattern: 'TODO', path: 'src', glob: '*.rs', output_mode: 'files_with_matches', context: 2 }),
  );
  assert.deepEqual(grep.params, [
    { text: 'src', tone: 'path' },
    { text: ' · ', tone: 'punct' },
    { text: 'TODO', tone: 'pattern' },
    { text: ' ', tone: 'punct' },
    { text: '[*.rs]', tone: 'meta' },
    { text: ' ', tone: 'punct' },
    { text: 'files_with_matches -C2', tone: 'meta' },
  ]);
});

test('grep display supports canonical params and legacy aliases', () => {
  // Legacy aliases stay silently renderable in replayed transcripts.
  const legacy = compactToolDisplay(
    'grep',
    JSON.stringify({ pattern: 'TODO', path: 'src', max_results: 50, is_regex: false, type: 'rust' }),
  );
  assert.deepEqual(legacy.params, [
    { text: 'src', tone: 'path' },
    { text: ' · ', tone: 'punct' },
    { text: 'TODO', tone: 'pattern' },
    { text: ' ', tone: 'punct' },
    { text: '<rust>', tone: 'meta' },
    { text: ' ', tone: 'punct' },
    { text: 'literal limit 50', tone: 'meta' },
  ]);

  const canonical = compactToolDisplay(
    'grep',
    JSON.stringify({ pattern: 'TODO', limit: 30, literal: true, case_insensitive: true }),
  );
  assert.deepEqual(canonical.params, [
    { text: 'TODO', tone: 'pattern' },
    { text: ' ', tone: 'punct' },
    { text: '-i literal limit 30', tone: 'meta' },
  ]);

  const legacyRegex = compactToolDisplay(
    'grep',
    JSON.stringify({ pattern: 'TODO', is_regex: true }),
  );
  assert.deepEqual(legacyRegex.params, [
    { text: 'TODO', tone: 'pattern' },
    { text: ' ', tone: 'punct' },
    { text: 'regex', tone: 'meta' },
  ]);
});

test('formatToolDetail puts summary then command ahead of shell', () => {
  assert.equal(
    formatToolDetail(
      'run_command',
      '{"shell":"default","command":"cargo check","summary":"confirm the build"}',
    ),
    '{"summary": "confirm the build", "command": "cargo check", "shell": "default"}',
  );
});

test('run_command display resolves backend argument aliases', () => {
  const raw = '{"CommandLine":"git status -sb","decripiton":"看工作区"}';
  assert.equal(jsonShellCommand(raw), 'git status -sb');
  assert.equal(jsonShellSummary(raw), '看工作区');
  assert.equal(compactToolDetail('run_command', raw), 'git status -sb');
  const display = compactToolDisplay('run_command', raw);
  assert.deepEqual(display.description, [
    { text: 'Bash', tone: 'name' },
    { text: ' ', tone: 'punct' },
    { text: '看工作区', tone: 'summary' },
  ]);
  assert.deepEqual(display.params, [{ text: 'git status -sb', tone: 'command' }]);
  // Alias fields rank like their canonical shell keys in expanded JSON.
  assert.equal(
    formatToolCompactJson(raw),
    '{"decripiton": "看工作区", "CommandLine": "git status -sb"}',
  );
  const lower = '{"commandline":"cargo check","description":"compile"}';
  assert.equal(jsonShellCommand(lower), 'cargo check');
  assert.equal(jsonShellSummary(lower), 'compile');
  assert.equal(compactToolDetail('run_command', '{"Command":"cargo test","summary":"测试"}'), 'cargo test');
  assert.equal(isWritingTool('run_command', '{"CommandLine":"rm -rf build"}'), true);
});

test('parseDiffPreview colors add/del and ignores non-diff output', () => {
  const lines = parseDiffPreview(
    [
      'diff --git a/foo.rs b/foo.rs',
      '--- a/foo.rs',
      '+++ b/foo.rs',
      '@@ -1,2 +1,2 @@',
      ' fn main() {',
      '-    let x = 1;',
      '+    let x = 2;',
      ' }',
    ].join('\n'),
  );
  assert.equal(lines[0].kind, 'meta');
  const del = lines.find((l) => l.kind === 'del');
  const add = lines.find((l) => l.kind === 'add');
  assert.ok(del && del.text.includes('let x = 1') && del.oldLine === 2);
  assert.ok(add && add.text.includes('let x = 2') && add.newLine === 2);
  assert.deepEqual(parseDiffPreview('Created new file foo.rs (12 bytes)'), []);
  assert.ok(
    looksLikeUnifiedDiff(
      [
        'diff --git a/foo.rs b/foo.rs',
        '--- a/foo.rs',
        '+++ b/foo.rs',
        '@@ -1,2 +1,2 @@',
        ' fn main() {',
        '-    let x = 1;',
        '+    let x = 2;',
        ' }',
      ].join('\n'),
    ),
  );
  assert.equal(looksLikeUnifiedDiff('Created new file foo.rs (12 bytes)'), false);
});

// write 新建文件时后端会附带 `@@ -0,0 +1,N @@` 的全新增 diff（仅人类展示）。
// 这里锁定前端解析契约：它必须被识别为 diff，且每一行都是新增、行号从 1 开始。
test('new-file diff from write colors every created line green', () => {
  const output = [
    'Created src/new.rs (34 bytes, 3 lines)',
    '--- a/src/new.rs',
    '+++ b/src/new.rs',
    '@@ -0,0 +1,3 @@',
    '+fn main() {',
    '+    println!("hi");',
    '+}',
  ].join('\n');
  assert.equal(looksLikeUnifiedDiff(output), true);
  const lines = parseDiffPreview(output);
  const adds = lines.filter((l) => l.kind === 'add');
  assert.deepEqual(
    adds.map((l) => l.newLine),
    [1, 2, 3],
  );
  assert.equal(
    lines.some((l) => l.kind === 'del'),
    false,
    'a brand-new file has no deleted lines',
  );
});

test('bullet lists and code_explore output are not treated as diffs', () => {
  const explore = [
    "- F3 'memory/黄金sql案例/foo.sql'",
    "- F16 'memory/bar.md'",
    '> 📂 **Directory Panorama**',
    '- more/files',
  ].join('\n');
  assert.equal(looksLikeUnifiedDiff(explore), false);
  assert.deepEqual(parseDiffPreview(explore), []);
  assert.equal(toolRendersAsDiff('code_explore'), false);
  assert.equal(toolRendersAsDiff('edit_file'), true);
  assert.equal(toolRendersAsDiff('bash'), true);
});

test('buildEditArgsDiff colors old/new args when output has no unified diff', () => {
  const oldStr = '| **常规查询** | `sql-server-company` |\n| **通话相关** | `sql-server-company` |';
  const newStr = '| **常规查询** | `sql-server-company` |\n| **微信相关** | `pgsql-company` |';
  const lines = buildEditArgsDiff(oldStr, newStr);
  assert.ok(lines.some((l) => l.kind === 'del'));
  assert.ok(lines.some((l) => l.kind === 'add'));
  const resolved = resolveToolDiffPreview(
    'edit_file',
    'edit_file: hunk 1/1 failed. old_string not found.',
    JSON.stringify({ old_string: oldStr, new_string: newStr }),
  );
  assert.ok(resolved);
  assert.ok(resolved!.lines.some((l) => l.kind === 'del'));
  assert.ok(resolved!.lines.some((l) => l.kind === 'add'));
  assert.equal(resolved!.source, 'args');
});

test('resolveToolDiffPreview prefers output unified diff over args', () => {
  const output = [
    'Edited foo.md (1 replacement)',
    '@@ -1,2 +1,2 @@',
    ' ctx',
    '- old',
    '+ new',
  ].join('\n');
  const args = JSON.stringify({ old_string: 'other', new_string: 'ignored' });
  const resolved = resolveToolDiffPreview('edit_file', output, args);
  assert.ok(resolved);
  assert.equal(resolved!.source, 'output');
  assert.ok(resolved!.raw.includes('@@ -1,2'));
});

test('resolveToolDiffPreview tags content mismatch diagnosis as diagnostic instead of output', () => {
  const output = [
    'edit_file: hunk 1/3 failed. The file was NOT modified. old_string not found in file.',
    '[Content Mismatch]: Closest matching block found around lines 10-10 (similarity 95%):',
    '```diff',
    '@@ -1 +1 @@',
    '- expected',
    '+ actual',
    '```',
  ].join('\n');
  const args = JSON.stringify({ old_string: 'expected', new_string: 'changed' });
  const resolved = resolveToolDiffPreview('edit_file', output, args);
  assert.ok(resolved);
  assert.equal(resolved!.source, 'diagnostic');
});

test('resolveToolDiffPreview does NOT tag successful edit as diagnostic even if diff code contains [Content Mismatch]', () => {
  const output = [
    '> ⏱️ **Cost Time**: 107ms',
    '',
    'Edited crates/jeikcode-capabilities/src/tools/edit.rs (3 replacements (3 hunks: exact, exact, exact))',
    '@@ -355,8 +355,16 @@',
    '- old line',
    '+ [Content Mismatch]: Closest matching block found around lines',
    '+ failed. The file was NOT modified.',
  ].join('\n');
  const args = JSON.stringify({
    edits: [
      { old_string: 'old line', new_string: '[Content Mismatch]: Closest matching block found around lines' }
    ]
  });
  const resolvedDone = resolveToolDiffPreview('edit_file', output, args, 'done');
  assert.ok(resolvedDone);
  assert.equal(resolvedDone!.source, 'output');

  // Even without explicit status passed, successful output signature must not be tagged as diagnostic
  const resolvedFallback = resolveToolDiffPreview('edit_file', output, args);
  assert.ok(resolvedFallback);
  assert.equal(resolvedFallback!.source, 'output');
});

test('formatToolPayload pretty-prints JSON for copyable code blocks', () => {
  const raw = JSON.stringify({
    file_path: 'test_demo_3.json',
    content: '{\n  "name": "tui-test"\n}\n',
  });
  const formatted = formatToolPayload(raw);
  assert.ok(formatted.includes('"file_path": "test_demo_3.json"'));
  assert.ok(formatted.includes('tui-test'));
  const pretty = prettyToolText(raw);
  assert.equal(pretty.lang, 'json');
  const fields = structuredToolFields(raw);
  assert.equal(fields?.[0]?.key, 'file_path');
  assert.ok(fields?.some((f) => f.key === 'content' && f.multiline));
  assert.equal(prettyToolText('- F3 memory/foo').lang, 'text');
});

test('computeToolDiffStats calculates additions and deletions from diff and write_file', () => {
  const diffOutput = [
    'diff --git a/foo.rs b/foo.rs',
    '--- a/foo.rs',
    '+++ b/foo.rs',
    '@@ -1,3 +1,4 @@',
    ' unchanged',
    '-deleted line 1',
    '-deleted line 2',
    '+added line 1',
    '+added line 2',
    '+added line 3',
  ].join('\n');
  const stats = computeToolDiffStats('edit_file', diffOutput, undefined);
  assert.deepEqual(stats, { additions: 3, deletions: 2 });

  const writeStats = computeToolDiffStats(
    'write_file',
    'Wrote 2 lines',
    JSON.stringify({ file_path: 'foo.txt', content: 'line 1\nline 2\nline 3' }),
  );
  assert.deepEqual(writeStats, { additions: 3, deletions: 0 });

  const noDiff = computeToolDiffStats('read_file', 'some text', JSON.stringify({ file_path: 'foo.txt' }));
  assert.equal(noDiff, null);

  // 回归测试：严禁将 gh pr view 等只读命令的跨行 YAML 输出误解析为 diff 变更 (+15 -3684)
  const ghPrViewOutput = [
    'title:   feat(i18n): English Vietnamese Chinese locales with English default',
    'state:   OPEN',
    'number:  15',
    'url:     https://github.com/jeikl/JeikCode/pull/15',
    'additions: 3684',
    'deletions: 340',
  ].join('\n');
  const ghStats = computeToolDiffStats(
    'run_command',
    ghPrViewOutput,
    JSON.stringify({ command: 'gh pr view 15' }),
  );
  assert.equal(ghStats, null, 'Read-only gh pr view must not produce diff stats');

  // 回归测试：单行合法 git diffstat 能够在有效场景下正确解析
  const gitStatOutput = ' 2 files changed, 10 insertions(+), 5 deletions(-)';
  const validGitStats = computeToolDiffStats(
    'bash',
    gitStatOutput,
    JSON.stringify({ command: 'git apply patch.diff' }),
  );
  assert.deepEqual(validGitStats, { additions: 10, deletions: 5 });

  // 关键场景：gh diff / gh pr diff 正常展示代码变更差异 (+N -M 和 diff 视图)，但不计入已修改文件计数
  const ghPrDiffUnified = [
    'diff --git a/src/lib.rs b/src/lib.rs',
    '--- a/src/lib.rs',
    '+++ b/src/lib.rs',
    '@@ -1,2 +1,3 @@',
    ' pub fn run() {',
    '-    old();',
    '+    new_one();',
    '+    new_two();',
    ' }',
  ].join('\n');
  const ghDiffStats = computeToolDiffStats(
    'run_command',
    ghPrDiffUnified,
    JSON.stringify({ command: 'gh pr diff 15' }),
  );
  // 1. 单卡片能正常解析出变更行数 (+2 -1)
  assert.deepEqual(ghDiffStats, { additions: 2, deletions: 1 });
  // 2. 属于只读查看面板 (isViewOnlyShellDiff 为 true)
  assert.equal(
    isViewOnlyShellDiff('run_command', ghPrDiffUnified, JSON.stringify({ command: 'gh pr diff 15' })),
    true,
  );
  // 3. 绝不计入修改文件数 (isWritingTool 为 false，collectTurnDiffSummary 结果为 null)
  assert.equal(
    isWritingTool('run_command', JSON.stringify({ command: 'gh pr diff 15' })),
    false,
  );
  assert.equal(
    collectTurnDiffSummary([
      {
        kind: 'tool',
        tool: {
          name: 'run_command',
          args: JSON.stringify({ command: 'gh pr diff 15' }),
          output: ghPrDiffUnified,
        },
      },
    ] as any),
    null,
  );
});

test('collectTurnDiffSummary aggregates files across separate assistant rounds', () => {
  const firstRound = [
    {
      kind: 'tool',
      tool: {
        id: 'c1',
        name: 'edit_file',
        args: JSON.stringify({ file_path: 'a.rs' }),
        output: '@@ -1,1 +1,2 @@\n ctx\n+add',
      },
    },
  ];
  const secondRound = [
    { kind: 'text', text: 'done' },
    {
      kind: 'tool',
      tool: {
        id: 'c2',
        name: 'write_file',
        args: JSON.stringify({ file_path: 'b.rs', content: 'x' }),
        output: 'created b.rs',
      },
    },
  ];
  const summary = collectTurnDiffSummary([...firstRound, ...secondRound] as any);
  assert.equal(summary?.fileCount, 2);
  assert.ok((summary?.additions ?? 0) > 0);
});

test('collectTurnDiffSummary aggregates files and lines across turn parts', () => {
  const parts = [
    { kind: 'text', text: 'starting edits' },
    {
      kind: 'tool',
      tool: {
        id: 'c1',
        name: 'edit_file',
        args: JSON.stringify({ file_path: 'a.rs' }),
        output: '@@ -1,2 +1,3 @@\n ctx\n-del\n+add1\n+add2',
      },
    },
    {
      kind: 'tool',
      tool: {
        id: 'c2',
        name: 'write_file',
        args: JSON.stringify({ file_path: 'b.rs', content: 'x\ny\nz' }),
        output: 'created b.rs',
      },
    },
    { kind: 'text', text: 'finished' },
  ];

  const summary = collectTurnDiffSummary(parts as any);
  assert.deepEqual(summary, {
    fileCount: 2,
    additions: 5, // 2 from a.rs + 3 from b.rs
    deletions: 1, // 1 from a.rs
    toolCount: 2,
  });
});

test('isWritingTool identifies filesystem mutations and filters out git diff read-only checks', () => {
  // True for writing / editing tools
  assert.equal(isWritingTool('edit_file'), true);
  assert.equal(isWritingTool('write_file'), true);
  assert.equal(isWritingTool('global_search_replace'), true);
  assert.equal(isWritingTool('create_file'), true);

  // False for git diff and other inspection commands
  assert.equal(isWritingTool('run_command', JSON.stringify({ command: 'git diff HEAD~1' })), false);
  assert.equal(isWritingTool('bash', JSON.stringify({ command: 'git diff' })), false);
  assert.equal(isWritingTool('run_command', JSON.stringify({ command: 'git log -n 5' })), false);
  assert.equal(isWritingTool('run_command', JSON.stringify({ command: 'cat main.rs' })), false);
  assert.equal(isWritingTool('read_file'), false);

  // True for mutation shell commands
  assert.equal(isWritingTool('run_command', JSON.stringify({ command: 'echo "hello" > foo.txt' })), true);
  assert.equal(isWritingTool('run_command', JSON.stringify({ command: 'sed -i s/a/b/g file.rs' })), true);

  // 回归：git 只读/提交类命令即使带 heredoc、消息文本或 2>/dev/null，也不能误判为写文件
  const heredocCommit = [
    'git add a.rs b.rs && git commit -F - <<\'EOF\'',
    'fix: update patch handling',
    '',
    'Co-Authored-By: jeikcode <code@jeikcode.top>',
    'EOF',
  ].join('\n');
  assert.equal(isWritingTool('run_command', JSON.stringify({ command: heredocCommit })), false);
  assert.equal(
    isWritingTool('bash', JSON.stringify({ command: 'git commit -m "patch rm cp > out"' })),
    false,
  );
  assert.equal(
    isWritingTool('bash', JSON.stringify({ command: 'git branch --show-current && git status --short && git diff --stat' })),
    false,
  );
  assert.equal(
    isWritingTool('bash', JSON.stringify({ command: 'git -C repo diff --stat 2>/dev/null' })),
    false,
  );
  assert.equal(
    isWritingTool('bash', JSON.stringify({ command: 'GIT_PAGER=cat git show --stat' })),
    false,
  );
  assert.equal(
    isWritingTool('bash', JSON.stringify({ command: 'echo helper > /dev/null 2>&1' })),
    false,
  );
  // 真正改工作区的 git 命令仍应识别为写入工具
  assert.equal(isWritingTool('bash', JSON.stringify({ command: 'git apply patch.diff' })), true);
  assert.equal(isWritingTool('bash', JSON.stringify({ command: 'git restore -- src/a.rs' })), true);
  assert.equal(isWritingTool('bash', JSON.stringify({ command: 'git checkout -- src/a.rs' })), true);
});

test('read-only git redirects and cached diffstat do not leak folded write stats', () => {
  assert.equal(
    isWritingTool('bash', JSON.stringify({ command: 'git show HEAD:src/a.rs > F:/temp/a.rs' })),
    false,
  );
  assert.equal(
    isWritingTool('bash', JSON.stringify({ command: 'git apply --cached F:/temp/a.patch' })),
    false,
  );
  const compound = JSON.stringify({
    command:
      'git show HEAD:src/a.rs > F:/temp/a.rs && diff -u a.rs b.rs > F:/temp/a.patch; git apply --cached F:/temp/a.patch && git diff --cached --stat',
  });
  const output = ' 1 file changed, 27334 insertions(+), 27368 deletions(-)';
  assert.equal(computeToolDiffStats('bash', output, compound), null);
  assert.equal(computeToolDiffStats('bash', output, JSON.stringify({ command: 'git apply patch.diff' }), undefined)?.additions, 27334);
});

test('git commit/status diffstat output stays in expanded block without folded-row stats', () => {
  const commitOutput = [
    '[beta cb461447] fix(compaction): disable warm-chat tier-1 pre-folding',
    ' 3 files changed, 120 insertions(+), 420 deletions(-)',
  ].join('\n');
  const commitArgs = JSON.stringify({
    command: "git add a.rs b.rs && git commit -F - <<'EOF'\nfix\n\nCo-Authored-By: jeikcode <code@jeikcode.top>\nEOF",
  });
  assert.equal(computeToolDiffStats('run_command', commitOutput, commitArgs), null);
  assert.equal(
    collectTurnDiffSummary([
      { kind: 'tool', tool: { id: 'c1', name: 'run_command', args: commitArgs, output: commitOutput } },
    ] as any),
    null,
  );

  // 块内预览保持：git diff 仍通过 isViewOnlyShellDiff + resolveToolDiffPreview 展示彩色 diff
  const gitDiffOutput = 'diff --git a/a.rs b/a.rs\n@@ -1,1 +1,2 @@\n ctx\n+add';
  const gitDiffArgs = JSON.stringify({ command: 'git diff -- a.rs' });
  assert.equal(isWritingTool('run_command', gitDiffArgs), false);
  assert.equal(isViewOnlyShellDiff('run_command', gitDiffOutput, gitDiffArgs), true);
  const preview = resolveToolDiffPreview('run_command', gitDiffOutput, gitDiffArgs);
  assert.ok(preview?.lines.some((line) => line.kind === 'add'));
});

test('git commit + temp cleanup command does not leak folded diffstat', () => {
  const commitOutput = [
    '[beta 9068f6b] feat: test',
    ' 10 files changed, 890 insertions(+), 120 deletions(-)',
  ].join('\n');
  const mixedArgs = JSON.stringify({
    command:
      'git add -- a.rs b.rs && git commit -F msg.txt && rm -f msg.txt && git status --short && git log -1 --oneline',
  });
  assert.equal(computeToolDiffStats('bash', commitOutput, mixedArgs), null);

  // git diff display still works even when a cleanup segment is chained.
  const gitDiffOutput = 'diff --git a/a.rs b/a.rs\n@@ -1,1 +1,2 @@\n ctx\n+add';
  const mixedDiffArgs = JSON.stringify({ command: 'git diff -- a.rs && rm -f tmp.log' });
  assert.equal(isViewOnlyShellDiff('bash', gitDiffOutput, mixedDiffArgs), true);
});

test('collectTurnDiffSummary ignores git diff when counting changed files', () => {
  const parts = [
    {
      kind: 'tool',
      tool: {
        id: 'c1',
        name: 'run_command',
        args: JSON.stringify({ command: 'git diff' }),
        output: 'diff --git a/a.rs b/a.rs\n@@ -1,1 +1,2 @@\n ctx\n+add',
      },
    },
  ];
  // git diff by itself does NOT count as a changed file
  const summary = collectTurnDiffSummary(parts as any);
  assert.equal(summary, null);

  const preview = resolveToolDiffPreview(
    'run_command',
    parts[0]!.tool.output,
    parts[0]!.tool.args,
  );
  assert.equal(preview?.source, 'output');
  assert.ok(preview?.lines.some((line) => line.kind === 'add'));
  assert.equal(
    isViewOnlyShellDiff('run_command', parts[0]!.tool.output, parts[0]!.tool.args),
    true,
  );
  assert.equal(
    isViewOnlyShellDiff(
      'run_command',
      'diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n-a\n+b',
      JSON.stringify({ command: 'echo x > a.rs' }),
    ),
    false,
  );
});

test('formatToolCompactJson formats multi-param read_file as single-line JSON', () => {
  const args = JSON.stringify({
    offset: 1,
    limit: 30,
    file_path: 'crates/jeikcode-config/src/endpoints.rs',
  });
  const detail = formatToolDetail('read_file', args);
  assert.equal(
    detail,
    '{"file_path": "crates/jeikcode-config/src/endpoints.rs", "offset": 1, "limit": 30}',
  );

  // Consecutive calls with different offsets produce distinct header summaries
  const nextArgs = JSON.stringify({
    offset: 31,
    limit: 30,
    file_path: 'crates/jeikcode-config/src/endpoints.rs',
  });
  const nextDetail = formatToolDetail('read_file', nextArgs);
  assert.notEqual(detail, nextDetail);
  assert.equal(
    nextDetail,
    '{"file_path": "crates/jeikcode-config/src/endpoints.rs", "offset": 31, "limit": 30}',
  );
});

test('formatToolCompactJson keeps long content / code strings intact', () => {
  const args = JSON.stringify({
    file_path: 'src/auth.rs',
    old_string: 'pub fn verify() {\n    let token = get_token();\n    println!("debug: {}", token);\n    return check(token);\n}',
    new_string: 'pub fn verify() {\n    return check(get_token());\n}',
  });
  const detail = formatToolDetail('edit_file', args);
  // Must be a single line without raw newlines
  assert.ok(!detail.includes('\n'), 'must not contain literal newlines');
  // No character truncation: the full payload survives.
  assert.ok(!detail.includes('…'), 'must not truncate with ellipsis');
  assert.ok(detail.includes('println!'));
  assert.ok(detail.includes('return check(get_token())'));
  // Must preserve key identifier file_path
  assert.ok(detail.includes('"file_path": "src/auth.rs"'));
});

test('formatToolCompactJson keeps path and query identifiers visible for search tools', () => {
  const grepArgs = JSON.stringify({
    path: 'crates/jeikcode-config',
    pattern: 'endpoints',
  });
  assert.equal(
    formatToolDetail('grep', grepArgs),
    '{"pattern": "endpoints", "path": "crates/jeikcode-config"}',
  );
});

test('formatToolCompactJson handles arrays, empty args, and non-JSON fallbacks', () => {
  // Empty arguments
  assert.equal(formatToolDetail('read_file', '{}'), '');
  assert.equal(formatToolDetail('read_file', ''), '');

  // Arrays keep every element; no "+N more" truncation.
  const arrayArgs = JSON.stringify({
    files: ['a.rs', 'b.rs', 'c.rs', 'd.rs', 'e.rs'],
  });
  const arrayDetail = formatToolCompactJson(arrayArgs);
  assert.equal(
    arrayDetail,
    '{"files": ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"]}',
  );

  // Non-JSON fallback stays complete.
  assert.equal(formatToolDetail('custom', 'plain text string'), 'plain text string');
});

test('formatToolDetail preserves taskArgsSummary for task tools', () => {
  const taskArgs = JSON.stringify({
    tasks: [
      { description: 'task 1', prompt: 'do task 1', subagent_type: 'explore' },
      { description: 'task 2', prompt: 'do task 2', subagent_type: 'worker' },
    ],
  });
  assert.equal(formatToolDetail('task', taskArgs), '2 subagents');
});

test('formatToolCompactJson puts important fields before short ones', () => {
  const invertedOrderArgs = JSON.stringify({
    limit: 30,
    offset: 1,
    file_path: 'crates/jeikcode-config/src/endpoints.rs',
  });
  const detail = formatToolDetail('read_file', invertedOrderArgs);
  assert.equal(
    detail,
    '{"file_path": "crates/jeikcode-config/src/endpoints.rs", "offset": 1, "limit": 30}',
  );

  const editArgs = JSON.stringify({
    old_string: 'pub fn very_long_function_implementation() { /* code */ }',
    new_string: 'pub fn short() {}',
    file_path: 'src/lib.rs',
  });
  const editDetail = formatToolDetail('edit_file', editArgs);
  const filePathIdx = editDetail.indexOf('"file_path"');
  const oldStringIdx = editDetail.indexOf('"old_string"');
  assert.ok(filePathIdx >= 0 && oldStringIdx >= 0);
  assert.ok(filePathIdx < oldStringIdx, 'file_path should appear before old_string');
});

test('colorizeInlineJson distinguishes keys, strings, and numbers', () => {
  const spans = colorizeInlineJson('{"command": "git status", "limit": 30, "run_mode": "service"}');
  assert.ok(spans);
  assert.deepEqual(
    spans!.filter((span) => span.tone !== 'punct').map((span) => [span.text, span.tone]),
    [
      ['"command"', 'key'],
      ['"git status"', 'string'],
      ['"limit"', 'key'],
      ['30', 'number'],
      ['"run_mode"', 'key'],
      ['"service"', 'string'],
    ],
  );
  assert.equal(colorizeInlineJson('2 subagents'), null);
  assert.equal(spans!.map((span) => span.text).join(''), '{"command": "git status", "limit": 30, "run_mode": "service"}');
});

test('compactToolDisplay formats task_ctl action, task_id, and optional reason', () => {
  assert.deepEqual(
    compactToolDisplay(
      'task_ctl',
      JSON.stringify({ action: 'kill', task_id: 'job_dead01', reason: 'stalled waiting prompt' }),
    ),
    {
      description: [{ text: 'TaskCtl', tone: 'name' }],
      params: [
        { text: 'kill', tone: 'command' },
        { text: ' · ', tone: 'punct' },
        { text: 'job_dead01', tone: 'meta' },
        { text: ' · ', tone: 'punct' },
        { text: 'stalled waiting prompt', tone: 'summary' },
      ],
      isShort: true,
    },
  );
  assert.equal(
    compactToolDetail('task_ctl', JSON.stringify({ action: 'list' })),
    'list',
  );
});

test('compactToolDisplay uses progressive verbs while running and preserves formal isShort priority', () => {
  const editRunning = compactToolDisplay('edit', JSON.stringify({ path: 'a/b.ts' }), { running: true });
  assert.deepEqual(editRunning.description, [{ text: 'Editing', tone: 'name' }]);
  assert.equal(editRunning.isShort, true);
  assert.deepEqual(
    compactToolDisplay('edit', JSON.stringify({ path: 'a/b.ts' }), { running: false }).description,
    [{ text: 'Edit', tone: 'name' }],
  );

  // `grep` / `glob` 分别使用 `Grepping` / `Finding`；宽度为 9 的 `Exploring` / `Searching` 仍需继承正式别名 `Explore` / `Search` 的 short 优先级。
  const grepRunning = compactToolDisplay('grep', JSON.stringify({ pattern: 'TODO' }), { running: true });
  assert.deepEqual(grepRunning.description, [{ text: 'Grepping', tone: 'name' }]);
  assert.equal(grepRunning.isShort, true);

  const globRunning = compactToolDisplay('glob', JSON.stringify({ pattern: '**/*.ts' }), { running: true });
  assert.deepEqual(globRunning.description, [{ text: 'Finding', tone: 'name' }]);
  assert.equal(globRunning.isShort, true);

  const exploreRunning = compactToolDisplay('code_explore', JSON.stringify({ query: 'auth' }), { running: true });
  assert.deepEqual(exploreRunning.description, [{ text: 'Exploring', tone: 'name' }]);
  assert.equal(exploreRunning.isShort, true);

  const webSearchRunning = compactToolDisplay('web_search', JSON.stringify({ query: 'rust' }), { running: true });
  assert.deepEqual(webSearchRunning.description, [{ text: 'Searching', tone: 'name' }]);
  assert.equal(webSearchRunning.isShort, true);

  const webFetchRunning = compactToolDisplay('web_fetch', JSON.stringify({ url: 'https://example.com' }), { running: true });
  assert.deepEqual(webFetchRunning.description, [{ text: 'Fetching', tone: 'name' }]);

  const retiredRepoMap = compactToolDisplay('repo_map', '{}', { running: true });
  assert.deepEqual(retiredRepoMap.description, [{ text: 'RepoMap', tone: 'name' }]);

  // `Task` 在运行期使用短动词 `Running`，避免窄屏移动端被 `Coordinating` 挤占。
  const taskRunning = compactToolDisplay('task', JSON.stringify({ tasks: [{ description: 'Scan' }] }), { running: true });
  assert.deepEqual(taskRunning.description, [
    { text: 'Running', tone: 'name' },
    { text: ' · ', tone: 'punct' },
    { text: 'Scan', tone: 'summary' },
  ]);

  // `Bash` 保留摘要文本，不丢失原有竞争关系（带长中文摘要仍为非 short）。
  const bashSummary = compactToolDisplay(
    'run_command',
    JSON.stringify({ summary: '构建并验证项目', command: 'cargo build' }),
    { running: true },
  );
  assert.deepEqual(bashSummary.description, [
    { text: 'Running', tone: 'name' },
    { text: ' ', tone: 'punct' },
    { text: '构建并验证项目', tone: 'summary' },
  ]);
  assert.equal(bashSummary.isShort, false);

  // MCP 工具名保持原样。
  const mcpRunning = compactToolDisplay('mcp__fs__read', JSON.stringify({ path: 'a' }), { running: true });
  assert.deepEqual(mcpRunning.description, [
    { text: 'fs', tone: 'mcp' },
    { text: ' / ', tone: 'punct' },
    { text: 'read', tone: 'mcp' },
  ]);
  assert.equal(mcpRunning.isShort, true);
});

test('failed or incomplete edit/write tools do not contribute folded diff stats', () => {
  const editArgs = JSON.stringify({
    file_path: 'a.ts',
    old_string: 'a',
    new_string: 'b\nc',
  });
  const editFail = 'edit_file: hunk 1/1 failed. The file was NOT modified.';
  assert.equal(computeToolDiffStats('edit_file', editFail, editArgs, 'error'), null);
  assert.equal(computeToolDiffStats('edit_file', editFail, editArgs, 'incomplete'), null);
  assert.deepEqual(computeToolDiffStats('edit_file', '', editArgs, 'done'), {
    additions: 2,
    deletions: 1,
  });

  const writeArgs = JSON.stringify({ file_path: 'b.ts', content: '1\n2\n3' });
  assert.equal(computeToolDiffStats('write_file', 'failed', writeArgs, 'error'), null);
  assert.equal(computeToolDiffStats('write_file', 'failed', writeArgs, 'incomplete'), null);
  assert.deepEqual(computeToolDiffStats('write_file', 'Wrote', writeArgs, 'done'), {
    additions: 3,
    deletions: 0,
  });

  // Expanded tool row still resolves the failed edit preview/diagnostic.
  assert.ok(resolveToolDiffPreview('edit_file', editFail, editArgs, 'error'));
});

test('collectTurnDiffSummary excludes failed and incomplete writes', () => {
  const okArgs = JSON.stringify({ file_path: 'a.ts', old_string: 'a', new_string: 'b\nc' });
  const failArgs = JSON.stringify({ file_path: 'b.ts', old_string: 'x', new_string: 'y\nz\nw' });
  const incompleteArgs = JSON.stringify({ file_path: 'c.ts', content: '1\n2\n3\n4' });
  const summary = collectTurnDiffSummary([
    { kind: 'tool', tool: { id: 'e1', name: 'edit_file', args: okArgs, output: '', status: 'done' } },
    {
      kind: 'tool',
      tool: {
        id: 'e2',
        name: 'edit_file',
        args: failArgs,
        output: 'edit_file: hunk 1/1 failed. The file was NOT modified.',
        status: 'error',
      },
    },
    {
      kind: 'tool',
      tool: {
        id: 'e3',
        name: 'write_file',
        args: incompleteArgs,
        output: 'failed',
        status: 'incomplete',
      },
    },
  ]);
  assert.equal(summary?.fileCount, 1);
  assert.equal(summary?.additions, 2);
  assert.equal(summary?.deletions, 1);
});
