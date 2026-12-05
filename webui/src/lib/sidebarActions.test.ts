import assert from 'node:assert/strict';
import test from 'node:test';

import {
  computeVisibleProjectActions,
  computeVisibleSessionActions,
  sortProjectsWithPins,
  sortSessionsWithPins,
} from './sidebarActions.ts';

test('desktop 280px sidebar keeps all 4 non-pin project outer actions visible', () => {
  // sidebarWidth 280px => .session-list-body clientWidth ~274px; Pin lives inside three-dots menu
  const idle = computeVisibleProjectActions({
    containerWidth: 274,
    hasWorkingDir: true,
    isPinned: false,
  });
  assert.deepEqual(idle.visible, ['explorer', 'copy', 'new', 'remove']);
  assert.deepEqual(idle.overflow, []);

  const pinned = computeVisibleProjectActions({
    containerWidth: 274,
    hasWorkingDir: true,
    isPinned: true,
  });
  assert.deepEqual(pinned.visible, ['explorer', 'copy', 'new', 'remove']);
  assert.deepEqual(pinned.overflow, []);
});

test('narrow sidebar / tiny phone overflows lower-priority project actions into three-dot menu first', () => {
  // 214px container width overflows remove first while keeping New & Copy outside
  const narrow = computeVisibleProjectActions({
    containerWidth: 214,
    hasWorkingDir: true,
    isPinned: false,
  });
  assert.equal(narrow.visible.includes('new'), true);
  assert.equal(narrow.visible.includes('copy'), true);
  assert.equal(narrow.overflow.includes('remove'), true);

  // Without working_dir, explorer is omitted from both visible and overflow
  const noDir = computeVisibleProjectActions({
    containerWidth: 274,
    hasWorkingDir: false,
    isPinned: false,
  });
  assert.deepEqual(noDir.visible, ['copy', 'new', 'remove']);
  assert.deepEqual(noDir.overflow, []);
});

test('desktop 280px & mobile 320px drawer keep Copy and Fork outside on session rows (Pin in kebab)', () => {
  const desktop = computeVisibleSessionActions({
    containerWidth: 274,
    canFork: true,
    isPinned: true,
    hasStatusIndicator: false,
    indented: true,
  });
  assert.deepEqual(desktop.visible, ['copy', 'fork']);
  assert.deepEqual(desktop.overflow, []);

  const runningPinned = computeVisibleSessionActions({
    containerWidth: 274,
    canFork: true,
    isPinned: true,
    hasStatusIndicator: true,
    indented: true,
  });
  assert.deepEqual(runningPinned.visible, ['copy', 'fork']);
  assert.deepEqual(runningPinned.overflow, []);
});

test('cramped width overflows Fork then Copy into three-dot menu on session rows', () => {
  const mediumTight = computeVisibleSessionActions({
    containerWidth: 222,
    canFork: true,
    isPinned: false,
    hasStatusIndicator: false,
    indented: true,
  });
  assert.equal(mediumTight.visible[0], 'copy');
  assert.equal(mediumTight.overflow.includes('fork'), true);

  const superTight = computeVisibleSessionActions({
    containerWidth: 180,
    canFork: true,
    isPinned: true,
    hasStatusIndicator: true,
    indented: true,
  });
  assert.deepEqual(superTight.visible, []);
  assert.deepEqual(superTight.overflow, ['copy', 'fork']);

  const selecting = computeVisibleSessionActions({
    containerWidth: 320,
    canFork: true,
    isPinned: false,
    hasStatusIndicator: false,
    selectMode: true,
  });
  assert.deepEqual(selecting.visible, []);
  assert.deepEqual(selecting.overflow, []);
});

test('sortSessionsWithPins keeps pinned sessions immune to running state and updated_at activity', () => {
  const sessions = [
    { id: 'unpinned-running-new', updated_at: 99999 },
    { id: 'pinned-old-1', updated_at: 10 },
    { id: 'pinned-old-2', updated_at: 500 },
    { id: 'unpinned-idle-mid', updated_at: 50000 },
  ];
  const pinnedMap = {
    'pinned-old-1': 1000,
    'pinned-old-2': 2000, // pinned later -> stays above pinned-old-1 regardless of updated_at
  };
  const activeSet = new Set(['unpinned-running-new', 'pinned-old-1']);

  const sorted = sortSessionsWithPins(sessions, pinnedMap, activeSet);
  // Even though pinned-old-1 is running and pinned-old-2 has smaller updated_at than unpinned-running-new,
  // pinned order stays strictly governed by pinned_sessions timestamp (2000 before 1000),
  // followed by unpinned running then unpinned idle.
  assert.deepEqual(
    sorted.map((s) => s.id),
    ['pinned-old-2', 'pinned-old-1', 'unpinned-running-new', 'unpinned-idle-mid'],
  );
});

test('sortProjectsWithPins sorts pinned projects independently of session pins and activity', () => {
  const projects = [
    { hash: 'p-busy', activity: 9000, running: true },
    { hash: 'p-idle', activity: 100, running: false },
    { hash: 'p-pin-first', activity: 50, running: false },
    { hash: 'p-pin-second', activity: 10, running: false },
  ];
  const pinnedMap = {
    'p-pin-first': 1000,
    'p-pin-second': 2000,
  };

  const sorted = sortProjectsWithPins(
    projects,
    pinnedMap,
    (p) => p.running,
    (p) => p.activity,
  );
  assert.deepEqual(
    sorted.map((p) => p.hash),
    ['p-pin-second', 'p-pin-first', 'p-busy', 'p-idle'],
  );
});
