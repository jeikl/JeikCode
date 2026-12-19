import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reduceCanvasEvent } from './actions.ts';
import { subtasksFromTaskArgs, type SubtaskItem } from '../subtasks.ts';

type Row = {
  role: string;
  parts: Array<{ kind: string; tool?: Record<string, unknown> }>;
  seq?: number;
};

function toolOf(rows: Row[], id: string) {
  for (const row of rows) {
    for (const part of row.parts ?? []) {
      if (part.kind === 'tool' && part.tool?.id === id) return part.tool;
    }
  }
  return undefined;
}

test('tool typed actions: start, live append, replay replace, finish', () => {
  let rows: Row[] = [{ role: 'assistant', parts: [], seq: 1 }];
  rows = reduceCanvasEvent(rows, {
    type: 'tool_start',
    tool: { id: 't1', name: 'bash', args: '{}', status: 'pending' },
  });
  assert.equal(toolOf(rows, 't1')?.status, 'pending');

  rows = reduceCanvasEvent(rows, { type: 'tool_output', id: 't1', chunk: 'a' });
  rows = reduceCanvasEvent(rows, { type: 'tool_output', id: 't1', chunk: 'b' });
  assert.equal(toolOf(rows, 't1')?.output, 'ab');

  rows = reduceCanvasEvent(rows, {
    type: 'tool_output',
    id: 't1',
    chunk: 'AB',
    replay: true,
  });
  assert.equal(toolOf(rows, 't1')?.output, 'AB', 'replay replaces the accumulated output');

  rows = reduceCanvasEvent(rows, { type: 'tool_finished', id: 't1', success: true });
  assert.equal(toolOf(rows, 't1')?.status, 'done');
});

test('parallel tool_finished exposes an early per-tool output without touching siblings', () => {
  let rows: Row[] = reduceCanvasEvent([{ role: 'assistant', parts: [], seq: 1 }], {
    type: 'tool_start',
    tool: { id: 'edit-1', name: 'edit', args: '{}', status: 'pending' },
  });
  rows = reduceCanvasEvent(rows, {
    type: 'tool_start',
    tool: { id: 'bash-2', name: 'bash', args: '{}', status: 'pending' },
  });
  rows = reduceCanvasEvent(rows, {
    type: 'tool_finished',
    id: 'edit-1',
    success: true,
    output: 'Edited src/a.rs',
  });
  assert.equal(toolOf(rows, 'edit-1')?.status, 'done');
  assert.equal(toolOf(rows, 'edit-1')?.output, 'Edited src/a.rs');
  assert.equal(toolOf(rows, 'bash-2')?.status, 'pending');
  assert.equal(toolOf(rows, 'bash-2')?.output, undefined);
  // Authoritative result later still replaces the preview.
  rows = reduceCanvasEvent(rows, {
    type: 'tool_result',
    id: 'edit-1',
    name: 'edit',
    output: 'final diff',
    success: true,
  });
  assert.equal(toolOf(rows, 'edit-1')?.output, 'final diff');
});

test('repeated task tool_start never regresses running subtasks to waiting', () => {
  const args = JSON.stringify({
    tasks: [
      { subagent_type: 'explore', description: 'frontend' },
      { subagent_type: 'explore', description: 'backend' },
      { subagent_type: 'explore', description: 'tokens' },
    ],
  });
  const running: SubtaskItem[] = subtasksFromTaskArgs(args)!.map((item, index) => ({
    ...item,
    model: 'model',
    activity: index === 1 ? 'reading files' : 'running',
    outputTokens: index === 1 ? 60398 : 0,
    status: 'running',
  }));
  let rows: Row[] = reduceCanvasEvent([{ role: 'assistant', parts: [], seq: 1 }], {
    type: 'tool_start',
    tool: { id: 'task-1', name: 'task', args, status: 'pending', subtasks: running },
  });

  rows = reduceCanvasEvent(rows, {
    type: 'tool_start',
    tool: {
      id: 'task-1',
      name: 'task',
      args,
      status: 'pending',
      subtasks: subtasksFromTaskArgs(args),
    },
  });
  const task = toolOf(rows, 'task-1') as { subtasks: SubtaskItem[] };
  assert.equal(task.subtasks.filter((item) => item.status === 'running').length, 3);
  assert.equal(task.subtasks[1]!.activity, 'reading files');
  assert.equal(task.subtasks[1]!.outputTokens, 60398);
});

test('tool_start on an empty canvas creates an assistant row', () => {
  const rows = reduceCanvasEvent([] as Row[], {
    type: 'tool_start',
    tool: { id: 't-empty', name: 'bash', args: '{}', status: 'pending' },
  });
  assert.equal(rows.length, 1);
  assert.equal(rows[0]?.role, 'assistant');
  assert.equal(toolOf(rows, 't-empty')?.status, 'pending');
});

test('tool_result rebuilds a missing tool card from the authoritative result', () => {
  const rows = reduceCanvasEvent(
    [{ role: 'assistant', parts: [], seq: 1 }],
    { type: 'tool_result', id: 'lost-start', name: 'bash', output: 'ok', success: true },
  );
  const tool = toolOf(rows, 'lost-start');
  assert.ok(tool, 'missing tool_start must not drop the result');
  assert.equal(tool?.status, 'done');
  assert.equal(tool?.output, 'ok');
});

test('promoted and detached tool status is never downgraded by subsequent tool_result or tool_finished', () => {
  let rows: Row[] = [{ role: 'assistant', parts: [], seq: 1 }];
  rows = reduceCanvasEvent(rows, {
    type: 'tool_start',
    tool: { id: 'fg-1', name: 'run_command', args: '{"command":"npm test"}', status: 'pending' },
  });
  rows = reduceCanvasEvent(rows, {
    type: 'tool_result',
    id: 'fg-1',
    name: 'run_command',
    output: 'Promoted to background job_fg1',
    success: true,
    taskId: 'job_fg1',
    backgroundKind: 'promoted_foreground',
  });
  assert.equal(toolOf(rows, 'fg-1')?.status, 'promoted');
  assert.equal(toolOf(rows, 'fg-1')?.task_id, 'job_fg1');

  // Re-arriving /chat tool_result or tool_finished must not downgrade promoted -> done.
  rows = reduceCanvasEvent(rows, {
    type: 'tool_result',
    id: 'fg-1',
    name: 'run_command',
    output: 'Promoted to background job_fg1',
    success: true,
  });
  rows = reduceCanvasEvent(rows, { type: 'tool_finished', id: 'fg-1', success: true });
  assert.equal(toolOf(rows, 'fg-1')?.status, 'promoted');
});

test('visible_system_event inserts and idempotently updates by messageId', () => {
  let rows: Row[] = [{ role: 'assistant', parts: [], seq: 1 }];
  rows = reduceCanvasEvent(rows, {
    type: 'visible_system_event',
    messageId: 'ev-msg-1',
    text: 'task completed cleanly',
    systemEvent: {
      kind: 'task_completed',
      tasks: [
        {
          task_id: 'job_1',
          kind: 'promoted_foreground',
          command: 'cargo test',
          exit_code: 0,
          duration_secs: 42,
        },
      ],
    },
    turnRootMessageId: 'root-u-1',
    ts: 1000,
    seq: 2,
  });
  assert.equal(rows.length, 2);
  const inserted = rows[1] as Row & { id?: string; readOnly?: boolean; systemEvent?: { kind: string } };
  assert.equal(inserted.id, 'ev-msg-1');
  assert.equal(inserted.readOnly, true);
  assert.equal(inserted.systemEvent?.kind, 'task_completed');

  // Replaying same messageId must update in place rather than duplicating.
  rows = reduceCanvasEvent(rows, {
    type: 'visible_system_event',
    messageId: 'ev-msg-1',
    text: 'task completed cleanly (updated)',
    systemEvent: { kind: 'task_completed', tasks: [] },
    seq: 2,
  });
  assert.equal(rows.length, 2);
});

test('visible_system_event inserts before pending optimistic user row so user prompt starts next block', () => {
  let rows: Row[] = [
    { role: 'assistant', id: 'asst-1', parts: [], seq: 1 },
    { role: 'user', id: 'req-opt-1', clientInputId: 'req-opt-1', parts: [{ kind: 'text', text: 'user prompt' }] },
  ];
  rows = reduceCanvasEvent(rows, {
    type: 'visible_system_event',
    messageId: 'pulse-msg-1',
    text: '<system-event type="progress_pulse">...</system-event>',
    systemEvent: { kind: 'progress_pulse', tasks: [] },
    turnRootMessageId: 'root-u-1',
    beforeMessageIds: ['req-opt-1'],
  });
  assert.deepEqual(
    rows.map((r) => r.id),
    ['asst-1', 'pulse-msg-1', 'req-opt-1'],
  );
});
