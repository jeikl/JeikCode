import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  applyDraftSessionRequestPatch,
  buildChatPromptEffortSeed,
  buildChatPromptSessionRequestSeed,
  buildDraftSessionRequestParamsMap,
  resolveDraftSessionRequestParams,
} from './sessionRequestDraft.ts';

const modelA = {
  provider: 'group/auto1',
  model: 'auto-1',
  context_window: 1_048_576,
  reasoning_history: 'exclude' as const,
};

const modelB = {
  provider: 'openai/gpt-5',
  model: 'gpt-5',
  context_window: 262_144,
  reasoning_history: 'include' as const,
};

test('draft session request params inherit model defaults before any override', () => {
  const map = buildDraftSessionRequestParamsMap({}, [modelA, modelB]);
  assert.deepEqual(map['group/auto1'], {
    model: 'auto-1',
    context_window: 1_048_576,
    reasoning_history: 'exclude',
    context_window_source: 'model',
    reasoning_history_source: 'model',
  });
  assert.deepEqual(map['openai/gpt-5'], {
    model: 'gpt-5',
    context_window: 262_144,
    reasoning_history: 'include',
    context_window_source: 'model',
    reasoning_history_source: 'model',
  });
  assert.equal(buildChatPromptSessionRequestSeed({}), undefined);
});

test('draft session request params apply sparse overrides, clear cleanly, and serialize seed', () => {
  let drafts = applyDraftSessionRequestPatch({}, modelA, { context_window: 524_288 });
  drafts = applyDraftSessionRequestPatch(drafts, modelA, { reasoning_history: 'include' });
  drafts = applyDraftSessionRequestPatch(drafts, modelB, { context_window: 300_000 });

  const resolvedMap = buildDraftSessionRequestParamsMap(drafts, [modelA, modelB]);
  assert.equal(resolvedMap['group/auto1']?.context_window, 524_288);
  assert.equal(resolvedMap['group/auto1']?.context_window_source, 'session');
  assert.equal(resolvedMap['group/auto1']?.reasoning_history, 'include');
  assert.equal(resolvedMap['group/auto1']?.reasoning_history_source, 'session');
  assert.equal(resolvedMap['openai/gpt-5']?.context_window, 300_000);

  assert.deepEqual(buildChatPromptSessionRequestSeed(drafts), {
    'group/auto1': { context_window: 524_288, reasoning_history: 'include' },
    'openai/gpt-5': { context_window: 300_000 },
  });

  // 清除某字段后恢复模型默认值；全部清除后不再留在草稿覆盖表里。
  drafts = applyDraftSessionRequestPatch(drafts, modelA, { clear_reasoning_history: true });
  assert.deepEqual(resolveDraftSessionRequestParams(modelA, drafts['group/auto1']), {
    model: 'auto-1',
    context_window: 524_288,
    reasoning_history: 'exclude',
    context_window_source: 'session',
    reasoning_history_source: 'model',
  });

  drafts = applyDraftSessionRequestPatch(drafts, modelA, { clear_context_window: true });
  assert.equal(drafts['group/auto1'], undefined);
});

test('draft chat effort seed carries explicit effort/budget and omits inherit default', () => {
  assert.equal(buildChatPromptEffortSeed(undefined, undefined), undefined);
  assert.equal(buildChatPromptEffortSeed(null, null), undefined);
  assert.deepEqual(buildChatPromptEffortSeed('max', null), { reasoning_effort: 'max' });
  assert.deepEqual(buildChatPromptEffortSeed('high', 16384), {
    reasoning_effort: 'high',
    thinking_budget: 16384,
  });
  assert.deepEqual(buildChatPromptEffortSeed('off', null), { reasoning_effort: 'off' });
});

test('draft override drops automatically when configured wire model id changes', () => {
  const drafts = applyDraftSessionRequestPatch({}, modelA, { context_window: 524_288 });
  const reloadedModelA = { ...modelA, model: 'auto-2', context_window: 262_144 };
  assert.deepEqual(resolveDraftSessionRequestParams(reloadedModelA, drafts['group/auto1']), {
    model: 'auto-2',
    context_window: 262_144,
    reasoning_history: 'exclude',
    context_window_source: 'model',
    reasoning_history_source: 'model',
  });
});
