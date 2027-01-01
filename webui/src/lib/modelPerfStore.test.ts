import test from 'node:test';
import assert from 'node:assert/strict';
import {
  consumePreActivationModelPerfEvent,
  isModelPerfReplayFrame,
  ModelPerfStore,
  modelPerfStore,
} from './modelPerfStore.ts';

test('replayed model_request_started for the same request preserves streamed TTFT/TPS', () => {
  const store = new ModelPerfStore();
  const sessionId = 'model-perf-replay-same-request';
  store.handleEvent(sessionId, { type: 'model_request_started', request_id: 7 });
  store.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 7,
    message_id: 'm-7',
    ttft_ms: 27_800,
  });
  store.handleEvent(sessionId, {
    type: 'model_perf_update',
    request_id: 7,
    message_id: 'm-7',
    ttft_ms: 27_800,
    tps: 98,
  });
  store.handleEvent(sessionId, { type: 'model_request_started', request_id: 7 }, { replay: true });
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: 27_800, tps: 98, phase: 'streaming' });
  store.dispose();
});

test('model perf uses backend TTFT/TPS broadcasts and freezes the final value', () => {
  const sessionId = 'model-perf-store-test';
  modelPerfStore.handleEvent(sessionId, { type: 'model_request_started', request_id: 1 });
  assert.equal(modelPerfStore.getSnapshot(sessionId).phase, 'waiting');

  modelPerfStore.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 1,
    message_id: 'm-1',
    ttft_ms: 120,
  });
  modelPerfStore.handleEvent(sessionId, {
    type: 'model_perf_update',
    request_id: 1,
    message_id: 'm-1',
    ttft_ms: 120,
    tps: 96.5,
  });
  assert.equal(modelPerfStore.getSnapshot(sessionId).ttftMs, 120);
  assert.equal(modelPerfStore.getSnapshot(sessionId).tps, 96.5);

  modelPerfStore.handleEvent(sessionId, {
    type: 'tokens',
    prompt: 10,
    completion: 20,
    total: 30,
    ttft_ms: 120,
    output_tps: 92.5,
  });
  modelPerfStore.handleEvent(sessionId, { type: 'text', content: 'must not recompute TPS' });
  assert.equal(modelPerfStore.getSnapshot(sessionId).phase, 'done');
  assert.equal(modelPerfStore.getSnapshot(sessionId).tps, 92.5);
  modelPerfStore.dispose();
});

test('model perf hydrates persisted backend metrics without trusting client text', () => {
  const sessionId = 'model-perf-hydrate-test';
  modelPerfStore.hydrate(sessionId, { ttftMs: 840, tps: 100 });
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 840,
    tps: 100,
    phase: 'done',
  });
  modelPerfStore.dispose();
});

test('model perf pauses waiting TTFT during compaction and restarts on model_request_started', async () => {
  let fakeNow = 1000;
  const store = new ModelPerfStore(() => fakeNow);
  const sessionId = 'model-perf-compacting-test';

  store.handleEvent(sessionId, {
    type: 'user',
    content: 'compact before reply',
  } as Parameters<typeof store.handleEvent>[1]);
  assert.equal(store.getSnapshot(sessionId).phase, 'waiting');
  assert.equal(store.getSnapshot(sessionId).ttftMs, 0);

  store.setCompacting(sessionId, true);
  assert.equal(store.getSnapshot(sessionId).ttftMs, null);

  fakeNow = 73_000;
  await new Promise((resolve) => setTimeout(resolve, 130));
  assert.equal(store.getSnapshot(sessionId).ttftMs, null, 'compaction elapsed must not tick TTFT');

  store.setCompacting(sessionId, false);
  store.handleEvent(sessionId, { type: 'model_request_started', request_id: 9 });
  assert.equal(store.getSnapshot(sessionId).phase, 'waiting');
  assert.equal(store.getSnapshot(sessionId).ttftMs, 0);

  store.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 9,
    message_id: 'm-9',
    ttft_ms: 420,
  });
  assert.equal(store.getSnapshot(sessionId).ttftMs, 420);
  store.dispose();
});

test('model perf preserves TPS within tool rounds and clears TPS on a new user turn', () => {
  const sessionId = 'model-perf-turn-boundary-test';
  modelPerfStore.handleEvent(sessionId, {
    type: 'user',
    content: 'turn 1',
  } as Parameters<typeof modelPerfStore.handleEvent>[1]);
  modelPerfStore.handleEvent(sessionId, {
    type: 'model_perf_update',
    request_id: 1,
    message_id: 'm-1',
    ttft_ms: 150,
    tps: 124,
  });

  // 同一回合内工具轮切换：保留当前回合已测出的 TPS，不闪成 null
  modelPerfStore.handleEvent(sessionId, { type: 'model_request_started', request_id: 2 });
  assert.equal(modelPerfStore.getSnapshot(sessionId).phase, 'waiting');
  assert.equal(modelPerfStore.getSnapshot(sessionId).tps, 124);

  // 新一轮用户消息：清空上一轮遗留 TPS，避免不可测的短回复沿用旧值
  modelPerfStore.handleEvent(sessionId, {
    type: 'user',
    content: 'turn 2',
  } as Parameters<typeof modelPerfStore.handleEvent>[1]);
  assert.equal(modelPerfStore.getSnapshot(sessionId).phase, 'waiting');
  assert.equal(modelPerfStore.getSnapshot(sessionId).tps, null);

  modelPerfStore.handleEvent(sessionId, {
    type: 'tokens',
    prompt: 10,
    completion: 3,
    total: 13,
    ttft_ms: 90,
  });
  assert.equal(modelPerfStore.getSnapshot(sessionId).ttftMs, 90);
  assert.equal(modelPerfStore.getSnapshot(sessionId).tps, null);
  modelPerfStore.dispose();
});

test('model perf initializes TTFT at 0 while waiting, supports replay, and restores the last completed turn', () => {
  const sessionId = 'model-perf-waiting-fallback-test';
  modelPerfStore.handleEvent(sessionId, { type: 'model_request_started', request_id: 1 });
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 0,
    tps: null,
    phase: 'waiting',
  });

  // 首轮正常完成，建立 completed 基线。
  modelPerfStore.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 1,
    message_id: 'm-1',
    ttft_ms: 480,
  });
  modelPerfStore.handleEvent(sessionId, {
    type: 'tokens',
    prompt: 10,
    completion: 30,
    total: 40,
    ttft_ms: 480,
    output_tps: 118,
  });
  modelPerfStore.handleEvent(sessionId, {
    type: 'done',
    tokens: 40,
    tool_calls: 0,
    session_id: sessionId,
    stop_reason: 'stopped',
  });

  // 晚到的磁盘水合不得打断活跃等待；同回合第 2 轮在出字前中止时回退首轮 TTFT（不变成 --）
  modelPerfStore.handleEvent(
    sessionId,
    { type: 'model_request_started', request_id: 2 },
    { replay: true },
  );
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 0,
    tps: 118,
    phase: 'waiting',
  });
  modelPerfStore.hydrate(sessionId, { ttftMs: 120, tps: 50 });
  assert.equal(modelPerfStore.getSnapshot(sessionId).phase, 'waiting');
  assert.equal(modelPerfStore.getSnapshot(sessionId).tps, 118);

  modelPerfStore.handleEvent(sessionId, { type: 'stopped' });
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 480,
    tps: 118,
    phase: 'done',
  });

  // 下一全新提问未出字就取消：恢复上一次正常完成值，而不是显示 —。
  modelPerfStore.handleEvent(sessionId, {
    type: 'user',
    content: 'new turn aborted early',
  } as Parameters<typeof modelPerfStore.handleEvent>[1]);
  assert.equal(modelPerfStore.getSnapshot(sessionId).ttftMs, 0);
  modelPerfStore.handleEvent(sessionId, { type: 'stopped' });
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 480,
    tps: 118,
    phase: 'done',
  });

  // 本地取消发生在 abort 前，后续迟到的半成品帧不能重新启动计时或覆盖基线。
  modelPerfStore.beginTurn(sessionId);
  modelPerfStore.handleEvent(sessionId, { type: 'model_request_started', request_id: 3 });
  modelPerfStore.cancel(sessionId);
  modelPerfStore.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 3,
    message_id: 'm-3',
    ttft_ms: 9_999,
  });
  modelPerfStore.handleEvent(sessionId, {
    type: 'tokens',
    prompt: 10,
    completion: 30,
    total: 40,
    ttft_ms: 9_999,
    output_tps: 1,
  });
  modelPerfStore.handleEvent(sessionId, { type: 'done', tokens: 0, tool_calls: 0, session_id: sessionId, stop_reason: 'cancelled' });
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 480,
    tps: 118,
    phase: 'done',
  });
  modelPerfStore.dispose();
});

test('first-turn cancellation clears both metrics and stops the waiting ticker', async () => {
  let now = 0;
  const store = new ModelPerfStore(() => now);
  const sessionId = 'model-perf-first-cancel-test';
  store.beginTurn(sessionId);
  store.handleEvent(sessionId, { type: 'model_request_started', request_id: 1 });
  now = 1_000;
  await new Promise((resolve) => setTimeout(resolve, 120));
  assert.equal(store.getSnapshot(sessionId).ttftMs, 1_000);

  store.cancel(sessionId);
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: null, tps: null, phase: 'done' });
  now = 5_000;
  await new Promise((resolve) => setTimeout(resolve, 120));
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: null, tps: null, phase: 'done' });
  store.dispose();
});

test('cancellation after partial streaming restores completed metrics instead of freezing partial output', () => {
  const store = new ModelPerfStore();
  const sessionId = 'model-perf-partial-cancel-test';
  store.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 1,
    message_id: 'm-1',
    ttft_ms: 300,
  });
  store.handleEvent(sessionId, {
    type: 'model_perf_update',
    request_id: 1,
    message_id: 'm-1',
    ttft_ms: 300,
    tps: 80,
  });
  store.handleEvent(sessionId, {
    type: 'done',
    tokens: 10,
    tool_calls: 0,
    session_id: sessionId,
    stop_reason: 'stopped',
  });

  store.beginTurn(sessionId);
  store.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 2,
    message_id: 'm-2',
    ttft_ms: 900,
  });
  store.handleEvent(sessionId, {
    type: 'model_perf_update',
    request_id: 2,
    message_id: 'm-2',
    ttft_ms: 900,
    tps: 3,
  });
  store.cancel(sessionId);
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: 300, tps: 80, phase: 'done' });
  store.dispose();
});

test('a cancelled round cannot promote partial TTFT/TPS into the completed baseline', () => {
  const store = new ModelPerfStore();
  const sessionId = 'model-perf-cancel-baseline-test';
  store.beginTurn(sessionId);
  store.handleEvent(sessionId, {
    type: 'model_perf_update',
    request_id: 1,
    message_id: 'm-1',
    ttft_ms: 700,
    tps: 20,
  });
  store.handleEvent(sessionId, {
    type: 'tokens',
    prompt: 10,
    completion: 20,
    total: 30,
    ttft_ms: 700,
    output_tps: 18,
  });
  store.handleEvent(sessionId, {
    type: 'done',
    tokens: 30,
    tool_calls: 0,
    session_id: sessionId,
    stop_reason: 'cancelled',
  });
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: null, tps: null, phase: 'done' });

  store.beginTurn(sessionId);
  store.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 2,
    message_id: 'm-2',
    ttft_ms: 250,
  });
  store.cancel(sessionId);
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: null, tps: null, phase: 'done' });
  store.dispose();
});

test('beginTurn rollback stops the waiting ticker without touching an advanced turn', async () => {
  let now = 0;
  const store = new ModelPerfStore(() => now);
  const sessionId = 'model-perf-delivery-rollback-test';
  store.hydrate(sessionId, { ttftMs: 640, tps: 77 });
  const rollback = store.beginTurn(sessionId);
  now = 1_500;
  await new Promise((resolve) => setTimeout(resolve, 120));
  assert.equal(store.getSnapshot(sessionId).ttftMs, 1_500);

  rollback();
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: 640, tps: 77, phase: 'done' });
  now = 4_000;
  await new Promise((resolve) => setTimeout(resolve, 120));
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: 640, tps: 77, phase: 'done' });

  const advancedRollback = store.beginTurn(sessionId);
  store.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 9,
    message_id: 'm-9',
    ttft_ms: 220,
  });
  advancedRollback();
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: 220, tps: null, phase: 'streaming' });
  store.dispose();
});

test('all user cancellation terminal reasons restore the completed baseline', () => {
  const store = new ModelPerfStore();
  const sessionId = 'model-perf-cancel-reasons-test';
  store.handleEvent(sessionId, {
    type: 'model_perf_update',
    request_id: 1,
    message_id: 'm-1',
    ttft_ms: 450,
    tps: 66,
  });
  store.handleEvent(sessionId, {
    type: 'done',
    tokens: 10,
    tool_calls: 0,
    session_id: sessionId,
    stop_reason: 'stopped',
  });
  for (const stopReason of ['cancelled', 'manual_stop', 'interrupted_by_user']) {
    store.beginTurn(sessionId);
    store.handleEvent(sessionId, {
      type: 'model_perf_update',
      request_id: 2,
      message_id: 'm-2',
      ttft_ms: 900,
      tps: 3,
    });
    store.handleEvent(sessionId, {
      type: 'done',
      tokens: 20,
      tool_calls: 0,
      session_id: sessionId,
      stop_reason: stopReason,
    });
    assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: 450, tps: 66, phase: 'done' });
  }
  store.dispose();
});

test('empty authoritative hydration clears stale performance after a destructive rewind', () => {
  const store = new ModelPerfStore();
  const sessionId = 'model-perf-clear-test';
  store.hydrate(sessionId, { ttftMs: 500, tps: 90 });
  store.hydrate(sessionId, { ttftMs: null, tps: null });
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: null, tps: null, phase: 'done' });
  store.beginTurn(sessionId);
  store.cancel(sessionId);
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: null, tps: null, phase: 'done' });
  store.clear(sessionId);
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: null, tps: null, phase: 'idle' });
  store.dispose();
});

test('watch perf helpers preserve live frames without part_rev and consume pre-activation events', () => {
  const sessionId = 'model-perf-watch-preactivation-test';
  assert.equal(
    isModelPerfReplayFrame({ type: 'model_request_started', request_id: 1, seq: 9, replay: false }),
    false,
  );
  assert.equal(
    isModelPerfReplayFrame({ type: 'model_request_started', request_id: 1, seq: 9, replay: true }),
    true,
  );
  assert.equal(
    isModelPerfReplayFrame({ type: 'model_request_started', request_id: 1, seq: 9 }),
    true,
  );

  // 空闲 watch 在 user 被去重跳过后提前收到的 perf 事件必须驱动计时而不是丢弃
  assert.equal(
    consumePreActivationModelPerfEvent(sessionId, {
      type: 'model_request_started',
      request_id: 1,
      seq: 1,
      replay: false,
    }),
    'handled',
  );
  assert.equal(modelPerfStore.getSnapshot(sessionId).phase, 'waiting');
  assert.equal(modelPerfStore.getSnapshot(sessionId).ttftMs, 0);

  assert.equal(
    consumePreActivationModelPerfEvent(sessionId, {
      type: 'model_first_token',
      request_id: 1,
      message_id: 'm-1',
      ttft_ms: 620,
      seq: 2,
      replay: false,
    }),
    'handled',
  );
  assert.equal(
    consumePreActivationModelPerfEvent(sessionId, {
      type: 'model_perf_update',
      request_id: 1,
      message_id: 'm-1',
      ttft_ms: 620,
      tps: 125.5,
      seq: 3,
      replay: false,
    }),
    'handled',
  );
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 620,
    tps: 125.5,
    phase: 'streaming',
  });

  assert.equal(
    consumePreActivationModelPerfEvent(sessionId, {
      type: 'done',
      tokens: 10,
      tool_calls: [],
      session_id: sessionId,
    }),
    'skip',
  );
  assert.equal(modelPerfStore.getSnapshot(sessionId).phase, 'done');
  assert.equal(consumePreActivationModelPerfEvent(sessionId, { type: 'text', content: 'hi' }), null);
  modelPerfStore.dispose();
});

test('model perf refreshes TTFT from 0 on live steered events without losing TPS', () => {
  const sessionId = 'model-perf-steered-test';
  modelPerfStore.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 1,
    message_id: 'm-1',
    ttft_ms: 1400,
  });
  modelPerfStore.handleEvent(sessionId, {
    type: 'tokens',
    prompt: 10,
    completion: 30,
    total: 40,
    ttft_ms: 1400,
    output_tps: 112,
  });

  // 回放里的 steered 不得清掉已完成态
  modelPerfStore.handleEvent(
    sessionId,
    {
      type: 'steered',
      count: 1,
      inputs: [{ text: 'steer' }],
    } as Parameters<typeof modelPerfStore.handleEvent>[1],
    { replay: true },
  );
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 1400,
    tps: 112,
    phase: 'done',
  });

  // 实时 steered 到来时立即从 0 起算新一轮 TTFT 并保留 TPS，随后接收新的 model_first_token
  modelPerfStore.handleEvent(sessionId, {
    type: 'steered',
    count: 1,
    inputs: [{ text: 'steer' }],
  } as Parameters<typeof modelPerfStore.handleEvent>[1]);
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 0,
    tps: 112,
    phase: 'waiting',
  });

  modelPerfStore.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 2,
    message_id: 'm-2',
    ttft_ms: 350,
  });
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 350,
    tps: 112,
    phase: 'streaming',
  });
  modelPerfStore.dispose();
});

test('unlockCancelled clears prior cancellation lock for remote/replayed turn metrics', () => {
  const store = new ModelPerfStore();
  const sessionId = 'model-perf-unlock-cancelled-test';
  store.cancel(sessionId);

  // Blocked while locked from the cancelled turn.
  store.handleEvent(sessionId, { type: 'model_request_started', request_id: 2 });
  assert.deepEqual(store.getSnapshot(sessionId), { ttftMs: null, tps: null, phase: 'done' });

  // Remote or new authoritative turn unlocks cancelled gate so replayed metrics resume.
  store.unlockCancelled(sessionId);
  store.handleEvent(sessionId, { type: 'model_request_started', request_id: 2 });
  assert.equal(store.getSnapshot(sessionId).phase, 'waiting');
  store.handleEvent(sessionId, {
    type: 'model_first_token',
    request_id: 2,
    message_id: 'm-2',
    ttft_ms: 210,
  });
  store.handleEvent(sessionId, {
    type: 'model_perf_update',
    request_id: 2,
    message_id: 'm-2',
    ttft_ms: 210,
    tps: 95,
  });
  assert.deepEqual(store.getSnapshot(sessionId), {
    ttftMs: 210,
    tps: 95,
    phase: 'streaming',
  });
  store.dispose();
});

test('replay batch converges historical rounds to the latest request with a single notification', () => {
  const store = new ModelPerfStore(() => 0);
  const sessionId = 'model-perf-replay-batch-test';
  store.hydrate(sessionId, { ttftMs: 800, tps: 110 });
  const seen: Array<{ ttftMs: number | null; tps: number | null; phase: string }> = [];
  store.subscribe(sessionId, (snapshot) => seen.push({ ...snapshot }));
  seen.length = 0;
  store.applyReplay(sessionId, [
    { type: 'model_request_started', request_id: 31 },
    { type: 'model_first_token', request_id: 31, message_id: 'm-31', ttft_ms: 300 },
    { type: 'model_perf_update', request_id: 31, message_id: 'm-31', ttft_ms: 300, tps: 80 },
    { type: 'tokens', prompt: 100, completion: 10, total: 110, ttft_ms: 300, output_tps: 78 },
    { type: 'model_request_started', request_id: 32 },
    { type: 'model_first_token', request_id: 32, message_id: 'm-32', ttft_ms: 900 },
    { type: 'model_perf_update', request_id: 32, message_id: 'm-32', ttft_ms: 900, tps: 120 },
    { type: 'tokens', prompt: 200, completion: 20, total: 220, ttft_ms: 900, output_tps: 118 },
  ]);
  assert.equal(seen.length, 1, 'whole replay batch must settle in one notification');
  assert.deepEqual(store.getSnapshot(sessionId), {
    ttftMs: 900,
    tps: 118,
    phase: 'done',
  });
  store.dispose();
});

test('replay batch keeps persisted waiting elapsed for the same pending request', () => {
  const store = new ModelPerfStore(() => 5_000);
  const sessionId = 'model-perf-replay-waiting-test';
  store.handleEvent(sessionId, { type: 'model_request_started', request_id: 5 });
  const internal = (store as any).states.get(sessionId);
  const startedAt = Date.now() - 4_000;
  internal.waitingStartedAtEpoch = startedAt;
  internal.snapshot.ttftMs = 4_000;
  store.applyReplay(sessionId, [
    { type: 'model_request_started', request_id: 4 },
    { type: 'model_first_token', request_id: 4, message_id: 'm-4', ttft_ms: 120 },
    { type: 'tokens', prompt: 10, completion: 2, total: 12, ttft_ms: 120, output_tps: 50 },
    { type: 'model_request_started', request_id: 5 },
  ]);
  const snapshot = store.getSnapshot(sessionId);
  assert.equal(snapshot.phase, 'waiting');
  assert.ok((snapshot.ttftMs ?? 0) >= 4_000, `waiting elapsed must continue, got ${snapshot.ttftMs}`);
  assert.equal((store as any).states.get(sessionId).waitingStartedAtEpoch, startedAt);
  store.dispose();
});
