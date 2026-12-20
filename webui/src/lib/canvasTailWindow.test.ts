import assert from 'node:assert/strict';
import { test } from 'node:test';
import { foldCanvasTailWindow, snapOlderPageStart } from './canvasTailWindow.ts';

type Row = { id: string; role: string; sourceIndex: number; systemEvent?: unknown; isSteer?: boolean };

function rows(n: number): Row[] {
  return Array.from({ length: n }, (_, i) => ({
    id: `m${i}`,
    role: i % 3 === 0 ? 'user' : i % 3 === 1 ? 'assistant' : 'tool',
    sourceIndex: i,
  }));
}

test('foldCanvasTailWindow snaps the start back to the nearest outline turn (daemon tail semantics)', () => {
  const all = rows(10);
  const turns = [{ index: 1 }, { index: 4 }, { index: 8 }];
  // 10 rows, tail=3 → rawStart=7 (sourceIndex 7). Last turn <= 7 is 4 → window = rows[4..10)
  const folded = foldCanvasTailWindow(all, 3, { turns });
  assert.equal(folded.folded, true);
  assert.equal(folded.offset, 4);
  assert.deepEqual(folded.rows.map((r) => r.sourceIndex), [4, 5, 6, 7, 8, 9]);
});

test('foldCanvasTailWindow keeps exact turn start when the window lands on it', () => {
  const all = rows(10);
  const turns = [{ index: 4 }, { index: 7 }];
  const folded = foldCanvasTailWindow(all, 3, { turns });
  assert.equal(folded.offset, 7);
  assert.equal(folded.rows.length, 3);
});

test('foldCanvasTailWindow returns the same array when the canvas already fits the window', () => {
  const all = rows(4);
  const folded = foldCanvasTailWindow(all, 48, { turns: [{ index: 1 }] });
  assert.equal(folded.folded, false);
  assert.equal(folded.rows, all);
  assert.equal(folded.offset, 0);
});

test('foldCanvasTailWindow falls back to scanning visible user questions when outline is absent', () => {
  const all = rows(10);
  // 去掉系统事件卡与转向卡，二者都不算轮次起点
  all[5] = { ...all[5], role: 'user', systemEvent: { kind: 'compaction' } };
  all[6] = { ...all[6], role: 'user', isSteer: true };
  const folded = foldCanvasTailWindow(all, 3, {});
  // rawStart=7 → 往前最近的真实提问是 sourceIndex 3（role user, 非系统卡/转向卡）
  assert.equal(folded.offset, 3);
  assert.deepEqual(folded.rows.map((r) => r.sourceIndex), [3, 4, 5, 6, 7, 8, 9]);
});

test('foldCanvasTailWindow never cuts when no user turn precedes the raw start', () => {
  const all = rows(6).map((r) => ({ ...r, role: 'assistant' }));
  const folded = foldCanvasTailWindow(all, 2, {});
  assert.equal(folded.folded, true);
  assert.equal(folded.offset, 4);
  assert.equal(folded.rows.length, 2);
});

test('snapOlderPageStart mirrors backend before_seq snapping to a turn boundary', () => {
  const all = rows(12);
  const turns = [{ index: 0 }, { index: 5 }, { index: 9 }];
  // candidate 8 lands mid-turn (turn starts at 5) → snap to 5
  assert.equal(snapOlderPageStart(all, 8, { turns }), 5);
  // candidate 9 is exactly a turn start → stays
  assert.equal(snapOlderPageStart(all, 9, { turns }), 9);
  assert.equal(snapOlderPageStart(all, 0, { turns }), 0);
});

test('snapOlderPageStart falls back to user-row scan without outline', () => {
  const all: Row[] = [
    { id: 'q0', role: 'user', sourceIndex: 0 },
    { id: 'a0', role: 'assistant', sourceIndex: 1 },
    { id: 'q1', role: 'user', sourceIndex: 2 },
    { id: 'a1', role: 'assistant', sourceIndex: 3 },
    { id: 'a2', role: 'tool', sourceIndex: 4 },
    { id: 'a3', role: 'assistant', sourceIndex: 5 },
    { id: 'a4', role: 'assistant', sourceIndex: 6 },
  ];
  assert.equal(snapOlderPageStart(all, 6, {}), 2);
});
