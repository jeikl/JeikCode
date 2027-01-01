import test from 'node:test';
import assert from 'node:assert/strict';
import {
  installViewportSync,
  isSoftKeyboardOpen,
  resolveViewportLayout,
  shouldResetViewportScroll,
  subscribeSoftKeyboardOpen,
} from './viewport.ts';

test('可视区被键盘平移过时必须归零（顶部被裁 / 底部黑边）', () => {
  assert.equal(
    shouldResetViewportScroll({ offsetTop: 42, height: 780, fullHeight: 780 }),
    true,
  );
});

test('键盘压缩期间不平移就不打断输入', () => {
  assert.equal(
    shouldResetViewportScroll({ offsetTop: 0, height: 430, fullHeight: 780 }),
    false,
  );
});

test('键盘收起回到满高时顺手归零残留的布局滚动', () => {
  assert.equal(
    shouldResetViewportScroll({ offsetTop: 0, height: 780, fullHeight: 780 }),
    true,
  );
  // 允许 1px 的取整误差。
  assert.equal(
    shouldResetViewportScroll({ offsetTop: 0, height: 779, fullHeight: 780 }),
    true,
  );
});

test('尚未学习到满高时不做满高判断', () => {
  assert.equal(
    shouldResetViewportScroll({ offsetTop: 0, height: 780, fullHeight: 0 }),
    false,
  );
});

test('resizes-content 已缩小布局视口时以 innerHeight 为准，忽略可视视口的二次扣减', () => {
  // Chrome 安卓底部地址栏 + 键盘：innerHeight 已经缩到 433，但
  // visualViewport.height 又被多减了一次底部工具栏，只剩 350。
  const layout = resolveViewportLayout({
    layoutHeight: 433,
    visualHeight: 350,
    visualOffsetTop: 0,
    visualScale: 1,
    fullLayoutHeight: 873,
    fullVisualHeight: 873,
  });
  assert.deepEqual(layout, {
    height: 433,
    offsetTop: 0,
    keyboardOpen: true,
    layoutResized: true,
  });
});

test('resizes-visual 布局视口未变时使用可视视口高度', () => {
  const layout = resolveViewportLayout({
    layoutHeight: 873,
    visualHeight: 433,
    visualOffsetTop: 0,
    visualScale: 1,
    fullLayoutHeight: 873,
    fullVisualHeight: 873,
  });
  assert.deepEqual(layout, {
    height: 433,
    offsetTop: 0,
    keyboardOpen: true,
    layoutResized: false,
  });
});

test('可视区被浏览器向下平移时，把平移量还原成 #app 的顶部位移', () => {
  const layout = resolveViewportLayout({
    layoutHeight: 873,
    visualHeight: 433,
    visualOffsetTop: 120,
    visualScale: 1,
    fullLayoutHeight: 873,
    fullVisualHeight: 873,
  });
  assert.equal(layout.height, 433);
  assert.equal(layout.offsetTop, 120);
  assert.equal(layout.keyboardOpen, true);
  assert.equal(layout.layoutResized, false);
});

test('地址栏伸缩（小于键盘阈值）只跟随布局高度，不标记键盘', () => {
  const layout = resolveViewportLayout({
    layoutHeight: 817,
    visualHeight: 817,
    visualOffsetTop: 0,
    visualScale: 1,
    fullLayoutHeight: 873,
    fullVisualHeight: 873,
  });
  assert.deepEqual(layout, {
    height: 817,
    offsetTop: 0,
    keyboardOpen: false,
    layoutResized: true,
  });
});

test('双指缩放不按键盘收缩，保持整窗布局', () => {
  const layout = resolveViewportLayout({
    layoutHeight: 873,
    visualHeight: 360,
    visualOffsetTop: 40,
    visualScale: 2,
    fullLayoutHeight: 873,
    fullVisualHeight: 873,
  });
  assert.deepEqual(layout, {
    height: 873,
    offsetTop: 0,
    keyboardOpen: false,
    layoutResized: false,
  });
});

test('键盘收起后恢复满高且不标记键盘', () => {
  const layout = resolveViewportLayout({
    layoutHeight: 873,
    visualHeight: 873,
    visualOffsetTop: 0,
    visualScale: 1,
    fullLayoutHeight: 873,
    fullVisualHeight: 873,
  });
  assert.deepEqual(layout, {
    height: 873,
    offsetTop: 0,
    keyboardOpen: false,
    layoutResized: false,
  });
});

test('移动端上下双工具栏收缩（小于 120px 阈值）不误判为软键盘弹起', () => {
  const layout = resolveViewportLayout({
    layoutHeight: 765,
    visualHeight: 765,
    visualOffsetTop: 0,
    visualScale: 1,
    fullLayoutHeight: 873,
    fullVisualHeight: 873,
  });
  assert.deepEqual(layout, {
    height: 765,
    offsetTop: 0,
    keyboardOpen: false,
    layoutResized: true,
  });
});

test('installViewportSync 实时广播软键盘开合并在卸载时归零', () => {
  const origWindow = (globalThis as Record<string, unknown>).window;
  const origDocument = (globalThis as Record<string, unknown>).document;

  const winListeners = new Map<string, Set<() => void>>();
  const docListeners = new Map<string, Set<() => void>>();
  const vvListeners = new Map<string, Set<() => void>>();
  const attrs = new Set<string>();
  const styles = new Map<string, string>();
  const rafQueue: Array<() => void> = [];
  let nextRafId = 1;

  const add = (map: Map<string, Set<() => void>>, type: string, fn: () => void) => {
    let set = map.get(type);
    if (!set) {
      set = new Set();
      map.set(type, set);
    }
    set.add(fn);
  };
  const remove = (map: Map<string, Set<() => void>>, type: string, fn: () => void) => {
    map.get(type)?.delete(fn);
  };
  const emit = (map: Map<string, Set<() => void>>, type: string) => {
    for (const fn of [...(map.get(type) ?? [])]) fn();
  };
  const flushRaf = () => {
    while (rafQueue.length > 0) {
      const fn = rafQueue.shift()!;
      fn();
    }
  };

  const mockViewport = {
    height: 873,
    offsetTop: 0,
    scale: 1,
    addEventListener: (type: string, fn: () => void) => add(vvListeners, type, fn),
    removeEventListener: (type: string, fn: () => void) => remove(vvListeners, type, fn),
  };

  const mockWindow = {
    innerWidth: 390,
    innerHeight: 873,
    scrollX: 0,
    scrollY: 0,
    visualViewport: mockViewport,
    scrollTo: () => {},
    requestAnimationFrame: (fn: () => void) => {
      rafQueue.push(fn);
      return nextRafId++;
    },
    cancelAnimationFrame: () => {
      rafQueue.length = 0;
    },
    addEventListener: (type: string, fn: () => void) => add(winListeners, type, fn),
    removeEventListener: (type: string, fn: () => void) => remove(winListeners, type, fn),
  };

  const mockRoot = {
    scrollTop: 0,
    style: {
      setProperty: (k: string, v: string) => {
        styles.set(k, v);
      },
    },
    toggleAttribute: (name: string, force?: boolean) => {
      const shouldSet = force ?? !attrs.has(name);
      if (shouldSet) attrs.add(name);
      else attrs.delete(name);
      return shouldSet;
    },
    hasAttribute: (name: string) => attrs.has(name),
    removeAttribute: (name: string) => {
      attrs.delete(name);
    },
  };

  const mockDocument = {
    documentElement: mockRoot,
    body: { scrollTop: 0 },
    addEventListener: (type: string, fn: () => void) => add(docListeners, type, fn),
    removeEventListener: (type: string, fn: () => void) => remove(docListeners, type, fn),
  };

  (globalThis as Record<string, unknown>).window = mockWindow;
  (globalThis as Record<string, unknown>).document = mockDocument;

  const seen: boolean[] = [];
  let unsubscribe = () => {};
  let dispose = () => {};
  try {
    unsubscribe = subscribeSoftKeyboardOpen((open) => seen.push(open));
    dispose = installViewportSync();
    assert.equal(isSoftKeyboardOpen(), false);
    assert.equal(attrs.has('data-keyboard-open'), false);

    // 模拟软键盘弹起
    mockWindow.innerHeight = 480;
    mockViewport.height = 480;
    emit(vvListeners, 'resize');
    flushRaf();
    assert.equal(isSoftKeyboardOpen(), true);
    assert.equal(attrs.has('data-keyboard-open'), true);

    // 模拟用户手动收起软键盘（无 blur 事件）
    mockWindow.innerHeight = 873;
    mockViewport.height = 873;
    emit(vvListeners, 'resize');
    flushRaf();
    assert.equal(isSoftKeyboardOpen(), false);
    assert.equal(attrs.has('data-keyboard-open'), false);
    assert.deepEqual(seen, [true, false]);

    // 再次弹起后卸载，必须清掉状态和属性
    mockWindow.innerHeight = 480;
    mockViewport.height = 480;
    emit(winListeners, 'resize');
    flushRaf();
    assert.equal(isSoftKeyboardOpen(), true);

    dispose();
    assert.equal(isSoftKeyboardOpen(), false);
    assert.equal(attrs.has('data-keyboard-open'), false);
    assert.deepEqual(seen, [true, false, true, false]);
  } finally {
    unsubscribe();
    (globalThis as Record<string, unknown>).window = origWindow;
    (globalThis as Record<string, unknown>).document = origDocument;
  }
});
