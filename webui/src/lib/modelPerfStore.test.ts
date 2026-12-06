import test from 'node:test';
import assert from 'node:assert/strict';
import {
  consumePreActivationModelPerfEvent,
  isModelPerfReplayFrame,
  modelPerfStore,
} from './modelPerfStore.ts';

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

test('model perf initializes TTFT at 0 while waiting, supports replay, and restores round TTFT if aborted early', () => {
  const sessionId = 'model-perf-waiting-fallback-test';
  modelPerfStore.handleEvent(sessionId, { type: 'model_request_started', request_id: 1 });
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: 0,
    tps: null,
    phase: 'waiting',
  });

  // 首轮完成，确认 TTFT 与 TPS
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

  // 下一全新提问若未产出任何首字即中止，则应落回 null（--），不借用上一轮
  modelPerfStore.handleEvent(sessionId, {
    type: 'user',
    content: 'new turn aborted early',
  } as Parameters<typeof modelPerfStore.handleEvent>[1]);
  assert.equal(modelPerfStore.getSnapshot(sessionId).ttftMs, 0);
  modelPerfStore.handleEvent(sessionId, { type: 'stopped' });
  assert.deepEqual(modelPerfStore.getSnapshot(sessionId), {
    ttftMs: null,
    tps: null,
    phase: 'done',
  });
  modelPerfStore.dispose();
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
