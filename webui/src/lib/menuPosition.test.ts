import test from 'node:test';
import assert from 'node:assert/strict';

import {
  anchoredDropdownCoords,
  anchoredMenuCoords,
  clampMenuPoint,
  menuPointFromEvent,
} from './menuPosition.ts';

test('菜单正常落在光标右下角', () => {
  assert.deepEqual(clampMenuPoint(120, 80, 200, 150, 1200, 800), { left: 120, top: 80 });
});

test('右侧放不下时翻到光标左侧，且始终保留 10px 边距', () => {
  assert.deepEqual(clampMenuPoint(1150, 80, 200, 150, 1200, 800), { left: 950, top: 80 });
});

test('下方放不下时翻到光标上方', () => {
  assert.deepEqual(clampMenuPoint(100, 760, 200, 150, 1200, 800), { left: 100, top: 610 });
});

test('极限位置不会越过左/上边距', () => {
  assert.deepEqual(clampMenuPoint(2, 3, 1200, 900, 800, 600), { left: 10, top: 10 });
});

test('菜单坐标按页面缩放归一化', () => {
  assert.deepEqual(
    menuPointFromEvent(600, 400, 180, 160, {
      zoom: 1.5,
      viewportWidth: 1200,
      viewportHeight: 800,
    }),
    { left: 400, top: 267 },
  );
});

test('缩放后靠近右下角时仍按缩放后的视口翻转', () => {
  assert.deepEqual(
    menuPointFromEvent(1150, 700, 180, 160, {
      zoom: 1.5,
      viewportWidth: 1200,
      viewportHeight: 800,
    }),
    { left: 587, top: 307 },
  );
});

test('锚定下拉菜单默认向右展开，避免窄侧栏贴左时被左边缘裁切', () => {
  assert.deepEqual(
    anchoredMenuCoords(
      { left: 135, right: 155, top: 90, bottom: 112 },
      180,
      96,
      { zoom: 1, viewportWidth: 1280, viewportHeight: 800 },
    ),
    { left: 135, top: 116 },
  );
  // 贴近窗口最左时也能保持最小边距向右完整弹出
  assert.deepEqual(
    anchoredMenuCoords(
      { left: 2, right: 22, top: 90, bottom: 112 },
      180,
      96,
      { zoom: 1, viewportWidth: 1280, viewportHeight: 800 },
    ),
    { left: 8, top: 116 },
  );
});

test('窄屏手机右侧按钮弹出时自动向左回夹不超出右视口', () => {
  assert.deepEqual(
    anchoredMenuCoords(
      { left: 250, right: 270, top: 120, bottom: 142 },
      180,
      96,
      { zoom: 1, viewportWidth: 320, viewportHeight: 640 },
    ),
    { left: 132, top: 146 },
  );
});

test('下方空间不足时自动向上翻折在按钮上方', () => {
  assert.deepEqual(
    anchoredMenuCoords(
      { left: 140, right: 160, top: 560, bottom: 582 },
      180,
      150,
      { zoom: 1, viewportWidth: 1280, viewportHeight: 640 },
    ),
    { left: 140, bottom: 84 },
  );
});

test('下拉菜单正常贴在触发器下方且不小于最小宽度', () => {
  assert.deepEqual(
    anchoredDropdownCoords(
      { left: 420, right: 462, top: 200, bottom: 222 },
      {
        menuHeight: 186,
        minWidth: 156,
        zoom: 1,
        viewportWidth: 1280,
        viewportHeight: 800,
      },
    ),
    { left: 420, top: 226, width: 156 },
  );
});

test('下拉菜单坐标按页面缩放归一化，避免 fixed 定位二次放大漂移', () => {
  assert.deepEqual(
    anchoredDropdownCoords(
      { left: 500, right: 560, top: 250, bottom: 290 },
      {
        menuHeight: 186,
        minWidth: 156,
        zoom: 1.25,
        viewportWidth: 1600,
        viewportHeight: 1000,
      },
    ),
    { left: 400, top: 236, width: 156 },
  );
});

test('触发按钮宽度大于最小宽度时按缩放后的宽度跟随', () => {
  assert.deepEqual(
    anchoredDropdownCoords(
      { left: 100, right: 350, top: 100, bottom: 150 },
      {
        menuHeight: 186,
        minWidth: 156,
        zoom: 1.25,
        viewportWidth: 1600,
        viewportHeight: 1000,
      },
    ),
    { left: 80, top: 124, width: 200 },
  );
});

test('visualViewport 被键盘上推时按可见视口向上翻折', () => {
  assert.deepEqual(
    anchoredDropdownCoords(
      { left: 200, right: 260, top: 340, bottom: 362 },
      {
        menuHeight: 186,
        minWidth: 156,
        zoom: 1,
        viewportLeft: 0,
        viewportTop: 100,
        viewportWidth: 400,
        viewportHeight: 300,
      },
    ),
    { left: 200, top: 150, width: 156 },
  );
});

test('窄屏右侧按钮弹出时回夹到可见视口内', () => {
  assert.deepEqual(
    anchoredDropdownCoords(
      { left: 250, right: 290, top: 120, bottom: 142 },
      {
        menuHeight: 186,
        minWidth: 156,
        zoom: 1,
        viewportWidth: 320,
        viewportHeight: 640,
      },
    ),
    { left: 156, top: 146, width: 156 },
  );
});
