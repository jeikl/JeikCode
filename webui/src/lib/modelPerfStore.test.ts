import test from 'node:test';
import assert from 'node:assert/strict';
import { modelPerfStore } from './modelPerfStore.ts';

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
