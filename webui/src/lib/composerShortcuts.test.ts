import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  resolveComposerEnterAction,
  resolveQueuedCardArrowAction,
  nextActionIndex,
  fallbackActionKey,
  isComposerTypedKey,
  resolveComposerEscapeAction,
  canEscapeRestoreLastTurn,
  tailQueuedCard,
  ESC_STOP_CONFIRM_WINDOW_MS,
  hasModelOutputSinceLastUser,
  isEscapeStopArmed,
  lastUserMessageIsSteer,
} from './composerShortcuts.ts';

const enter = (extras: Record<string, unknown> = {}) =>
  resolveComposerEnterAction({ key: 'Enter', ...extras } as never);

test('plain Enter still sends on desktop', () => {
  assert.equal(enter(), 'send');
  assert.equal(enter({ shiftKey: false, ctrlKey: false, metaKey: false }), 'send');
});

test('Shift+Enter stays a real newline', () => {
  assert.equal(enter({ shiftKey: true }), 'newline');
});

test('Enter on a touch keyboard stays a real newline', () => {
  assert.equal(enter({ mobile: true }), 'newline');
});

test('Ctrl+Enter / Cmd+Enter queue a steer card', () => {
  assert.equal(enter({ ctrlKey: true }), 'steer-card');
  assert.equal(enter({ metaKey: true }), 'steer-card');
  // A modifier is a deliberate act, so it also works on touch keyboards.
  assert.equal(enter({ ctrlKey: true, mobile: true }), 'steer-card');
});

test('IME composition and already-handled keys are ignored', () => {
  assert.equal(enter({ isComposing: true }), 'ignore');
  assert.equal(enter({ keyCode: 229 }), 'ignore');
  assert.equal(enter({ defaultPrevented: true }), 'ignore');
  assert.equal(resolveComposerEnterAction({ key: 'a' } as never), 'ignore');
});

test('arrow keys drive the card action group', () => {
  assert.equal(resolveQueuedCardArrowAction({ key: 'ArrowLeft' }), 'prev');
  assert.equal(resolveQueuedCardArrowAction({ key: 'ArrowRight' }), 'next');
  assert.equal(resolveQueuedCardArrowAction({ key: 'Home' }), 'first');
  assert.equal(resolveQueuedCardArrowAction({ key: 'End' }), 'last');
  assert.equal(resolveQueuedCardArrowAction({ key: 'Enter' }), 'none');
  assert.equal(resolveQueuedCardArrowAction({ key: 'ArrowLeft', ctrlKey: true }), 'none');
  assert.equal(resolveQueuedCardArrowAction({ key: 'ArrowRight', metaKey: true }), 'none');
  assert.equal(resolveQueuedCardArrowAction({ key: 'ArrowRight', defaultPrevented: true }), 'none');
});

test('focus movement wraps around the enabled actions', () => {
  const enabled = ['steer', 'sendNow', 'cancel'];
  assert.equal(nextActionIndex('steer', enabled, 'next'), 'sendNow');
  assert.equal(nextActionIndex('sendNow', enabled, 'next'), 'cancel');
  assert.equal(nextActionIndex('cancel', enabled, 'next'), 'steer');
  assert.equal(nextActionIndex('steer', enabled, 'prev'), 'cancel');
  assert.equal(nextActionIndex('steer', enabled, 'first'), 'steer');
  assert.equal(nextActionIndex('steer', enabled, 'last'), 'cancel');
  assert.equal(nextActionIndex(null, enabled, 'next'), 'steer');
  assert.equal(nextActionIndex('steer', [], 'next'), null);
});

test('a vanished action hands the focus to the next one in canonical order', () => {
  const order = ['steer', 'sendNow', 'cancel'];
  assert.equal(fallbackActionKey('steer', ['sendNow', 'cancel'], order), 'sendNow');
  assert.equal(fallbackActionKey('sendNow', ['cancel'], order), 'cancel');
  assert.equal(fallbackActionKey('cancel', ['steer', 'sendNow'], order), 'sendNow');
  assert.equal(fallbackActionKey(null, ['steer', 'sendNow'], order), 'steer');
  assert.equal(fallbackActionKey('steer', [], order), null);
});

test('typing on a focused card button belongs to the composer', () => {
  assert.equal(isComposerTypedKey({ key: 'a' }), true);
  assert.equal(isComposerTypedKey({ key: '7' }), true);
  assert.equal(isComposerTypedKey({ key: '中' }), true);
  assert.equal(isComposerTypedKey({ key: ' ' }), false);
  assert.equal(isComposerTypedKey({ key: 'Enter' }), false);
  assert.equal(isComposerTypedKey({ key: 'a', ctrlKey: true }), false);
  assert.equal(isComposerTypedKey({ key: 'a', metaKey: true }), false);
});

test('Esc cancels the tail pending card', () => {
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 1 }), 'cancel-card');
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 3 }), 'cancel-card');
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 0 }), 'none');
  // A popup that already consumed Esc wins.
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 2, defaultPrevented: true }), 'none');
});

test('Esc in pure playing state stops and restores message', () => {
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 0, busy: true }), 'stop-and-restore');
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 1, busy: true }), 'cancel-card');
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 0, busy: false }), 'none');
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 0, busy: true, defaultPrevented: true }), 'none');
});

test('ESC undo preference disables both card cancel and stop/restore', () => {
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 1, undoEnabled: false }), 'none');
  assert.equal(
    resolveComposerEscapeAction({ pendingCardCount: 0, busy: true, undoEnabled: false }),
    'none',
  );
  // Default / explicit true keeps the historical behavior.
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 1 }), 'cancel-card');
  assert.equal(resolveComposerEscapeAction({ pendingCardCount: 1, undoEnabled: true }), 'cancel-card');
});

test('Esc 在 busy + 无 steer 卡 + 已有模型输出时改为双击停止', () => {
  const base = {
    pendingCardCount: 0,
    busy: true,
    steerCardPresent: false,
    modelOutputSinceLastUser: true,
    now: 10_000,
  };
  // 首按只武装提示，绝不停止/回退
  assert.equal(resolveComposerEscapeAction(base), 'arm-stop');
  // 窗口内第二下才返回 stop（等价点击红色停止按钮）
  assert.equal(resolveComposerEscapeAction({ ...base, armedAt: 9_000 }), 'stop');
  assert.equal(
    resolveComposerEscapeAction({ ...base, armedAt: 10_000 - ESC_STOP_CONFIRM_WINDOW_MS }),
    'stop',
  );
  // 超时后重新武装
  assert.equal(
    resolveComposerEscapeAction({ ...base, armedAt: 10_000 - ESC_STOP_CONFIRM_WINDOW_MS - 1 }),
    'arm-stop',
  );
  // 本轮已有 steer 卡 → 仍走回退语义
  assert.equal(
    resolveComposerEscapeAction({ ...base, steerCardPresent: true, armedAt: 9_000 }),
    'stop-and-restore',
  );
  // 尚无可判定输出 → 仍走回退语义
  assert.equal(
    resolveComposerEscapeAction({ ...base, modelOutputSinceLastUser: false, armedAt: 9_000 }),
    'stop-and-restore',
  );
  // 待发卡片始终优先取消
  assert.equal(resolveComposerEscapeAction({ ...base, pendingCardCount: 1 }), 'cancel-card');
  // 设置关闭 / 非 busy 时不响应
  assert.equal(resolveComposerEscapeAction({ ...base, undoEnabled: false }), 'none');
  assert.equal(resolveComposerEscapeAction({ ...base, busy: false }), 'none');
});

test('isEscapeStopArmed 只在窗口内有效', () => {
  assert.equal(isEscapeStopArmed(null, 1000), false);
  assert.equal(isEscapeStopArmed(undefined, 1000), false);
  assert.equal(isEscapeStopArmed(1000, 1000), true);
  assert.equal(isEscapeStopArmed(1000, 1000 + ESC_STOP_CONFIRM_WINDOW_MS), true);
  assert.equal(isEscapeStopArmed(1000, 1000 + ESC_STOP_CONFIRM_WINDOW_MS + 1), false);
  assert.equal(isEscapeStopArmed(1000, 999), false);
});

test('hasModelOutputSinceLastUser 统计思考 / 正文 / 工具，忽略上一轮与空白', () => {
  assert.equal(hasModelOutputSinceLastUser([]), false);
  assert.equal(hasModelOutputSinceLastUser([{ role: 'user' }]), false);
  assert.equal(
    hasModelOutputSinceLastUser([
      { role: 'user' },
      { role: 'assistant', parts: [{ kind: 'reasoning', text: '  \n ' }, { kind: 'text', text: '' }] },
    ]),
    false,
  );
  assert.equal(
    hasModelOutputSinceLastUser([
      { role: 'user' },
      { role: 'assistant', parts: [{ kind: 'reasoning', text: 'thinking' }] },
    ]),
    true,
  );
  assert.equal(
    hasModelOutputSinceLastUser([
      { role: 'user' },
      { role: 'assistant', parts: [{ kind: 'text', text: 'answer' }] },
    ]),
    true,
  );
  assert.equal(
    hasModelOutputSinceLastUser([
      { role: 'user' },
      { role: 'assistant', parts: [{ kind: 'tool', tool: {} }] },
    ]),
    true,
  );
  // 上一轮有输出、本轮提问后尚无输出：不能算作本轮已输出
  assert.equal(
    hasModelOutputSinceLastUser([
      { role: 'user' },
      { role: 'assistant', parts: [{ kind: 'text', text: 'previous answer' }] },
      { role: 'user' },
      { role: 'assistant', parts: [] },
    ]),
    false,
  );
});

test('lastUserMessageIsSteer 识别本轮最后一条用户消息是否为转向卡', () => {
  assert.equal(lastUserMessageIsSteer([]), false);
  assert.equal(lastUserMessageIsSteer([{ role: 'user' }]), false);
  assert.equal(lastUserMessageIsSteer([{ role: 'user', isSteer: true }]), true);
  assert.equal(
    lastUserMessageIsSteer([
      { role: 'user' },
      { role: 'assistant' },
      { role: 'user', isSteer: true },
      { role: 'assistant' },
    ]),
    true,
  );
  assert.equal(
    lastUserMessageIsSteer([
      { role: 'user', isSteer: true },
      { role: 'assistant' },
      { role: 'user' },
    ]),
    false,
  );
});

test('the tail card is the most recently queued one', () => {
  const cards = [{ id: 1 }, { id: 2 }, { id: 3 }];
  assert.deepEqual(tailQueuedCard(cards), { id: 3 });
  assert.equal(tailQueuedCard([]), null);
});

test('canEscapeRestoreLastTurn 拒绝撤回已完成轮次或服务端已空闲的对话 (#116/#89)', () => {
  // 已完成的轮次（带 elapsedMs 耗时徽标）绝不允许被 Esc 抹掉
  assert.equal(
    canEscapeRestoreLastTurn([
      { role: 'user' },
      { role: 'assistant', elapsedMs: 4200 },
    ]),
    false,
  );
  // 服务端权威已空闲时，即使最后一行尚未打耗时戳也绝不撤回
  assert.equal(
    canEscapeRestoreLastTurn([{ role: 'user' }, { role: 'assistant' }], {
      serverRunning: false,
    }),
    false,
  );
  // 正在运行中且未完成（无 elapsedMs）的轮次允许正常 Esc 撤回
  assert.equal(
    canEscapeRestoreLastTurn([{ role: 'user' }, { role: 'assistant' }], {
      serverRunning: true,
    }),
    true,
  );
  assert.equal(
    canEscapeRestoreLastTurn([{ role: 'user' }], { serverRunning: true }),
    true,
  );
});
