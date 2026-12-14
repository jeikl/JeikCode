import assert from 'node:assert/strict';
import test from 'node:test';

import {
  applyLockedSlotOrder,
  computeVisibleProjectActions,
  computeVisibleSessionActions,
  lockUnpinnedSlotInPlace,
  reorderPinnedTimestampMap,
  reorderUnpinnedWithSlotLock,
  sortProjectsWithPins,
  sortSessionsWithPins,
} from './sidebarActions.ts';

test('desktop 280px sidebar keeps 3 safe project outer actions visible (remove & pin live in three-dot menu)', () => {
  // sidebarWidth 280px => .session-list-body clientWidth ~274px; Pin & Remove live inside three-dots menu
  const idle = computeVisibleProjectActions({
    containerWidth: 274,
    hasWorkingDir: true,
    isPinned: false,
  });
  assert.deepEqual(idle.visible, ['explorer', 'copy', 'new']);
  assert.deepEqual(idle.overflow, []);

  const pinned = computeVisibleProjectActions({
    containerWidth: 274,
    hasWorkingDir: true,
    isPinned: true,
  });
  assert.deepEqual(pinned.visible, ['explorer', 'copy', 'new']);
  assert.deepEqual(pinned.overflow, []);
});

test('narrow sidebar / tiny phone overflows lower-priority project actions into three-dot menu first', () => {
  // 210px container width overflows explorer first while keeping New & Copy outside
  const narrow = computeVisibleProjectActions({
    containerWidth: 210,
    hasWorkingDir: true,
    isPinned: false,
  });
  assert.equal(narrow.visible.includes('new'), true);
  assert.equal(narrow.visible.includes('copy'), true);
  assert.equal(narrow.overflow.includes('explorer'), true);

  // Without working_dir, explorer is omitted from both visible and overflow
  const noDir = computeVisibleProjectActions({
    containerWidth: 274,
    hasWorkingDir: false,
    isPinned: false,
  });
  assert.deepEqual(noDir.visible, ['copy', 'new']);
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
    containerWidth: 168,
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

test('applyLockedSlotOrder & reorderUnpinnedWithSlotLock keep moved items locked against MRU drift and unlock cleanly', () => {
  const natural = ['a', 'b', 'c', 'd', 'e'].map((id) => ({ id }));
  // Moving 'd' before 'b' locks 'd' at slot 1
  const move1 = reorderUnpinnedWithSlotLock(
    natural.map((x) => x.id),
    {},
    'd',
    'b',
    'before',
  );
  assert.equal(move1.moved, true);
  assert.deepEqual(move1.nextOrderIds, ['a', 'd', 'b', 'c', 'e']);
  assert.deepEqual(move1.nextLockedSlots, { d: 1 });

  // Even when 'e' surges to top in natural MRU order, 'd' stays locked at slot 1
  const naturalAfterActivity = ['e', 'a', 'b', 'c', 'd'].map((id) => ({ id }));
  const merged = applyLockedSlotOrder(naturalAfterActivity, (x) => x.id, move1.nextLockedSlots);
  assert.deepEqual(
    merged.map((x) => x.id),
    ['e', 'd', 'a', 'b', 'c'],
  );

  // No-op drop back to original spot does not lock
  const noop = reorderUnpinnedWithSlotLock(['a', 'b', 'c'], {}, 'b', 'a', 'after');
  assert.equal(noop.moved, false);
  assert.deepEqual(noop.nextLockedSlots, {});

  // Double-click unlock removes 'd' and snaps it right back to natural MRU slot
  const unlocked = { ...move1.nextLockedSlots };
  delete unlocked.d;
  const restored = applyLockedSlotOrder(naturalAfterActivity, (x) => x.id, unlocked);
  assert.deepEqual(
    restored.map((x) => x.id),
    ['e', 'a', 'b', 'c', 'd'],
  );
});

test('lockUnpinnedSlotInPlace locks item at its current visual slot without moving until activity shifts', () => {
  const inPlace = lockUnpinnedSlotInPlace(['a', 'b', 'c', 'd'], {}, 'c');
  assert.equal(inPlace.lockedNow, true);
  assert.deepEqual(inPlace.nextLockedSlots, { c: 2 });

  // Clicking an already-locked item is idempotent
  const repeat = lockUnpinnedSlotInPlace(['a', 'b', 'c', 'd'], inPlace.nextLockedSlots, 'c');
  assert.equal(repeat.lockedNow, false);

  // Locking preserves other scope entries and keeps 'c' anchored at slot 2 even when 'd' surges
  const merged = applyLockedSlotOrder(
    ['d', 'a', 'b', 'c'].map((id) => ({ id })),
    (x) => x.id,
    { ...inPlace.nextLockedSlots, otherProjectItem: 0 },
  );
  assert.deepEqual(
    merged.map((x) => x.id),
    ['d', 'a', 'c', 'b'],
  );
});

test('reorderPinnedTimestampMap reorders only within pinned zone and stays compatible with sortSessionsWithPins', () => {
  const pinnedMap = { p1: 3000, p2: 2000, p3: 1000 };
  const ordered = ['p1', 'p2', 'p3'];
  const { nextPinnedMap, moved } = reorderPinnedTimestampMap(ordered, pinnedMap, 'p3', 'p1', 'before', 5000);
  assert.equal(moved, true);
  const sessions = [
    { id: 'p1', updated_at: 10 },
    { id: 'p2', updated_at: 20 },
    { id: 'p3', updated_at: 5 },
    { id: 'u1', updated_at: 99999 },
  ];
  const sorted = sortSessionsWithPins(sessions, nextPinnedMap, new Set(['u1']));
  assert.deepEqual(
    sorted.map((s) => s.id),
    ['p3', 'p1', 'p2', 'u1'],
  );
});
