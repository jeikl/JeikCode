import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { CanvasRecord } from './canvas/records.ts';
import {
  buildWaitGroups,
  classifyToolProcessCategory,
  countWaitGroupCompletedEvents,
  latestActiveProcessItem,
  latestReasoningSingleLine,
  projectTimelineForKeyDetails,
  shouldAutoOpenProcessGroup,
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

test('task_update events remain non-pulse system updates', () => {
  const summary = summarizeProcessItems([
    {
      kind: 'system_event',
      key: 'u-hd',
      text: '',
      origIdx: 0,
      systemEvent: {
        kind: 'task_update',
        tasks: [
          {
            task_id: 'job_hd',
            kind: 'user_handoff',
            pty: true,
            command: 'node app.js',
            duration_secs: 5,
          },
        ],
      },
    },
  ]);
  assert.equal(summary.progressPulseCount, 0);
  assert.equal(summary.systemEventCount, 1);
});

test('PTY service pulses count as progress while handoff updates stay event-only', () => {
  const ptyPulse = {
    kind: 'progress_pulse' as const,
    key: 'p-pty',
    text: '',
    pulseCount: 1,
    origIdx: 0,
    systemEvent: {
      kind: 'progress_pulse' as const,
      tasks: [
        {
          task_id: 'job_pty_service',
          kind: 'detached_service' as const,
          pty: true,
          command: 'python app.py',
          duration_secs: 10,
        },
      ],
    },
  };
  const handoffPulse = {
    kind: 'progress_pulse' as const,
    key: 'p-handoff',
    text: '',
    pulseCount: 1,
    origIdx: 1,
    systemEvent: {
      kind: 'progress_pulse' as const,
      tasks: [
        {
          task_id: 'job_pty_handoff',
          kind: 'user_handoff' as const,
          pty: true,
          command: 'node installer.js',
          duration_secs: 10,
        },
      ],
    },
  };
  const summary = summarizeProcessItems([ptyPulse, handoffPulse]);
  assert.equal(summary.progressPulseCount, 1);
  assert.equal(summary.systemEventCount, 1);
});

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
  assert.equal(classifyToolProcessCategory('task_ctl'), 'commands');
  assert.equal(classifyToolProcessCategory('terminal_write'), 'commands');
  assert.equal(classifyToolProcessCategory('task'), 'subagents');
  assert.equal(classifyToolProcessCategory('subagent_codex'), 'subagents');
  assert.equal(classifyToolProcessCategory('todo_write'), 'plan');
  assert.equal(classifyToolProcessCategory('request_user_input'), 'questions');
  assert.equal(classifyToolProcessCategory('mcp__github__get_pr'), 'tools');
});

test('buildWaitGroups folds repeated waits with interleaved thinking/events and keeps lone waits flat', () => {
  const waitItem = (id: string) => ({
    kind: 'tool' as const,
    key: id,
    origIdx: 0,
    tool: { id, name: 'wait', args: '{}', status: 'done' as const },
  });
  const reasoning = (id: string) => ({
    kind: 'reasoning' as const,
    key: id,
    text: 'thinking',
    origIdx: 0,
  });
  const otherTool = (id: string) => ({
    kind: 'tool' as const,
    key: id,
    origIdx: 0,
    tool: { id, name: 'read', args: '{}', status: 'done' as const },
  });
  const event = {
    kind: 'system_event' as const,
    key: 'e1',
    origIdx: 0,
    msg: {} as never,
    text: '',
    systemEvent: { kind: 'progress_pulse' as const, tasks: [] } as never,
  };

  // N = 1 stays flat even with adjacent thinking.
  assert.equal(buildWaitGroups([reasoning('t0'), waitItem('w0')]).length, 0);

  const groups = buildWaitGroups([
    waitItem('w0'),
    waitItem('w1'),
    waitItem('w2'),
    reasoning('t3'),
    waitItem('w4'),
  ]);
  assert.equal(groups.length, 1);
  assert.equal(groups[0]!.waitCount, 4);
  assert.deepEqual(
    groups[0]!.items.map((item) => item.key),
    ['w0', 'w1', 'w2', 't3', 'w4'],
  );
  assert.equal(groups[0]!.startIndex, 0);
  assert.equal(groups[0]!.endIndex, 5);

  // System events do not break the wait group; other tools do.
  const withEvent = buildWaitGroups([waitItem('a'), event, waitItem('b')]);
  assert.equal(withEvent.length, 1);
  assert.equal(withEvent[0]!.waitCount, 2);
  assert.equal(withEvent[0]!.items.length, 3);

  const split = buildWaitGroups([
    waitItem('a'),
    waitItem('b'),
    otherTool('r'),
    waitItem('c'),
  ]);
  assert.equal(split.length, 1);
  assert.equal(split[0]!.waitCount, 2);
  assert.equal(split[0]!.endIndex, 2);
});

test('wait group green badge counts completed events without changing outer summary', () => {
  const waitTool = (id: string) => ({
    kind: 'tool' as const,
    key: id,
    origIdx: 0,
    tool: { id, name: 'wait', args: '{}', status: 'done' as const },
  });
  const completedEvent = (id: string, taskId: string) => ({
    kind: 'system_event' as const,
    key: id,
    origIdx: 0,
    msg: {} as never,
    text: '',
    systemEvent: {
      kind: 'task_completed' as const,
      tasks: [
        {
          task_id: taskId,
          kind: 'promoted_foreground' as const,
          command: 'npm run build',
          duration_secs: 23,
          exit_code: 0,
        },
      ],
    } as never,
  });
  const items = [
    waitTool('w1'),
    completedEvent('e1', 'job_1'),
    waitTool('w2'),
    completedEvent('e2', 'job_2'),
  ];
  const groups = buildWaitGroups(items);
  assert.equal(groups.length, 1);
  assert.equal(countWaitGroupCompletedEvents(groups[0]!.items), 2);
  const outer = summarizeProcessItems(items);
  assert.equal(outer.completedEventCount, 2);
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

test('summarizeProcessItems clears aggregate failures after a later successful tool', () => {
  const recovered = summarizeProcessItems([
    { kind: 'tool', key: 'e1', tool: { id: 'e1', name: 'run_command', args: '{"command":"npm test"}', status: 'error' }, origIdx: 1 },
    { kind: 'tool', key: 'r1', tool: { id: 'r1', name: 'read', args: '{"path":"package.json"}', status: 'done' }, origIdx: 1 },
  ]);
  assert.equal(recovered.errorCount, 0);
  assert.equal(recovered.hasAttention, false);

  const failedAgain = summarizeProcessItems([
    { kind: 'tool', key: 'e1', tool: { id: 'e1', name: 'run_command', args: '{"command":"npm test"}', status: 'error' }, origIdx: 1 },
    { kind: 'tool', key: 'r1', tool: { id: 'r1', name: 'read', args: '{"path":"package.json"}', status: 'done' }, origIdx: 1 },
    { kind: 'tool', key: 'e2', tool: { id: 'e2', name: 'run_command', args: '{"command":"npm run build"}', status: 'error' }, origIdx: 1 },
  ]);
  assert.equal(failedAgain.errorCount, 1);
  assert.equal(failedAgain.hasAttention, true);
});

test('a later process group success clears an earlier group failure badge', () => {
  const messages: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '修复并验证' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'tool', tool: { id: 'e1', name: 'run_command', args: '{"command":"npm test"}', status: 'error' } },
        { kind: 'text', text: '第一次测试失败，先检查配置。' },
      ]),
      origIdx: 1,
    },
    {
      msg: assistantRecord('m2', [
        { kind: 'tool', tool: { id: 'r1', name: 'read', args: '{"path":"package.json"}', status: 'done' } },
        { kind: 'text', text: '已修正并验证通过。' },
      ]),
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
  assert.equal(turn.processGroups[0]?.summary.errorCount, 0);
  assert.equal(turn.processGroups[0]?.summary.hasAttention, false);
  assert.equal(turn.turnSummary?.errorCount, 0);
  assert.equal(turn.canFoldWholeTurn, true);
});

test('model switches, notices, and rate-limit markers stay standalone outside the process groups', () => {
  const messages: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '继续处理' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'reasoning', text: '先执行第一步' },
        { kind: 'tool', tool: { id: 'c1', name: 'read', args: '{"path":"a.ts"}', status: 'done' } },
        { kind: 'notice', text: '连接恢复，继续执行', noticeKind: 'retry', severity: 'warning', status: 'settled' },
        { kind: 'tool', tool: { id: 'c2', name: 'grep', args: '{"pattern":"foo"}', status: 'done' } },
      ]),
      origIdx: 1,
    },
    {
      msg: assistantRecord(
        'm2',
        [
          { kind: 'rate_limited', text: '限流暂停，稍后自动恢复' },
          { kind: 'tool', tool: { id: 'c3', name: 'read', args: '{"path":"b.ts"}', status: 'done' } },
        ],
        { switchTo: 'new/model', switchEffort: 'high' },
      ),
      origIdx: 2,
    },
    {
      msg: assistantRecord('m3', [{ kind: 'text', text: '全部完成。' }]),
      origIdx: 3,
    },
  ];

  const projected = projectTimelineForKeyDetails(messages, {
    busy: false,
    lastNonSystemIdx: 3,
  });
  const turn = projected[1]!;
  assert.equal(turn.kind, 'assistant_turn');
  // 系统级事件（通知/限流/模型切换）外置独立成块，按时间顺序插在过程组之间；
  // 折叠组只收工具与推理。
  assert.equal(turn.processGroups.length, 3);
  assert.deepEqual(turn.blocks.map((block) => block.kind), [
    'process_group',
    'notice',
    'process_group',
    'model_switch',
    'rate_limited',
    'process_group',
    'reply',
  ]);
  const switchBlock = turn.blocks.find((block) => block.kind === 'model_switch');
  assert.equal(switchBlock?.kind === 'model_switch' && switchBlock.effort, 'high');
  assert.deepEqual(
    turn.processGroups[0]!.items.map((item) => item.kind),
    ['reasoning', 'tool'],
  );
  assert.deepEqual(
    turn.processGroups[1]!.items.map((item) => item.kind),
    ['tool'],
  );
});

test('system notices and compression lines stay standalone while active compaction is also outside', () => {
  const settledMessages: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '继续任务' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'reasoning', text: '先读取配置' },
        { kind: 'tool', tool: { id: 'c1', name: 'read', args: '{"path":"a.ts"}', status: 'done' } },
      ]),
      origIdx: 1,
    },
    {
      msg: {
        role: 'system',
        id: 'retry-1',
        parts: [{ kind: 'notice', text: '连接恢复，继续执行', noticeKind: 'retry', severity: 'warning', status: 'settled' }],
      },
      origIdx: 2,
    },
    {
      msg: {
        role: 'system',
        id: 'compact:done-1',
        parts: [{ kind: 'notice', text: '已压缩 · 摘要 12 条', noticeKind: 'compaction', status: 'settled' }],
      },
      origIdx: 3,
    },
    {
      msg: assistantRecord('m2', [
        { kind: 'tool', tool: { id: 'c2', name: 'grep', args: '{"pattern":"foo"}', status: 'done' } },
      ]),
      origIdx: 4,
    },
    {
      msg: assistantRecord('m3', [{ kind: 'text', text: '任务完成。' }]),
      origIdx: 5,
    },
  ];

  const settled = projectTimelineForKeyDetails(settledMessages, {
    busy: false,
    lastNonSystemIdx: 5,
  });
  // 系统级事件（压缩/重试通知）一律外置独立成行，不并入助手回合折叠框。
  assert.deepEqual(settled.map((item) => item.kind), [
    'user',
    'assistant_turn',
    'system',
    'system',
    'assistant_turn',
  ]);
  const settledTurn = settled[1]!;
  assert.equal(settledTurn.kind, 'assistant_turn');
  assert.equal(settledTurn.processGroups.length, 1);
  assert.deepEqual(settledTurn.blocks.map((block) => block.kind), ['process_group']);
  assert.deepEqual(
    settledTurn.processGroups[0]!.items.map((item) => item.kind),
    ['reasoning', 'tool'],
  );
  const resumedTurn = settled[4]!;
  assert.equal(resumedTurn.kind, 'assistant_turn');
  assert.deepEqual(resumedTurn.blocks.map((block) => block.kind), ['process_group', 'reply']);

  const activeMessages: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '压缩并继续' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'tool', tool: { id: 'c1', name: 'read', args: '{"path":"a.ts"}', status: 'done' } },
      ]),
      origIdx: 1,
    },
    {
      msg: {
        role: 'system',
        id: 'compact:active-1',
        parts: [{ kind: 'notice', text: 'Compacting...', noticeKind: 'compaction', status: 'active' }],
      },
      origIdx: 2,
    },
    {
      msg: assistantRecord('m2', [
        { kind: 'tool', tool: { id: 'c2', name: 'read', args: '{"path":"b.ts"}', status: 'done' } },
      ]),
      origIdx: 3,
    },
  ];
  const active = projectTimelineForKeyDetails(activeMessages, {
    busy: true,
    lastNonSystemIdx: 3,
  });
  assert.deepEqual(active.map((item) => item.kind), ['user', 'assistant_turn', 'system', 'assistant_turn']);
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

test('standalone compaction or notice dividers without reasoning/tools render directly without Completed analysis wrapper', () => {
  const messages: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '总结规则' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'reasoning', text: '先检查历史记录' },
        { kind: 'tool', tool: { id: 'c1', name: 'read', args: '{"path":"AGENTS.md"}', status: 'done' } },
        { kind: 'text', text: '规则已整理完毕。' },
      ]),
      origIdx: 1,
    },
    {
      msg: {
        role: 'system',
        id: 'compact:epoch:5',
        parts: [
          {
            kind: 'notice',
            eventId: 'compact:epoch:5',
            text: 'Tool output folded · saved ~54.2K tok',
            noticeKind: 'compaction',
            status: 'settled',
          },
        ],
      },
      origIdx: 2,
    },
  ];

  const projected = projectTimelineForKeyDetails(messages, {
    busy: false,
    lastNonSystemIdx: 1,
  });
  // 回合已以回复闭合：压缩边界通知必须 flush 后独立成行，不得并入上一轮折叠框。
  assert.deepEqual(projected.map((item) => item.kind), ['user', 'assistant_turn', 'system']);
  const turn = projected[1]!;
  assert.equal(turn.kind, 'assistant_turn');
  assert.equal(turn.processGroups.length, 1);
  assert.deepEqual(turn.blocks.map((block) => block.kind), ['process_group', 'reply']);
});

test('settled compaction boundary between a closed turn and the next user stays a standalone system row', () => {
  const messages: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '第一轮' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'reasoning', text: '先读取配置' },
        { kind: 'tool', tool: { id: 'c1', name: 'grep', args: '{}', status: 'done' } },
        { kind: 'text', text: '回答完毕。' },
      ]),
      origIdx: 1,
    },
    {
      msg: {
        role: 'system',
        id: 'compact:epoch:9',
        parts: [
          {
            kind: 'notice',
            eventId: 'compact:epoch:9',
            text: '已折叠工具输出 · 节省 ~290.5K tok',
            noticeKind: 'compaction',
            status: 'settled',
          },
        ],
      },
      origIdx: 2,
    },
    { msg: { role: 'user', id: 'u2', parts: [{ kind: 'text', text: '是吗' }] }, origIdx: 3 },
  ];

  const projected = projectTimelineForKeyDetails(messages, {
    busy: false,
    lastNonSystemIdx: 3,
  });
  assert.deepEqual(projected.map((item) => item.kind), [
    'user',
    'assistant_turn',
    'system',
    'user',
  ]);
  const turn = projected[1]!;
  assert.equal(turn.kind, 'assistant_turn');
  assert.deepEqual(turn.blocks.map((block) => block.kind), ['process_group', 'reply']);
});

test('shouldAutoOpenProcessGroup keeps key-details cards collapsed on errors while opening for approvals or search hits', () => {
  const errMsgs: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '跑一下测试' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        { kind: 'tool', tool: { id: 'e1', name: 'run_command', args: '{"command":"cargo test"}', status: 'error' } },
        { kind: 'tool', tool: { id: 'i1', name: 'run_command', args: '{"command":"cargo build"}', status: 'incomplete' } },
      ]),
      origIdx: 1,
    },
  ];
  const errProj = projectTimelineForKeyDetails(errMsgs, { busy: false, lastNonSystemIdx: 1 });
  const errTurn = errProj[1];
  assert.equal(errTurn?.kind, 'assistant_turn');
  if (errTurn?.kind !== 'assistant_turn') return;
  const errGroup = errTurn.processGroups[0]!;
  assert.equal(errGroup.summary.hasAttention, true);
  assert.equal(shouldAutoOpenProcessGroup(errGroup), false);

  const searchProj = projectTimelineForKeyDetails(errMsgs, {
    busy: false,
    lastNonSystemIdx: 1,
    searchTrim: 'cargo test',
  });
  const searchTurn = searchProj[1];
  assert.equal(searchTurn?.kind, 'assistant_turn');
  if (searchTurn?.kind !== 'assistant_turn') return;
  assert.equal(shouldAutoOpenProcessGroup(searchTurn.processGroups[0]!), true);

  const approvalMsgs: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u2', parts: [{ kind: 'text', text: '删除旧文件' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m2', [
        { kind: 'tool', tool: { id: 'w1', name: 'run_command', args: '{"command":"rm -f tmp.txt"}', status: 'waiting_approval' } },
      ]),
      origIdx: 1,
    },
  ];
  const approvalProj = projectTimelineForKeyDetails(approvalMsgs, { busy: true, lastNonSystemIdx: 1 });
  const approvalTurn = approvalProj[1];
  assert.equal(approvalTurn?.kind, 'assistant_turn');
  if (approvalTurn?.kind !== 'assistant_turn') return;
  assert.equal(shouldAutoOpenProcessGroup(approvalTurn.processGroups[0]!), true);
});

test('Key Details folds all system_events into process_group and splits at replies and switches', () => {
  const msgs: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '执行构建并巡检' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        {
          kind: 'tool',
          tool: {
            id: 't1',
            name: 'run_command',
            args: '{"command":"cargo build"}',
            status: 'promoted',
            task_id: 'job_1',
            background_kind: 'promoted_foreground',
          },
        },
        {
          kind: 'tool',
          tool: {
            id: 't2',
            name: 'run_command',
            args: '{"command":"npm run dev","run_mode":"service"}',
            status: 'detached',
            task_id: 'job_2',
            background_kind: 'detached_service',
          },
        },
      ]),
      origIdx: 1,
    },
    {
      msg: {
        role: 'user',
        id: 'ev-pulse',
        systemEvent: {
          kind: 'progress_pulse',
          tasks: [
            {
              task_id: 'job_1',
              kind: 'promoted_foreground',
              command: 'cargo build',
              duration_secs: 120,
              progress_summary: 'Compiling crates (45/90)',
            },
          ],
        },
        parts: [{ kind: 'text', text: 'Compiling crates (45/90)' }],
      },
      origIdx: 2,
    },
    {
      msg: {
        role: 'user',
        id: 'ev-done',
        systemEvent: {
          kind: 'task_completed',
          tasks: [
            {
              task_id: 'job_1',
              kind: 'promoted_foreground',
              command: 'cargo build',
              exit_code: 0,
              duration_secs: 185,
            },
          ],
        },
        parts: [{ kind: 'text', text: 'Build finished' }],
      },
      origIdx: 3,
    },
    {
      msg: assistantRecord('m2', [{ kind: 'text', text: '构建阶段完成，继续等待服务结果。' }]),
      origIdx: 4,
    },
    {
      msg: {
        role: 'user',
        id: 'ev-fail',
        systemEvent: {
          kind: 'task_failed',
          tasks: [
            {
              task_id: 'job_2',
              kind: 'detached_service',
              command: 'npm run dev',
              exit_code: 1,
              duration_secs: 210,
              error_snippet: 'EADDRINUSE port 4173',
            },
          ],
        },
        parts: [{ kind: 'text', text: 'Service crashed' }],
      },
      origIdx: 5,
    },
    {
      msg: assistantRecord(
        'm3',
        [{ kind: 'text', text: '已捕获服务异常。' }],
        { switchTo: 'claude-sonnet-4.5', switchEffort: 'high' },
      ),
      origIdx: 6,
    },
  ];
  const projected = projectTimelineForKeyDetails(msgs, {
    busy: false,
    lastNonSystemIdx: 6,
    searchTrim: 'EADDRINUSE',
  });
  assert.equal(projected.length, 2);
  assert.equal(projected[0]?.kind, 'user');
  const turn = projected[1];
  assert.equal(turn?.kind, 'assistant_turn');
  if (turn?.kind !== 'assistant_turn') return;
  assert.deepEqual(turn.blocks.map((b) => b.kind), [
    'process_group',
    'reply',
    'process_group',
    'model_switch',
    'reply',
  ]);
  const g0 = turn.processGroups[0]!;
  // job_1 已完成（同组 task_completed）、job_2 已失败（后续组 task_failed），
  // 两者都不再是活跃后台任务，蓝/绿计数必须归零，避免与完成/失败图标并存。
  assert.equal(g0.summary.promotedCount, 0);
  assert.equal(g0.summary.detachedCount, 0);
  assert.equal(turn.turnSummary?.promotedCount, 0);
  assert.equal(turn.turnSummary?.detachedCount, 0);
  // job_1 completed after its pulse, so the pulse badge is consumed.
  assert.equal(g0.summary.progressPulseCount, 0);
  assert.equal(g0.summary.systemEventCount, 1);
  assert.equal(g0.summary.completedEventCount, 1);
  assert.equal(g0.items.some((it) => it.kind === 'progress_pulse'), true);
  assert.equal(g0.items.some((it) => it.kind === 'system_event'), true);
  assert.equal(shouldAutoOpenProcessGroup(g0), false);

  const g1 = turn.processGroups[1]!;
  assert.equal(g1.summary.systemEventCount, 1);
  assert.equal(g1.summary.failedEventCount, 1);
  assert.deepEqual(g1.summary.rankedCategories, ['events']);
  assert.equal(shouldAutoOpenProcessGroup(g1), true);
});

test('terminal events decrement blue/green counters across groups and simultaneous finishes stay idempotent', () => {
  const promotedTool = (id: string, taskId: string) => ({
    kind: 'tool' as const,
    tool: {
      id,
      name: 'run_command',
      args: `{"command":"${id}"}`,
      status: 'promoted' as const,
      task_id: taskId,
      background_kind: 'promoted_foreground' as const,
    },
  });
  const detachedTool = (id: string, taskId: string) => ({
    kind: 'tool' as const,
    tool: {
      id,
      name: 'run_command',
      args: `{"command":"${id}"}`,
      status: 'detached' as const,
      task_id: taskId,
      background_kind: 'detached_service' as const,
    },
  });
  const handoffTool = (id: string, taskId: string) => ({
    kind: 'tool' as const,
    tool: {
      id,
      name: 'run_command',
      args: `{"command":"${id}","run_mode":"handoff"}`,
      status: 'handoff' as const,
      task_id: taskId,
      background_kind: 'user_handoff' as const,
    },
  });
  const taskRef = (
    taskId: string,
    kind: 'promoted_foreground' | 'detached_service' | 'user_handoff',
  ) => ({
    task_id: taskId,
    kind,
    command: taskId,
    duration_secs: 10,
  });
  const eventMsg = (
    id: string,
    kind:
      | 'task_completed'
      | 'task_failed'
      | 'hard_timeout'
      | 'user_terminated'
      | 'external_killed'
      | 'daemon_restarted'
      | 'progress_pulse'
      | 'hard_timeout_warning',
    tasks: ReturnType<typeof taskRef>[],
  ): { msg: CanvasRecord; origIdx: number } => ({
    msg: {
      role: 'user',
      id,
      systemEvent: { kind, tasks },
      parts: [{ kind: 'text', text: id }],
    },
    origIdx: 0,
  });

  const msgs: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '多任务并发' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        promotedTool('fg_done_1', 'job_fg_done_1'),
        promotedTool('fg_done_2', 'job_fg_done_2'),
        promotedTool('fg_cancel', 'job_fg_cancel'),
        promotedTool('fg_ext', 'job_fg_ext'),
        promotedTool('fg_timeout', 'job_fg_timeout'),
        promotedTool('fg_restart', 'job_fg_restart'),
        promotedTool('fg_fail', 'job_fg_fail'),
        promotedTool('fg_live', 'job_fg_live'),
        detachedTool('bg_cancel', 'job_bg_cancel'),
        detachedTool('bg_live', 'job_bg_live'),
        handoffTool('hd_done', 'job_hd_done'),
        handoffTool('hd_live', 'job_hd_live'),
      ]),
      origIdx: 1,
    },
    { msg: assistantRecord('m2', [{ kind: 'text', text: '先汇报一轮，再等待后台结束。' }]), origIdx: 2 },
    eventMsg('ev_done_batch', 'task_completed', [
      taskRef('job_fg_done_1', 'promoted_foreground'),
      taskRef('job_fg_done_2', 'promoted_foreground'),
    ]),
    // 重复到达同一终态事件必须幂等，不能把计数减成负数。
    eventMsg('ev_done_dup', 'task_completed', [taskRef('job_fg_done_1', 'promoted_foreground')]),
    eventMsg('ev_hd_done', 'task_completed', [taskRef('job_hd_done', 'user_handoff')]),
    // Handoff completion is idempotent too and must never decrement below zero.
    eventMsg('ev_hd_done_dup', 'task_completed', [taskRef('job_hd_done', 'user_handoff')]),
    eventMsg('ev_fail', 'task_failed', [taskRef('job_fg_fail', 'promoted_foreground')]),
    eventMsg('ev_timeout', 'hard_timeout', [taskRef('job_fg_timeout', 'promoted_foreground')]),
    eventMsg('ev_user_stop', 'user_terminated', [
      taskRef('job_fg_cancel', 'promoted_foreground'),
      taskRef('job_bg_cancel', 'detached_service'),
    ]),
    eventMsg('ev_ext', 'external_killed', [taskRef('job_fg_ext', 'promoted_foreground')]),
    eventMsg('ev_restart', 'daemon_restarted', [taskRef('job_fg_restart', 'promoted_foreground')]),
    // 运行态事件不应回收仍在后台的任务。
    eventMsg('ev_pulse', 'progress_pulse', [
      taskRef('job_fg_live', 'promoted_foreground'),
      taskRef('job_bg_live', 'detached_service'),
    ]),
    eventMsg('ev_warn', 'hard_timeout_warning', [taskRef('job_fg_live', 'promoted_foreground')]),
  ];
  msgs.forEach((entry, idx) => {
    entry.origIdx = idx;
  });

  const projected = projectTimelineForKeyDetails(msgs, {
    busy: false,
    lastNonSystemIdx: 11,
  });
  const turn = projected[1];
  assert.equal(turn?.kind, 'assistant_turn');
  if (turn?.kind !== 'assistant_turn') return;
  // 终态事件在后续分组到达，也必须回扣到最早启动后台任务的分组蓝/绿计数。
  assert.equal(turn.processGroups[0]?.summary.promotedCount, 1);
  assert.equal(turn.processGroups[0]?.summary.detachedCount, 1);
  assert.equal(turn.processGroups[0]?.summary.handoffCount, 1);
  assert.equal(turn.turnSummary?.promotedCount, 1);
  assert.equal(turn.turnSummary?.detachedCount, 1);
  assert.equal(turn.turnSummary?.handoffCount, 1);
});

test('Key Details merges consecutive same-task progress_pulse blocks and counts pulses accurately', () => {
  const pulse = (
    id: string,
    taskId: string,
    summary: string,
    origIdx: number,
  ): { msg: CanvasRecord; origIdx: number } => ({
    msg: {
      role: 'user',
      id,
      systemEvent: {
        kind: 'progress_pulse',
        tasks: [
          {
            task_id: taskId,
            kind: taskId.startsWith('svc') ? 'detached_service' : 'promoted_foreground',
            command: taskId.startsWith('svc') ? 'npm run dev' : 'cargo test --workspace',
            duration_secs: origIdx * 60,
            progress_summary: summary,
          },
        ],
      },
      parts: [{ kind: 'text', text: summary }],
    },
    origIdx,
  });

  const msgs: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '跑测试' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        {
          kind: 'tool',
          tool: {
            id: 't1',
            name: 'run_command',
            args: '{"command":"cargo test --workspace"}',
            status: 'promoted',
            task_id: 'job_1',
            background_kind: 'promoted_foreground',
          },
        },
      ]),
      origIdx: 1,
    },
    pulse('p1', 'job_1', 'first pulse check (2m)', 2),
    pulse('p2', 'job_1', 'second pulse check (3m)', 3),
    pulse('p3', 'job_1', 'latest pulse check (4m)', 4),
    pulse('p4', 'svc_2', 'service alive', 5),
    {
      msg: assistantRecord('m2', [
        { kind: 'tool', tool: { id: 't2', name: 'read', args: '{"path":"Cargo.toml"}', status: 'done' } },
      ]),
      origIdx: 6,
    },
    pulse('p5', 'job_1', 'resumed pulse after tool', 7),
  ];

  const projected = projectTimelineForKeyDetails(msgs, { busy: true, lastNonSystemIdx: 6 });
  assert.equal(projected.length, 2);
  if (projected[1]?.kind === 'assistant_turn') {
    const group = projected[1].processGroups[0]!;
    const pulseItems = group.items.filter(
      (it): it is Extract<typeof it, { kind: 'progress_pulse' }> => it.kind === 'progress_pulse',
    );
    assert.equal(pulseItems.length, 3);
    assert.equal(pulseItems[0]?.key, 'p1');
    assert.equal(pulseItems[0]?.pulseCount, 3);
    assert.equal(pulseItems[0]?.text, 'latest pulse check (4m)');
    assert.equal(pulseItems[1]?.key, 'p4');
    assert.equal(pulseItems[1]?.pulseCount, 1);
    assert.equal(pulseItems[2]?.key, 'p5');
    assert.equal(pulseItems[2]?.pulseCount, 1);
    // svc_2 是 detached_service，不会产生进度脉冲（仅 promoted_foreground 计入）。
    assert.equal(group.summary.progressPulseCount, 4);
    assert.equal(projected[1].turnSummary?.progressPulseCount, 4);
  }
});

test('folded process summary ignores git commit/read-only diffstat output', () => {
  const msgs: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '提交并查看状态' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        {
          kind: 'tool',
          tool: {
            id: 'g1',
            name: 'run_command',
            args: JSON.stringify({
              command: "git add a.rs && git commit -F - <<'EOF'\nfix\n\nCo-Authored-By: jeikcode <code@jeikcode.top>\nEOF",
            }),
            status: 'done',
            output: '[beta cb461447] fix: test\n 3 files changed, 120 insertions(+), 420 deletions(-)',
          },
        },
        {
          kind: 'tool',
          tool: {
            id: 'g2',
            name: 'run_command',
            args: JSON.stringify({ command: 'git status --short && git diff --stat' }),
            status: 'done',
            output: ' 1 file changed, 2 insertions(+), 1 deletion(-)',
          },
        },
      ]),
      origIdx: 1,
    },
  ];
  const projected = projectTimelineForKeyDetails(msgs, { busy: false, lastNonSystemIdx: 1 });
  const turn = projected[1];
  assert.equal(turn?.kind, 'assistant_turn');
  if (turn?.kind !== 'assistant_turn') return;
  assert.equal(turn.processGroups[0]?.summary.additions, 0);
  assert.equal(turn.processGroups[0]?.summary.deletions, 0);
  assert.equal(turn.turnSummary?.additions, 0);
  assert.equal(turn.turnSummary?.deletions, 0);
  assert.equal(turn.turnSummary?.toolCount, 2);
});

test('folded process summary ignores read-only git show/diff --stat chained with temp writes', () => {
  const msgs: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '暂存补丁' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        {
          kind: 'tool',
          tool: {
            id: 'g1',
            name: 'bash',
            args: JSON.stringify({
              command:
                'git show HEAD:src/a.rs > F:/temp/a.rs && diff -u a.rs b.rs > F:/temp/a.patch; git apply --cached F:/temp/a.patch && git diff --cached --stat',
            }),
            status: 'done',
            output: ' 1 file changed, 27334 insertions(+), 27368 deletions(-)',
          },
        },
      ]),
      origIdx: 1,
    },
  ];
  const projected = projectTimelineForKeyDetails(msgs, { busy: false, lastNonSystemIdx: 1 });
  const turn = projected[1];
  assert.equal(turn?.kind, 'assistant_turn');
  if (turn?.kind !== 'assistant_turn') return;
  assert.equal(turn.processGroups[0]?.summary.additions, 0);
  assert.equal(turn.processGroups[0]?.summary.deletions, 0);
  assert.equal(turn.turnSummary?.additions, 0);
  assert.equal(turn.turnSummary?.deletions, 0);
});

test('folded process summary ignores git commit diffstat when command removes a temp file', () => {
  const msgs: Array<{ msg: CanvasRecord; origIdx: number }> = [
    { msg: { role: 'user', id: 'u1', parts: [{ kind: 'text', text: '提交并清理临时文件' }] }, origIdx: 0 },
    {
      msg: assistantRecord('m1', [
        {
          kind: 'tool',
          tool: {
            id: 'w1',
            name: 'write',
            args: JSON.stringify({ file_path: 'a.rs', content: 'one\ntwo\nthree' }),
            status: 'done',
            output: '',
          },
        },
        {
          kind: 'tool',
          tool: {
            id: 'g1',
            name: 'bash',
            args: JSON.stringify({
              command:
                'git add -- a.rs && git commit -F msg.txt && rm -f msg.txt && git status --short && git log -1 --oneline',
            }),
            status: 'done',
            output: '[beta 9068f6b] feat: test\n 10 files changed, 890 insertions(+), 120 deletions(-)',
          },
        },
      ]),
      origIdx: 1,
    },
  ];
  const projected = projectTimelineForKeyDetails(msgs, { busy: false, lastNonSystemIdx: 1 });
  const turn = projected[1];
  assert.equal(turn?.kind, 'assistant_turn');
  if (turn?.kind !== 'assistant_turn') return;
  assert.equal(turn.processGroups[0]?.summary.additions, 3);
  assert.equal(turn.processGroups[0]?.summary.deletions, 0);
  assert.equal(turn.turnSummary?.additions, 3);
  assert.equal(turn.turnSummary?.deletions, 0);
});

test('Key Details classifies progress_pulse with trailing reasoning under events category', () => {
  const msgs: Array<{ msg: CanvasRecord; origIdx: number }> = [
    {
      msg: {
        role: 'user',
        id: 'pulse-1',
        systemEvent: {
          kind: 'progress_pulse',
          tasks: [
            {
              task_id: 'job_6aac74ad',
              kind: 'promoted_foreground',
              command: 'sleep 600',
              duration_secs: 147,
              progress_summary: 'Task [job_6aac74ad] alive (2m27s)',
            },
            {
              task_id: 'job_67006459',
              kind: 'promoted_foreground',
              command: 'sleep 600',
              duration_secs: 147,
              progress_summary: 'Task [job_67006459] alive (2m27s)',
            },
          ],
        },
        parts: [{ kind: 'text', text: '<system-event>pulse</system-event>' }],
      },
      origIdx: 0,
    },
    {
      msg: assistantRecord('a-pulse-1', [
        { kind: 'reasoning', text: 'Both concurrent tasks reported healthy pulse; acknowledge briefly.' },
        { kind: 'text', text: '收到任务 A 与 B 的并发进度检查，均正常推进。' },
      ]),
      origIdx: 1,
    },
  ];
  const projected = projectTimelineForKeyDetails(msgs, { busy: false, lastNonSystemIdx: 1 });
  assert.equal(projected.length, 1);
  assert.equal(projected[0]?.kind, 'assistant_turn');
  if (projected[0]?.kind === 'assistant_turn') {
    const g = projected[0].processGroups[0]!;
    assert.equal(g.summary.progressPulseCount, 2);
    assert.equal(g.summary.reasoningCount, 1);
    assert.deepEqual(g.summary.rankedCategories, ['events']);
    assert.equal(g.summary.liveCategory, 'events');
  }
});

test('summarizeProcessItems excludes failed and incomplete writes from diff totals', () => {
  const okArgs = JSON.stringify({ file_path: 'a.ts', old_string: 'a', new_string: 'b\nc' });
  const failArgs = JSON.stringify({ file_path: 'b.ts', old_string: 'x', new_string: 'y\nz\nw' });
  const incompleteArgs = JSON.stringify({ file_path: 'c.ts', content: '1\n2\n3\n4' });
  const summary = summarizeProcessItems([
    {
      kind: 'tool',
      key: 'e1',
      tool: { id: 'e1', name: 'edit', args: okArgs, output: '', status: 'done' },
      origIdx: 1,
    },
    {
      kind: 'tool',
      key: 'e2',
      tool: {
        id: 'e2',
        name: 'edit',
        args: failArgs,
        output: 'edit: hunk 1/1 failed. The file was NOT modified.',
        status: 'error',
      },
      origIdx: 1,
    },
    {
      kind: 'tool',
      key: 'e3',
      tool: { id: 'e3', name: 'write', args: incompleteArgs, output: 'failed', status: 'incomplete' },
      origIdx: 1,
    },
  ]);
  assert.equal(summary.additions, 2);
  assert.equal(summary.deletions, 1);
});

test('progress pulse count decrements on terminal events and never goes negative', () => {
  const pulse = (id: string, origIdx: number) => ({
    msg: {
      role: 'user' as const,
      id,
      systemEvent: {
        kind: 'progress_pulse' as const,
        tasks: [
          {
            task_id: 'job_1',
            kind: 'promoted_foreground' as const,
            command: 'cargo build',
            duration_secs: 60,
            progress_summary: 'building',
          },
        ],
      },
      parts: [{ kind: 'text' as const, text: 'building' }],
    },
    origIdx,
  });
  const terminal = (id: string, kind: 'task_completed' | 'task_failed', origIdx: number) => ({
    msg: {
      role: 'user' as const,
      id,
      systemEvent: {
        kind,
        tasks: [
          {
            task_id: 'job_1',
            kind: 'promoted_foreground' as const,
            command: 'cargo build',
            duration_secs: 60,
          },
        ],
      },
      parts: [{ kind: 'text' as const, text: kind }],
    },
    origIdx,
  });

  const pulse2Msgs = [
    { msg: { role: 'user' as const, id: 'u0', parts: [{ kind: 'text' as const, text: 'run' }] }, origIdx: 0 },
    pulse('p1', 1),
    pulse('p2', 2),
    terminal('t1', 'task_completed', 3),
    {
      msg: assistantRecord('a1', [{ kind: 'text', text: 'done' }]),
      origIdx: 4,
    },
  ];
  const p2Turn = projectTimelineForKeyDetails(pulse2Msgs, {
    busy: false,
    lastNonSystemIdx: 4,
  })[1];
  assert.equal(p2Turn?.kind, 'assistant_turn');
  if (p2Turn?.kind === 'assistant_turn') {
    assert.equal(p2Turn.processGroups[0]?.summary.progressPulseCount, 1);
    assert.equal(p2Turn.turnSummary?.progressPulseCount, 1);
  }

  const pulseFloorMsgs = [
    { msg: { role: 'user' as const, id: 'u0', parts: [{ kind: 'text' as const, text: 'run' }] }, origIdx: 0 },
    pulse('p1', 1),
    terminal('t1', 'task_failed', 2),
    terminal('t2', 'task_completed', 3),
    {
      msg: assistantRecord('a1', [{ kind: 'text', text: 'done' }]),
      origIdx: 4,
    },
  ];
  const floorTurn = projectTimelineForKeyDetails(pulseFloorMsgs, {
    busy: false,
    lastNonSystemIdx: 4,
  })[1];
  assert.equal(floorTurn?.kind, 'assistant_turn');
  if (floorTurn?.kind === 'assistant_turn') {
    assert.equal(floorTurn.processGroups[0]?.summary.progressPulseCount, 0);
    assert.equal(floorTurn.turnSummary?.progressPulseCount, 0);
  }
});

test('failed background task count is temporary and clears on a later matching bash success', () => {
  const event = (
    id: string,
    kind: 'task_failed' | 'task_completed',
    taskKind: 'promoted_foreground' | 'detached_service',
    taskId: string,
    origIdx: number,
  ) => ({
    msg: {
      role: 'user' as const,
      id,
      systemEvent: {
        kind,
        tasks: [
          {
            task_id: taskId,
            kind: taskKind,
            command: 'cargo test',
            duration_secs: 30,
            ...(kind === 'task_failed' ? { exit_code: 1 } : {}),
          },
        ],
      },
      parts: [{ kind: 'text' as const, text: id }],
    },
    origIdx,
  });
  const bashSuccess = (id: string, origIdx: number) => ({
    msg: assistantRecord(id, [
      {
        kind: 'tool',
        tool: {
          id: `${id}-tool`,
          name: 'run_command',
          args: '{"command":"echo ok"}',
          status: 'done' as const,
          output: 'ok',
        },
      },
    ]),
    origIdx,
  });

  const bothCanceled = [
    { msg: { role: 'user' as const, id: 'u0', parts: [{ kind: 'text' as const, text: 'run' }] }, origIdx: 0 },
    event('f_fg', 'task_failed', 'promoted_foreground', 'job_fg', 1),
    event('f_bg', 'task_failed', 'detached_service', 'job_bg', 2),
    bashSuccess('m_tool', 3),
    event('done_bg', 'task_completed', 'detached_service', 'job_bg', 4),
    { msg: assistantRecord('a1', [{ kind: 'text', text: 'ok' }]), origIdx: 5 },
  ];
  const turn = projectTimelineForKeyDetails(bothCanceled, {
    busy: false,
    lastNonSystemIdx: 5,
  })[1];
  assert.equal(turn?.kind, 'assistant_turn');
  if (turn?.kind === 'assistant_turn') {
    assert.equal(turn.processGroups[0]?.summary.failedEventCount, 0);
    assert.equal(turn.turnSummary?.failedEventCount, 0);
  }

  // Foreground success must not clear a detached-service failure.
  const kindMismatch = [
    { msg: { role: 'user' as const, id: 'u0', parts: [{ kind: 'text' as const, text: 'run' }] }, origIdx: 0 },
    event('f_bg', 'task_failed', 'detached_service', 'job_bg', 1),
    bashSuccess('m_tool', 2),
    { msg: assistantRecord('a1', [{ kind: 'text', text: 'ok' }]), origIdx: 3 },
  ];
  const mismatchTurn = projectTimelineForKeyDetails(kindMismatch, {
    busy: false,
    lastNonSystemIdx: 3,
  })[1];
  assert.equal(mismatchTurn?.kind, 'assistant_turn');
  if (mismatchTurn?.kind === 'assistant_turn') {
    assert.equal(mismatchTurn.processGroups[0]?.summary.failedEventCount, 1);
  }
});
