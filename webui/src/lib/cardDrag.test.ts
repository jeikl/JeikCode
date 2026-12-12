import assert from 'node:assert/strict';
import { test } from 'node:test';
import { clampCardDragOffset, isDragIgnoredTarget } from './cardDrag.ts';

const sampleRect = {
  left: 400,
  top: 200,
  right: 840,
  bottom: 520,
  width: 440,
  height: 320,
};

test('clampCardDragOffset preserves normal drag inside viewport', () => {
  const next = clampCardDragOffset({
    baseOffset: { x: 0, y: 0 },
    deltaX: 60,
    deltaY: -40,
    cardRect: sampleRect,
    viewportWidth: 1280,
    viewportHeight: 800,
  });
  assert.deepEqual(next, { x: 60, y: -40 });
});

test('clampCardDragOffset clamps on all four edges while keeping header reachable', () => {
  // Far top-left drag
  const topLeft = clampCardDragOffset({
    baseOffset: { x: 0, y: 0 },
    deltaX: -2000,
    deltaY: -2000,
    cardRect: sampleRect,
    viewportWidth: 1280,
    viewportHeight: 800,
  });
  // minLeft = 12 - (440 - 120) = -308 -> deltaX = -308 - 400 = -708
  assert.equal(topLeft.x, -708);
  // minTop = 12 -> deltaY = 12 - 200 = -188
  assert.equal(topLeft.y, -188);

  // Far bottom-right drag
  const bottomRight = clampCardDragOffset({
    baseOffset: { x: 0, y: 0 },
    deltaX: 2000,
    deltaY: 2000,
    cardRect: sampleRect,
    viewportWidth: 1280,
    viewportHeight: 800,
  });
  // maxLeft = 1280 - 12 - 120 = 1148 -> deltaX = 1148 - 400 = 748
  assert.equal(bottomRight.x, 748);
  // maxTop = 800 - 56 - 12 = 732 -> deltaY = 732 - 200 = 532
  assert.equal(bottomRight.y, 532);
});

test('clampCardDragOffset handles zero-delta and small viewports cleanly', () => {
  const noMove = clampCardDragOffset({
    baseOffset: { x: 25, y: -10 },
    deltaX: 0,
    deltaY: 0,
    cardRect: { left: 425, top: 190, right: 865, bottom: 510, width: 440, height: 320 },
    viewportWidth: 1280,
    viewportHeight: 800,
  });
  assert.deepEqual(noMove, { x: 25, y: -10 });

  const tinyViewport = clampCardDragOffset({
    baseOffset: { x: 0, y: 0 },
    deltaX: 0,
    deltaY: 500,
    cardRect: { left: 16, top: 40, right: 316, bottom: 240, width: 300, height: 200 },
    viewportWidth: 320,
    viewportHeight: 240,
  });
  // maxTop = 240 - 56 - 12 = 172 -> offset = 172 - 40 = 132
  assert.equal(tinyViewport.y, 132);
});

test('isDragIgnoredTarget rejects interactive children and allows plain header text', () => {
  const buttonTarget = { closest: (sel: string) => (sel.includes('button') ? {} : null) };
  const titleTarget = { closest: () => null };
  assert.equal(isDragIgnoredTarget(buttonTarget as unknown as EventTarget), true);
  assert.equal(isDragIgnoredTarget(titleTarget as unknown as EventTarget), false);
  assert.equal(isDragIgnoredTarget(null), false);
});
