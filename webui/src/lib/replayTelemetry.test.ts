import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { SSEEvent } from '../api.ts';
import { createTokenCacheState } from './chatTerminal.ts';
import {
  collectReplayModelPerfFrames,
  isReplayTelemetryFrame,
  reduceReplayContextBreakdown,
  reduceReplaySessionStatus,
  reduceReplayTokens,
} from './replayTelemetry.ts';
import type { TokenUsage } from './tokenEstimate.ts';

const baseSeed = (prompt: number, completion: number): TokenUsage => ({
  prompt,
  completion,
  total: prompt + completion,
  cached: 0,
  cached_estimated: false,
  reasoning: 0,
  tool: 0,
  body: 0,
});

test('全量回放：历史正文估算不会叠加到刷新前的上下文占用上，最终收敛到最后一轮权威值', () => {
  const frames: SSEEvent[] = [
    { type: 'user', content: '修复刷新抖动', message_id: 'u-1' },
    { type: 'model_request_started', request_id: 11 },
    { type: 'reasoning', content: '思考'.repeat(2000), message_id: 'm-1', part_id: 'm-1:1:reasoning' },
    { type: 'text', content: '正文'.repeat(3000), message_id: 'm-1', part_id: 'm-1:2:text' },
    { type: 'tool_start', id: 't-1', name: 'bash', arguments: { command: 'git '.repeat(400) } },
    {
      type: 'tokens',
      prompt: 560_000,
      completion: 1_200,
      total: 561_200,
      cached: 500_000,
      turn_id: 7,
      request_id: 11,
    },
    { type: 'model_request_started', request_id: 12 },
    { type: 'text', content: '最后一轮正文'.repeat(1500), message_id: 'm-2', part_id: 'm-2:1:text' },
    {
      type: 'tokens',
      prompt: 592_000,
      completion: 8_000,
      total: 600_000,
      cached: 540_000,
      turn_id: 7,
      request_id: 12,
    },
  ];

  const reduced = reduceReplayTokens({
    frames,
    fullReplay: true,
    seedTokens: baseSeed(600_000, 12_000),
    seedCacheState: createTokenCacheState(),
    seedAuthoritative: true,
  });
  assert.ok(reduced);
  // 刷新前的 600K 最终仍是 600K，不会被历史轮次的本地正文/思考估算推过上限。
  assert.equal(reduced.tokens.total, 600_000);
  assert.equal(reduced.tokens.prompt, 592_000);
  assert.equal(reduced.tokens.completion, 8_000);
  assert.equal(reduced.tokens.turn_completion, 1_200 + 8_000);
  assert.equal(reduced.authoritative, true);
  assert.equal(reduced.tokens.settled_request_id, 12);
  assert.equal(reduced.tokens.turn_id, 7);
});

test('全量回放：最后一轮仍在流式输出时把尾部估算叠加在权威 usage 上，本轮累计正确', () => {
  const trailing = '正在输出的尾部正文'.repeat(1000);
  const frames: SSEEvent[] = [
    { type: 'user', content: '继续', message_id: 'u-2' },
    { type: 'model_request_started', request_id: 21 },
    {
      type: 'tokens',
      prompt: 500_000,
      completion: 400,
      total: 500_400,
      cached: 480_000,
      turn_id: 8,
      request_id: 21,
    },
    { type: 'model_request_started', request_id: 22 },
    { type: 'text', content: trailing, message_id: 'm-3', part_id: 'm-3:1:text' },
    { type: 'reasoning', content: '想'.repeat(400), message_id: 'm-3', part_id: 'm-3:1:reasoning' },
  ];
  const reduced = reduceReplayTokens({
    frames,
    fullReplay: true,
    seedTokens: baseSeed(480_000, 1_000),
    seedCacheState: createTokenCacheState(),
    seedAuthoritative: true,
  });
  assert.ok(reduced);
  const textEstimate = Math.max(1, Math.ceil(trailing.length / 3.5));
  const reasoningEstimate = Math.max(1, Math.ceil('想'.repeat(400).length / 3.5));
  assert.equal(reduced.tokens.prompt, 500_000);
  assert.equal(reduced.tokens.completion, reasoningEstimate + textEstimate);
  assert.equal(reduced.tokens.total, 500_000 + reasoningEstimate + textEstimate);
  assert.equal(reduced.tokens.turn_completion, 400 + reasoningEstimate + textEstimate);
  assert.equal(reduced.authoritative, false);
});

test('全量回放：旧页残留的 settled_request_id 与累计值不会阻断/叠加回放结算', () => {
  const seed: TokenUsage = {
    ...baseSeed(590_000, 10_000),
    reasoning: 9_000,
    turn_completion: 40_000,
    turn_billable: 120_000,
    settled_request_id: 31,
    turn_id: 9,
  };
  const frames: SSEEvent[] = [
    { type: 'user', content: '新问题', message_id: 'u-3' },
    { type: 'model_request_started', request_id: 31 },
    { type: 'text', content: '历史正文'.repeat(1000), message_id: 'm-4', part_id: 'm-4:1:text' },
    {
      type: 'tokens',
      prompt: 610_000,
      completion: 2_000,
      total: 612_000,
      cached: 580_000,
      turn_id: 10,
      request_id: 31,
    },
  ];
  const reduced = reduceReplayTokens({
    frames,
    fullReplay: true,
    seedTokens: seed,
    seedCacheState: createTokenCacheState(),
    seedAuthoritative: true,
  });
  assert.ok(reduced);
  assert.equal(reduced.tokens.total, 612_000);
  assert.equal(reduced.tokens.turn_completion, 2_000);
  assert.equal(reduced.tokens.turn_id, 10);
});

test('全量回放遇到空 usage 帧不会把上下文清成 0，后续真实 usage 仍正常收敛', () => {
  const frames: SSEEvent[] = [
    { type: 'user', content: '继续', message_id: 'u-empty' },
    { type: 'model_request_started', request_id: 51 },
    { type: 'text', content: '正文'.repeat(500), message_id: 'm-9', part_id: 'm-9:1:text' },
    { type: 'tokens', prompt: 0, completion: 0, total: 0, turn_id: 12, request_id: 51 },
    { type: 'model_request_started', request_id: 52 },
    {
      type: 'tokens',
      prompt: 610_000,
      completion: 2_000,
      total: 612_000,
      cached: 580_000,
      turn_id: 12,
      request_id: 52,
    },
  ];
  const reduced = reduceReplayTokens({
    frames,
    fullReplay: true,
    seedTokens: baseSeed(600_000, 5_000),
    seedCacheState: createTokenCacheState(),
    seedAuthoritative: true,
  });
  assert.ok(reduced);
  assert.equal(reduced.tokens.total, 612_000);
  assert.equal(reduced.tokens.settled_request_id, 52);
});

test('部分回放：不重复累加 coalesced 正文估算，只结算新的权威 tokens', () => {
  const seed: TokenUsage = {
    ...baseSeed(600_000, 0),
    body: 2_000,
    round_body: 2_000,
    turn_completion: 2_000,
    settled_request_id: 40,
    turn_id: 11,
  };
  const frames: SSEEvent[] = [
    { type: 'text', content: '整段已合并正文'.repeat(5000), message_id: 'm-5', part_id: 'm-5:1:text' },
    {
      type: 'tokens',
      prompt: 620_000,
      completion: 3_000,
      total: 623_000,
      cached: 600_000,
      turn_id: 11,
      request_id: 41,
    },
  ];
  const reduced = reduceReplayTokens({
    frames,
    fullReplay: false,
    seedTokens: seed,
    seedCacheState: { lastPrompt: 600_000, providerReportsCache: true },
    seedAuthoritative: true,
  });
  assert.ok(reduced);
  assert.equal(reduced.tokens.total, 623_000);
  assert.equal(reduced.tokens.settled_request_id, 41);
});

test('压缩与输入构成：context_compacted 重写占用并清空旧 breakdown，后续 breakdown 覆盖', () => {
  const frames: SSEEvent[] = [
    {
      type: 'context_breakdown',
      prompt: 600_000,
      system_prompt: 10_000,
      user_prompt: 20_000,
      tool_defs: 30_000,
      user_request: 40_000,
      model_output: 50_000,
      tool_result: 60_000,
      cold_summary: 70_000,
      other: 80_000,
    },
    { type: 'context_compacted', tokens: 260_000 },
  ];
  const reduced = reduceReplayTokens({
    frames,
    fullReplay: true,
    seedTokens: baseSeed(600_000, 5_000),
    seedCacheState: createTokenCacheState(),
    seedAuthoritative: true,
  });
  assert.ok(reduced);
  assert.equal(reduced.tokens.total, 260_000);
  assert.equal(reduced.tokens.prompt, 260_000);
  assert.equal(reduced.tokens.completion, 0);
  const breakdown = reduceReplayContextBreakdown(frames);
  assert.deepEqual(breakdown, { applied: true, value: null });

  const withSkillsAndMcp: SSEEvent[] = [
    {
      type: 'context_breakdown',
      prompt: 280_000,
      system_prompt: 1,
      user_prompt: 2,
      skills_prompt: 15,
      mcp_prompt: 25,
      tool_defs: 3,
      user_request: 4,
      model_output: 5,
      tool_result: 6,
      cold_summary: 7,
      other: 8,
      request_id: 9,
    },
  ];
  const parsedWithSkillsAndMcp = reduceReplayContextBreakdown(withSkillsAndMcp);
  assert.equal(parsedWithSkillsAndMcp?.applied, true);
  assert.equal(parsedWithSkillsAndMcp?.value?.skillsPrompt, 15);
  assert.equal(parsedWithSkillsAndMcp?.value?.mcpPrompt, 25);

  const after: SSEEvent[] = [
    ...frames,
    {
      type: 'context_breakdown',
      prompt: 280_000,
      system_prompt: 1,
      user_prompt: 2,
      tool_defs: 3,
      user_request: 4,
      model_output: 5,
      tool_result: 6,
      cold_summary: 7,
      other: 8,
      request_id: 9,
    },
  ];
  const nextBreakdown = reduceReplayContextBreakdown(after);
  assert.equal(nextBreakdown?.applied, true);
  assert.equal(nextBreakdown?.value?.prompt, 280_000);
  assert.equal(nextBreakdown?.value?.skillsPrompt, 0);
  assert.equal(nextBreakdown?.value?.mcpPrompt, 0);
});

test('session_status 回放取有序末态：sleeping 之后仍输出 running 时解除休眠', () => {
  const frames: SSEEvent[] = [
    { type: 'session_status', session_id: 's-1', status: 'running' },
    { type: 'session_status', session_id: 's-1', status: 'sleeping' },
    { type: 'text', content: '恢复输出', message_id: 'm-6' },
    { type: 'session_status', session_id: 's-1', status: 'running' },
  ];
  assert.equal(reduceReplaySessionStatus(frames), 'running');
  assert.equal(
    reduceReplaySessionStatus([{ type: 'session_status', session_id: 's-1', status: 'sleeping' }]),
    'sleeping',
  );
  assert.equal(reduceReplaySessionStatus([{ type: 'text', content: 'x' }]), null);
});

test('遥测帧识别与 modelPerf 帧收集', () => {
  assert.equal(isReplayTelemetryFrame('tokens'), true);
  assert.equal(isReplayTelemetryFrame('session_status'), true);
  assert.equal(isReplayTelemetryFrame('model_request_started'), true);
  assert.equal(isReplayTelemetryFrame('text'), false);
  assert.equal(isReplayTelemetryFrame('session_start'), false);

  const frames: SSEEvent[] = [
    { type: 'text', content: 'hi' },
    { type: 'model_request_started', request_id: 1 },
    { type: 'model_first_token', request_id: 1, message_id: 'm-1', ttft_ms: 100 },
    { type: 'model_perf_update', request_id: 1, message_id: 'm-1', ttft_ms: 100, tps: 50 },
    { type: 'tokens', prompt: 10, completion: 2, total: 12 },
    { type: 'done', tokens: 12, tool_calls: 0, session_id: 's-1' },
    { type: 'tool_start', id: 't', name: 'bash', arguments: {} },
  ];
  assert.deepEqual(
    collectReplayModelPerfFrames(frames).map((frame) => frame.type),
    ['model_request_started', 'model_first_token', 'model_perf_update', 'tokens', 'done'],
  );
});
