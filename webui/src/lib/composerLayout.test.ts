import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  COMPOSER_MAX_HEIGHT,
  collapseComposerTextarea,
  doesDraftExceedSingleLine,
  estimateCompactSingleLineCapacity,
  resizeComposerTextarea,
  shouldMobileComposerBeCompact,
  withPinnedTimelineViewport,
} from './composerLayout.ts';

function makeScroller(clientHeight = 600, flex = '1 1 0%', height = '') {
  return { clientHeight, style: { flex, height } };
}

function makeTextarea(scrollHeight: number) {
  return { style: { height: '' }, scrollHeight };
}

test('composer measurement pins the timeline box and restores it afterwards', () => {
  const scroller = makeScroller(600, '1 1 0%', '');
  const textarea = makeTextarea(140);
  let seen: { flex: string; height: string } | null = null;
  Object.defineProperty(textarea, 'scrollHeight', {
    configurable: true,
    get() {
      seen = { flex: scroller.style.flex, height: scroller.style.height };
      return 140;
    },
  });

  resizeComposerTextarea(textarea, scroller);

  assert.deepEqual(seen, { flex: '0 0 auto', height: '600px' }, '测量时时间线必须被冻结在原高度');
  assert.equal(textarea.style.height, '140px');
  assert.equal(scroller.style.flex, '1 1 0%', 'flex 必须原样恢复');
  assert.equal(scroller.style.height, '', '内联高度必须原样恢复');
});

test('composer measurement caps at the maximum height', () => {
  const textarea = makeTextarea(999);
  resizeComposerTextarea(textarea, makeScroller());
  assert.equal(textarea.style.height, `${COMPOSER_MAX_HEIGHT}px`);

  resizeComposerTextarea(textarea, makeScroller(), 240);
  assert.equal(textarea.style.height, '240px');
});

test('composer measurement keeps a short draft at its intrinsic height', () => {
  const textarea = makeTextarea(22);
  resizeComposerTextarea(textarea, makeScroller());
  assert.equal(textarea.style.height, '22px');
});

test('no scroller box means no pin, but the textarea still resizes', () => {
  const textarea = makeTextarea(88);
  resizeComposerTextarea(textarea, makeScroller(0));
  assert.equal(textarea.style.height, '88px');

  const second = makeTextarea(44);
  resizeComposerTextarea(second, null);
  assert.equal(second.style.height, '44px');
});

test('collapsing a sent draft uses the same viewport pin', () => {
  const scroller = makeScroller(500);
  const textarea = makeTextarea(120);
  collapseComposerTextarea(textarea, scroller);
  assert.equal(textarea.style.height, 'auto');
  assert.equal(scroller.style.flex, '1 1 0%');
  assert.equal(scroller.style.height, '');
});

test('an exception during measurement still restores the timeline box', () => {
  const scroller = makeScroller(480);
  const textarea = makeTextarea(0);
  Object.defineProperty(textarea, 'scrollHeight', {
    configurable: true,
    get() {
      throw new Error('layout failed');
    },
  });
  assert.throws(() => resizeComposerTextarea(textarea, scroller), /layout failed/);
  assert.equal(scroller.style.flex, '1 1 0%');
  assert.equal(scroller.style.height, '');
});

test('withPinnedTimelineViewport returns the callback result and restores nested runs once', () => {
  const scroller = makeScroller(320, '0 1 auto', '40px');
  const result = withPinnedTimelineViewport(scroller, () => {
    assert.equal(scroller.style.flex, '0 0 auto');
    assert.equal(scroller.style.height, '320px');
    const inner = withPinnedTimelineViewport(scroller, () => 7);
    assert.equal(inner, 7);
    assert.equal(scroller.style.height, '320px', '嵌套时内层必须保持外层冻结值');
    return 'ok';
  });
  assert.equal(result, 'ok');
  assert.equal(scroller.style.flex, '0 1 auto');
  assert.equal(scroller.style.height, '40px');
});

test('estimateCompactSingleLineCapacity deducts ring and dual turn controls consistently', () => {
  assert.equal(
    estimateCompactSingleLineCapacity({ boxWidth: 0, hasContextRing: true, turnControlCount: 1 }),
    0,
  );
  const singleNoRing = estimateCompactSingleLineCapacity({
    boxWidth: 374,
    hasContextRing: false,
    turnControlCount: 1,
  });
  const singleWithRing = estimateCompactSingleLineCapacity({
    boxWidth: 374,
    hasContextRing: true,
    turnControlCount: 1,
  });
  const dualWithRing = estimateCompactSingleLineCapacity({
    boxWidth: 374,
    hasContextRing: true,
    turnControlCount: 2,
  });
  assert.equal(singleNoRing, 374 - (12 + 38 + 38 + 10));
  assert.equal(singleNoRing - singleWithRing, 36);
  assert.equal(singleWithRing - dualWithRing, 40);
});

test('doesDraftExceedSingleLine detects empty, newline, overflow, and short drafts', () => {
  assert.equal(doesDraftExceedSingleLine('', 100), false);
  assert.equal(doesDraftExceedSingleLine('a\nb', 500), true);
  assert.equal(doesDraftExceedSingleLine('a\rb', 500), true);
  assert.equal(doesDraftExceedSingleLine('hello', 0), true);
  assert.equal(doesDraftExceedSingleLine('hello', 100, (s) => s.length * 10), false);
  assert.equal(doesDraftExceedSingleLine('hello world', 100, (s) => s.length * 10), true);
});

test('shouldMobileComposerBeCompact follows live soft-keyboard state on touch devices and focus on desktop', () => {
  const baseTouch = {
    usesSoftKeyboard: true,
    softKeyboardOpen: false,
    composerFocused: false,
    draftExceedsSingleLine: false,
    hasAttachments: false,
    uploading: false,
    dragOver: false,
    hasAttachError: false,
    hasInlineMenuOpen: false,
  };

  // 手动收起软键盘未触发 blur 时仍应立即收缩
  assert.equal(shouldMobileComposerBeCompact({ ...baseTouch, composerFocused: true }), true);
  // 无软键盘且草稿未超过一行时保持收缩
  assert.equal(shouldMobileComposerBeCompact(baseTouch), true);
  // 软键盘弹起时展开
  assert.equal(shouldMobileComposerBeCompact({ ...baseTouch, softKeyboardOpen: true }), false);
  // 任一扩展条件（超一行、附件、上传、拖拽、报错、内联菜单含模式菜单）保持展开
  assert.equal(shouldMobileComposerBeCompact({ ...baseTouch, draftExceedsSingleLine: true }), false);
  assert.equal(shouldMobileComposerBeCompact({ ...baseTouch, hasAttachments: true }), false);
  assert.equal(shouldMobileComposerBeCompact({ ...baseTouch, uploading: true }), false);
  assert.equal(shouldMobileComposerBeCompact({ ...baseTouch, dragOver: true }), false);
  assert.equal(shouldMobileComposerBeCompact({ ...baseTouch, hasAttachError: true }), false);
  assert.equal(shouldMobileComposerBeCompact({ ...baseTouch, hasInlineMenuOpen: true }), false);

  // 窄屏桌面端（非触屏软键盘）继续沿用 composerFocused 判定
  const baseDesktop = { ...baseTouch, usesSoftKeyboard: false };
  assert.equal(shouldMobileComposerBeCompact(baseDesktop), true);
  assert.equal(shouldMobileComposerBeCompact({ ...baseDesktop, composerFocused: true }), false);
});
