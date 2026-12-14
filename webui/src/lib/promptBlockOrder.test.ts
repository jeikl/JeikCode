import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  movePromptBlock,
  relabelBlockForRole,
  type DraggablePromptBlock,
} from './promptBlockOrder.ts';

function block(
  id: string,
  label: string,
  role: 'system' | 'user',
  extra: Partial<DraggablePromptBlock> = {},
): DraggablePromptBlock {
  return { id, label, role, kind: 'custom', readonly: false, ...extra };
}

test('relabelBlockForRole swaps System and User prefixes on cross-area moves', () => {
  assert.equal(relabelBlockForRole('System Block 2', 'user'), 'User Block 2');
  assert.equal(relabelBlockForRole('system custom', 'user'), 'User custom');
  assert.equal(relabelBlockForRole('User Block 1', 'system'), 'System Block 1');
  assert.equal(relabelBlockForRole('My Custom Note', 'user'), 'My Custom Note');
});

test('movePromptBlock keeps locked System Block 1 pinned at index 0', () => {
  const sys = [
    block('sys-1', 'System Block 1', 'system', { kind: 'core_locked', readonly: true }),
    block('sys-2', 'System Block 2', 'system'),
    block('sys-3', 'System Block 3', 'system'),
  ];
  const usr = [block('usr-1', 'User Block 1', 'user')];

  // Cannot move locked sys-1
  const lockedAttempt = movePromptBlock(sys, usr, 'system', 'sys-1', 'user', 0);
  assert.equal(lockedAttempt.moved, false);

  // Dropping at index 0 in system clamps to index 1 (after sys-1)
  const res = movePromptBlock(sys, usr, 'system', 'sys-3', 'system', 0);
  assert.equal(res.moved, true);
  assert.deepEqual(
    res.systemBlocks.map((b) => b.id),
    ['sys-1', 'sys-3', 'sys-2'],
  );
});

test('movePromptBlock converts prefix across System <-> User and preserves order', () => {
  const sys = [
    block('sys-1', 'System Block 1', 'system', { kind: 'core_locked', readonly: true }),
    block('sys-2', 'System Block 2', 'system'),
  ];
  const usr = [block('usr-1', 'User Block 1', 'user')];

  const toUser = movePromptBlock(sys, usr, 'system', 'sys-2', 'user', 1);
  assert.equal(toUser.moved, true);
  assert.deepEqual(
    toUser.systemBlocks.map((b) => b.id),
    ['sys-1'],
  );
  assert.deepEqual(
    toUser.userBlocks.map((b) => [b.id, b.role, b.label]),
    [
      ['usr-1', 'user', 'User Block 1'],
      ['sys-2', 'user', 'User Block 2'],
    ],
  );

  const backToSys = movePromptBlock(toUser.systemBlocks, toUser.userBlocks, 'user', 'usr-1', 'system', 1);
  assert.equal(backToSys.moved, true);
  assert.deepEqual(
    backToSys.systemBlocks.map((b) => [b.id, b.role, b.label]),
    [
      ['sys-1', 'system', 'System Block 1'],
      ['usr-1', 'system', 'System Block 1'],
    ],
  );
});

test('movePromptBlock locks core_editable system blocks inside System Prompt Area', () => {
  const sys = [
    block('sys-1', 'Environment', 'system', { kind: 'core_locked', readonly: true }),
    block('sys-2', 'System Rules', 'system', { kind: 'core_editable', readonly: false }),
    block('sys-3', 'Command Execution', 'system', { kind: 'core_editable', readonly: false }),
  ];
  const usr = [block('usr-1', 'User Block 1', 'user')];

  // Q2.A: core_editable blocks cannot be dragged into User Prompt Area
  const toUser = movePromptBlock(sys, usr, 'system', 'sys-2', 'user', 0);
  assert.equal(toUser.moved, false);
  assert.deepEqual(toUser.systemBlocks.map((b) => b.id), ['sys-1', 'sys-2', 'sys-3']);
  assert.deepEqual(toUser.userBlocks.map((b) => b.id), ['usr-1']);

  // Can still reorder within System Prompt Area (clamped after sys-1)
  const inSystem = movePromptBlock(sys, usr, 'system', 'sys-3', 'system', 0);
  assert.equal(inSystem.moved, true);
  assert.deepEqual(inSystem.systemBlocks.map((b) => b.id), ['sys-1', 'sys-3', 'sys-2']);
});

test('movePromptBlock lets user-area builtin blocks reorder but never cross into System area', () => {
  const sys = [block('sys-2', 'System Rules', 'system', { kind: 'core_editable' })];
  const usr = [
    block('usr-1', 'Toolcall Batch', 'user', { kind: 'core_editable' }),
    block('user-custom-1', 'User Block 1', 'user'),
  ];

  const reordered = movePromptBlock(sys, usr, 'user', 'usr-1', 'user', 2);
  assert.equal(reordered.moved, true);
  assert.deepEqual(reordered.userBlocks.map((b) => b.id), ['user-custom-1', 'usr-1']);

  const movedOut = movePromptBlock(sys, usr, 'user', 'usr-1', 'system', 1);
  assert.equal(movedOut.moved, false);
  assert.deepEqual(movedOut.userBlocks.map((b) => b.id), ['usr-1', 'user-custom-1']);
  assert.deepEqual(movedOut.systemBlocks.map((b) => b.id), ['sys-2']);
});
