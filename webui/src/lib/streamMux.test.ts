import assert from 'node:assert/strict';
import { afterEach, beforeEach, test } from 'node:test';
import {
  isMuxChatWatcherSubscribed,
  isMuxFallbackActive,
  muxSubscribeSessionView,
  muxSubscribeTaskLog,
  muxWatchChatSession,
  probeMuxOnWakeup,
  resetStreamMuxForTest,
  type SessionViewPushFrame,
  type TaskLogPushFrame,
} from './streamMux.ts';

class MockWebSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  static instances: MockWebSocket[] = [];

  readonly url: string;
  readonly sent: string[] = [];
  readyState = MockWebSocket.CONNECTING;
  closeCalls: Array<{ code?: number; reason?: string }> = [];
  onopen: (() => void) | null = null;
  onmessage: ((ev: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: (() => void) | null = null;

  constructor(url: string) {
    this.url = url;
    MockWebSocket.instances.push(this);
  }

  send(data: string) {
    if (this.readyState !== MockWebSocket.OPEN) {
      throw new Error('socket not open');
    }
    this.sent.push(data);
  }

  close(code?: number, reason?: string) {
    this.closeCalls.push({ code, reason });
    if (this.readyState === MockWebSocket.CLOSED) return;
    this.readyState = MockWebSocket.CLOSED;
    this.onclose?.();
  }

  openFromServer() {
    this.readyState = MockWebSocket.OPEN;
    this.onopen?.();
  }

  emitJson(payload: unknown) {
    this.onmessage?.({ data: JSON.stringify(payload) });
  }

  dropSilentlyToClosing() {
    this.readyState = MockWebSocket.CLOSING;
  }
}

const listeners = new Map<string, Set<() => void>>();

function addListener(ev: string, fn: () => void) {
  let set = listeners.get(ev);
  if (!set) {
    set = new Set();
    listeners.set(ev, set);
  }
  set.add(fn);
}

function removeListener(ev: string, fn: () => void) {
  listeners.get(ev)?.delete(fn);
}

const origGlobals = {
  window: (globalThis as Record<string, unknown>).window,
  document: (globalThis as Record<string, unknown>).document,
  location: (globalThis as Record<string, unknown>).location,
  WebSocket: (globalThis as Record<string, unknown>).WebSocket,
};

beforeEach(() => {
  MockWebSocket.instances = [];
  listeners.clear();
  const doc = {
    hidden: false,
    visibilityState: 'visible',
    addEventListener: addListener,
    removeEventListener: removeListener,
  };
  const win = {
    addEventListener: addListener,
    removeEventListener: removeListener,
    setTimeout: globalThis.setTimeout.bind(globalThis),
    clearTimeout: globalThis.clearTimeout.bind(globalThis),
    setInterval: globalThis.setInterval.bind(globalThis),
    clearInterval: globalThis.clearInterval.bind(globalThis),
  };
  (globalThis as Record<string, unknown>).window = win;
  (globalThis as Record<string, unknown>).document = doc;
  (globalThis as Record<string, unknown>).location = { protocol: 'http:', host: '127.0.0.1:4196' };
  (globalThis as Record<string, unknown>).WebSocket = MockWebSocket;
  resetStreamMuxForTest();
});

afterEach(() => {
  resetStreamMuxForTest();
  (globalThis as Record<string, unknown>).window = origGlobals.window;
  (globalThis as Record<string, unknown>).document = origGlobals.document;
  (globalThis as Record<string, unknown>).location = origGlobals.location;
  (globalThis as Record<string, unknown>).WebSocket = origGlobals.WebSocket;
});

test('lagged resync rejects watcher with watch_resync without synthesizing done', async () => {
  const seen: string[] = [];
  const p = muxWatchChatSession(
    () => '',
    'sess-resync',
    (ev) => {
      seen.push(ev.type);
    },
    undefined,
    { afterSeq: 10 },
  );

  const sock = MockWebSocket.instances[0]!;
  sock.openFromServer();
  assert.equal(isMuxChatWatcherSubscribed('sess-resync'), true);

  sock.emitJson({
    channel: 'chat',
    session_id: 'sess-resync',
    event: { type: 'text', content: 'delta', seq: 11 },
  });
  sock.emitJson({
    channel: 'chat',
    session_id: 'sess-resync',
    event: { type: 'resync', skipped: 9, seq: 0 },
  });
  sock.emitJson({
    channel: 'chat',
    session_id: 'sess-resync',
    ended: true,
    reason: 'lagged',
  });

  await assert.rejects(p, /watch_resync/);
  assert.deepEqual(seen, ['text']);
  assert.equal(isMuxChatWatcherSubscribed('sess-resync'), false);
});

test('probeMuxOnWakeup resets half-open socket when ping receives no pong', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval', 'Date'] });
  t.mock.timers.setTime(100_000);

  const p = muxWatchChatSession(() => '', 'sess-wakeup', () => {});
  const sock = MockWebSocket.instances[0]!;
  sock.openFromServer();
  sock.emitJson({ channel: 'global', event: { type: 'sync' } });
  assert.equal(isMuxChatWatcherSubscribed('sess-wakeup'), true);

  // 模拟短时间锁屏 6 秒（远小于 30s  idle 阈值）：发 wakeup ping
  t.mock.timers.tick(6_000);
  probeMuxOnWakeup();
  assert.equal(sock.sent.some((raw) => raw.includes('"op":"ping"')), true);

  // 超过 3.5s 未收到服务端 pong：强制撕掉半开 socket 并立刻拒掉挂载的 watcher 以便重连
  t.mock.timers.tick(3_600);
  await assert.rejects(p, /ws_wakeup_ping_timeout/);
  assert.equal(isMuxChatWatcherSubscribed('sess-wakeup'), false);
});

test('probeMuxOnWakeup keeps connection alive when server answers pong', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval', 'Date'] });
  t.mock.timers.setTime(200_000);

  const ac = new AbortController();
  const p = muxWatchChatSession(() => '', 'sess-pong', () => {}, ac.signal);
  const sock = MockWebSocket.instances[0]!;
  sock.openFromServer();
  sock.emitJson({ channel: 'global', event: { type: 'sync' } });

  t.mock.timers.tick(6_000);
  probeMuxOnWakeup();
  sock.emitJson({ channel: 'pong' });

  t.mock.timers.tick(5_000);
  assert.equal(isMuxChatWatcherSubscribed('sess-pong'), true);

  ac.abort();
  await assert.rejects(p, /chat watch aborted/);
});

test('probeMuxOnWakeup detects CLOSING socket synchronously', async () => {
  const p = muxWatchChatSession(() => '', 'sess-closing', () => {});
  const sock = MockWebSocket.instances[0]!;
  sock.openFromServer();
  sock.dropSilentlyToClosing();

  probeMuxOnWakeup();
  await assert.rejects(p, /ws_wakeup_closed/);
});

test('connecting stall timeout and repeated empty closes trigger SSE fallback cooldown', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval', 'Date'] });
  t.mock.timers.setTime(300_000);

  const p1 = muxWatchChatSession(() => '', 'sess-stall-1', () => {});
  assert.equal(MockWebSocket.instances.length, 1);
  // 连接卡死在 CONNECTING 超过 10s
  t.mock.timers.tick(10_100);
  await assert.rejects(p1, /ws_connect_timeout/);
  assert.equal(isMuxFallbackActive(), false);

  const p2 = muxWatchChatSession(() => '', 'sess-stall-2', () => {});
  t.mock.timers.tick(10_100);
  await assert.rejects(p2, /ws_connect_timeout/);
  assert.equal(isMuxFallbackActive(), true);

  // 重置后验证：握手成功但零消息即断流 3 次同样触发降级冷却
  resetStreamMuxForTest();
  assert.equal(isMuxFallbackActive(), false);
  for (let i = 0; i < 3; i += 1) {
    const attempt = muxWatchChatSession(() => '', `sess-empty-${i}`, () => {});
    const sock = MockWebSocket.instances[MockWebSocket.instances.length - 1]!;
    sock.openFromServer();
    sock.close();
    await assert.rejects(attempt, /ws_mux_closed/);
  }
  assert.equal(isMuxFallbackActive(), true);
});

test('muxSubscribeTaskLog isolates subscriptions by session and task and unsubscribes cleanly', () => {
  const framesA: TaskLogPushFrame[] = [];
  const framesB: TaskLogPushFrame[] = [];
  const drops: Array<string | undefined> = [];

  const unsubA = muxSubscribeTaskLog(() => '', {
    sessionId: 'sess-a',
    taskId: 'job_1',
    afterLine: 0,
    onFrame: (f) => framesA.push(f),
    onDrop: (err) => drops.push(err?.message),
  });
  const unsubB = muxSubscribeTaskLog(() => '', {
    sessionId: 'sess-b',
    taskId: 'job_1',
    afterLine: 5,
    onFrame: (f) => framesB.push(f),
    onDrop: (err) => drops.push(err?.message),
  });

  const sock = MockWebSocket.instances[0]!;
  sock.openFromServer();
  assert.equal(
    sock.sent.some((raw) => raw.includes('"op":"subscribe_task_log"') && raw.includes('"session_id":"sess-a"') && raw.includes('"task_id":"job_1"')),
    true,
  );
  assert.equal(
    sock.sent.some((raw) => raw.includes('"op":"subscribe_task_log"') && raw.includes('"session_id":"sess-b"') && raw.includes('"after_line":5')),
    true,
  );

  sock.emitJson({
    channel: 'task_log',
    session_id: 'sess-a',
    task_id: 'job_1',
    data: {
      lines: ['>>> '],
      next_after_line: 1,
      total_lines: 1,
      running: true,
      log_path: '',
      truncated: false,
      input_owner: 'user',
      owner_epoch: 1,
    },
  });
  assert.equal(framesA.length, 1);
  assert.equal(framesB.length, 0);

  unsubA();
  assert.equal(
    sock.sent.some((raw) => raw.includes('"op":"unsubscribe_task_log"') && raw.includes('"session_id":"sess-a"') && raw.includes('"task_id":"job_1"')),
    true,
  );

  sock.emitJson({
    channel: 'task_log',
    session_id: 'sess-b',
    task_id: 'job_1',
    ended: true,
  });
  assert.equal(framesB.length, 1);
  assert.deepEqual(drops, []);
  unsubB();
});

test('muxSubscribeSessionView routes snapshots/deltas per session, resubscribes on reconnect, and unsubscribes cleanly', () => {
  const framesA: Array<NonNullable<SessionViewPushFrame['frame']>> = [];
  const framesB: Array<NonNullable<SessionViewPushFrame['frame']>> = [];
  const dropsA: Array<string | undefined> = [];
  const dropsB: Array<string | undefined> = [];

  const unsubA = muxSubscribeSessionView(() => '', {
    sessionId: 'sess-view-a',
    onFrame: (f) => framesA.push(f),
    onDrop: (err) => dropsA.push(err?.message),
  });
  const unsubB = muxSubscribeSessionView(() => '', {
    sessionId: 'sess-view-b',
    onFrame: (f) => framesB.push(f),
    onDrop: (err) => dropsB.push(err?.message),
  });

  const sock = MockWebSocket.instances[0]!;
  sock.openFromServer();
  assert.equal(
    sock.sent.some((raw) => raw.includes('"op":"subscribe_session_view"') && raw.includes('"session_id":"sess-view-a"')),
    true,
  );
  assert.equal(
    sock.sent.some((raw) => raw.includes('"op":"subscribe_session_view"') && raw.includes('"session_id":"sess-view-b"')),
    true,
  );

  sock.emitJson({
    channel: 'session_view',
    session_id: 'sess-view-a',
    frame: { type: 'view_snapshot', session_id: 'sess-view-a', boot_id: 'b1' },
  });
  sock.emitJson({
    channel: 'session_view',
    session_id: 'sess-view-b',
    frame: { type: 'view_delta', session_id: 'sess-view-b', section: 'tasks' },
  });
  assert.equal(framesA.length, 1);
  assert.equal(framesA[0]?.type, 'view_snapshot');
  assert.equal(framesB.length, 1);
  assert.equal(framesB[0]?.type, 'view_delta');

  unsubA();
  assert.equal(
    sock.sent.some((raw) => raw.includes('"op":"unsubscribe_session_view"') && raw.includes('"session_id":"sess-view-a"')),
    true,
  );

  sock.emitJson({
    channel: 'session_view',
    session_id: 'sess-view-a',
    frame: { type: 'view_delta', session_id: 'sess-view-a', section: 'tasks' },
  });
  assert.equal(framesA.length, 1);

  sock.close();
  assert.deepEqual(dropsA, []);
  assert.deepEqual(dropsB, ['ws_mux_closed']);

  // 重连后新建订阅应重新在新的 socket 上发送 subscribe_session_view
  const unsubC = muxSubscribeSessionView(() => '', {
    sessionId: 'sess-view-c',
    onFrame: () => {},
    onDrop: () => {},
  });
  const sock2 = MockWebSocket.instances[1]!;
  sock2.openFromServer();
  assert.equal(
    sock2.sent.some((raw) => raw.includes('"op":"subscribe_session_view"') && raw.includes('"session_id":"sess-view-c"')),
    true,
  );
  unsubC();
  unsubB();
});
