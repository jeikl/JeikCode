import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { CanvasRecord } from './canvas/records.ts';
import {
  classifyToolProcessCategory,
  latestActiveProcessItem,
  latestReasoningSingleLine,
  projectTimelineForKeyDetails,
  summarizeProcessItems,
} from './processDisplay.ts';

function assistantRecord(
  id: string,
  parts: CanvasRecord['parts'],
  extra?: Partial<CanvasRecord>,
): CanvasRecord {
  return {
    role: 'assistant',
    id,
    parts,
    ...extra,
  };
}

test('classifyToolProcessCategory maps built-in, inspect, subagent, and MCP tools consistently', () => {
  assert.equal(classifyToolProcessCategory('read'), 'read');
  assert.equal(classifyToolProcessCategory('read_file'), 'read');
  assert.equal(classifyToolProcessCategory('read_image'), 'read_image');
  assert.equal(classifyToolProcessCategory('grep'), 'search');
  assert.equal(classifyToolProcessCategory('glob'), 'search');
  assert.equal(classifyToolProcessCategory('code_explore'), 'search');
  assert.equal(classifyToolProcessCategory('browser_inspect'), 'search');
  assert.equal(classifyToolProcessCategory('edit'), 'edit');
  assert.equal(classifyToolProcessCategory('apply_patch'), 'edit');
  assert.equal(classifyToolProcessCategory('write_file'), 'write');
  assert.equal(classifyToolProcessCategory('bash'), 'commands');
  assert.equal(classifyToolProcessCategory('run_command'), 'commands');
  assert.equal(classifyToolProcessCategory('terminal_write'), 'commands');
  assert.equal(classifyToolProcessCategory('task'), 'subagents');
  assert.equal(classifyToolProcessCategory('subagent_codex'), 'subagents');
  assert.equal(classifyToolProcessCategory('todo_write'), 'plan');
  assert.equal(classifyToolProcessCategory('request_user_input'), 'questions');
  assert.equal(classifyToolProcessCategory('mcp__github__get_pr'), 'tools');
});

test('multi-round tool calls before final answer merge into one collapsible Turn process group with diff stats', () => {
  const messages: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '修复并发问题并运行测试' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'reasoning', text: '先查一下桌面设置合并和 SSE 广播链路。' },
        { kind: 'tool', tool: { id: 'c1', name: 'read', args: '{"path":"src/api.ts"}', status: 'done' } },
        { kind: 'tool', tool: { id: 'c2', name: 'grep', args: '{"pattern":"desktop_settings"}', status: 'done' } },
      ]),
      origIdx: 1,
    },
    {
      msg: assistantRecord('m2', [
        { kind: 'reasoning', text: '找到两处缺陷，准备编辑并验证。' },
        {
          kind: 'tool',
          tool: {
            id: 'c3',
            name: 'edit',
            args: JSON.stringify({ path: 'src/api.ts', old_string: 'oldA', new_string: 'newA\nnewB\nnewC' }),
            status: 'done',
          },
        },
        {
          kind: 'tool',
          tool: { id: 'c4', name: 'run_command', args: '{"command":"npm test","summary":"运行单元测试"}', status: 'done' },
        },
      ]),
      origIdx: 2,
    },
    {
      msg: assistantRecord('m3', [
        { kind: 'text', text: '已经完成修复，测试全部通过。' },
        { kind: 'todo_list', items: [{ content: '修复同步逻辑', status: 'completed' }] },
      ]),
      origIdx: 3,
    },
  ];

  const projected = projectTimelineForKeyDetails(messages, {
    busy: false,
    lastNonSystemIdx: 3,
  });

  assert.equal(projected.length, 2);
  assert.equal(projected[0]?.kind, 'user');
  const turn = projected[1];
  assert.equal(turn?.kind, 'assistant_turn');
  if (turn?.kind !== 'assistant_turn') return;

  assert.equal(turn.processGroups.length, 1);
  assert.equal(turn.blocks.length, 2);
  assert.equal(turn.blocks[0]?.kind, 'process_group');
  assert.equal(turn.blocks[1]?.kind, 'reply');
  assert.equal(turn.canFoldWholeTurn, true);
  assert.equal(turn.trailingTodos?.length, 1);
  assert.deepEqual(turn.processGroups[0]?.ownerOrigIndices, [1, 2]);
  assert.equal(turn.turnSummary?.toolCount, 4);
  assert.equal(turn.turnSummary?.reasoningCount, 2);
  assert.equal(turn.turnSummary?.additions, 3);
  assert.equal(turn.turnSummary?.deletions, 1);
  assert.deepEqual(turn.turnSummary?.rankedCategories, ['read', 'search', 'edit', 'commands']);
});

test('interim replies split process groups while preserving whole-turn folding eligibility', () => {
  const messages: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '重构设置页' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'reasoning', text: '读取旧设置结构' },
        { kind: 'tool', tool: { id: 'c1', name: 'read', args: '{"path":"settings.tsx"}', status: 'done' } },
        { kind: 'text', text: '阶段一排查完成，准备修改代码。' },
        { kind: 'tool', tool: { id: 'c2', name: 'edit', args: '{"path":"settings.tsx"}', status: 'done' } },
        { kind: 'tool', tool: { id: 'c3', name: 'bash', args: '{"command":"npm run build"}', status: 'done' } },
      ]),
      origIdx: 1,
    },
    {
      msg: assistantRecord('m2', [{ kind: 'text', text: '全部改动已提交通过。' }]),
      origIdx: 2,
    },
  ];

  const projected = projectTimelineForKeyDetails(messages, {
    busy: false,
    lastNonSystemIdx: 2,
  });
  const turn = projected[1];
  assert.equal(turn?.kind, 'assistant_turn');
  if (turn?.kind !== 'assistant_turn') return;

  assert.equal(turn.processGroups.length, 2);
  assert.equal(turn.blocks.map((b) => b.kind).join(','), 'process_group,reply,process_group,reply');
  assert.equal(turn.canFoldWholeTurn, true);
});

test('live running group reports active category detail and error tools disable whole-turn auto-fold', () => {
  const liveSummary = summarizeProcessItems(
    [
      { kind: 'reasoning', key: 'r1', text: '先检查 API\n准备执行端到端验证', origIdx: 1 },
      { kind: 'tool', key: 'c1', tool: { id: 'c1', name: 'read', args: '{"path":"a.ts"}', status: 'done' }, origIdx: 1 },
      {
        kind: 'tool',
        key: 'c2',
        tool: { id: 'c2', name: 'run_command', args: '{"command":"cargo check -p jeikcode-daemon"}', status: 'pending' },
        origIdx: 1,
      },
    ],
    { isActiveGroupRunning: true },
  );
  assert.equal(liveSummary.isRunning, true);
  assert.equal(liveSummary.liveCategory, 'commands');
  assert.match(liveSummary.liveDetail, /cargo check/);

  const messages: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '运行测试' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'tool', tool: { id: 'e1', name: 'run_command', args: '{"command":"cargo test"}', status: 'error' } },
        { kind: 'text', text: '测试失败了。' },
      ]),
      origIdx: 1,
    },
  ];
  const projected = projectTimelineForKeyDetails(messages, {
    busy: false,
    lastNonSystemIdx: 1,
    searchTrim: 'cargo',
  });
  const turn = projected[1];
  assert.equal(turn?.kind, 'assistant_turn');
  if (turn?.kind !== 'assistant_turn') return;
  assert.equal(turn.canFoldWholeTurn, false);
  assert.equal(turn.processGroups[0]?.summary.hasAttention, true);
  assert.equal(turn.hasSearchHitInProcess, true);
});

test('latestActiveProcessItem and latestReasoningSingleLine track newest streaming line or running tool', () => {
  assert.equal(
    latestReasoningSingleLine('## 初步思路\n- 第一步读取配置\n- **第二步验证流式刷新效果**'),
    '第二步验证流式刷新效果',
  );

  const runningToolFirst = latestActiveProcessItem([
    { kind: 'tool', key: 't1', tool: { id: 't1', name: 'run_command', args: '{"command":"npm test"}', status: 'pending' }, origIdx: 1 },
    { kind: 'reasoning', key: 'r1', text: '分析中', origIdx: 1 },
  ]);
  assert.equal(runningToolFirst?.kind, 'tool');

  const settledLatestReasoning = latestActiveProcessItem([
    { kind: 'tool', key: 't1', tool: { id: 't1', name: 'read', args: '{"path":"a.ts"}', status: 'done' }, origIdx: 1 },
    { kind: 'reasoning', key: 'r1', text: '思考最新一行\n最后确认完成', origIdx: 1 },
  ]);
  assert.equal(settledLatestReasoning?.kind, 'reasoning');
});
