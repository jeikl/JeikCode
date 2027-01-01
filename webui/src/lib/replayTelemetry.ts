/**
 * `/chat/watch` 回放遥测归约。
 *
 * 回放缓冲记录的是当前回合自开始以来的全部事件（含历史各轮 `tokens`、`model_perf_update`、
 * `session_status` 等覆盖型遥测）。刷新/重连时如果把这些帧按 live 增量逐条应用：
 * - `text`/`reasoning`/`tool_start` 的本地 token 估算会在已恢复的上下文上继续累加，
 *   把占用推过上限后再被某轮 `tokens` 打回，形成持续跳变；
 * - 历史各轮的 `model_request_started` 会把 TTFT 反复归零、TPS 逐轮跳变；
 * - `session_status` 的 sleeping 会复活，而随后的 running 因 replay 过滤无法解除休眠。
 *
 * 因此回放期间的遥测只在回放批次结束时归约成一份最终状态，一次性落定：
 * 画布继续按 replay 幂等合并，遥测只认回放末尾的真实收敛值。
 */

import type { SSEEvent } from '../api.ts';
import {
  estimateLocalCached,
  resolveTokenCache,
  visibleUserText,
  type TokenCacheState,
} from './chatTerminal.ts';
import {
  contextBreakdownFromWireFields,
  estimateTextTokens,
  settleTokenUsage,
  type ContextBreakdown,
  type TokenUsage,
} from './tokenEstimate.ts';
import { formatArgs } from './toolArgs.ts';

export type ReplayTelemetryFrame = SSEEvent & {
  replay?: boolean;
  seq?: number;
  replay_last?: boolean;
};

/**
 * 回放帧中属于覆盖型实时遥测的事件：不能在回放期间逐帧 dispatch，
 * 统一由本模块归约后在批次末尾单次落定。
 */
const REPLAY_TELEMETRY_TYPES = new Set<string>([
  'tokens',
  'context_breakdown',
  'context_compacted',
  'model_request_started',
  'model_first_token',
  'model_perf_update',
  'session_status',
]);

export function isReplayTelemetryFrame(type: string): boolean {
  return REPLAY_TELEMETRY_TYPES.has(type);
}

/** 只交给 modelPerfStore 回放仿真的帧类型。 */
const MODEL_PERF_REPLAY_TYPES = new Set<string>([
  'model_request_started',
  'model_first_token',
  'model_perf_update',
  'tokens',
  'model_switch',
  'done',
  'stopped',
  'error',
]);

export function collectReplayModelPerfFrames(
  frames: ReadonlyArray<SSEEvent>,
): SSEEvent[] {
  const out: SSEEvent[] = [];
  for (const frame of frames) {
    if (MODEL_PERF_REPLAY_TYPES.has(frame.type)) out.push(frame);
  }
  return out;
}

interface LocalTokenDelta {
  prompt: number;
  completion: number;
  total: number;
  reasoning?: number;
  tool?: number;
  body?: number;
  turn_completion?: number;
  turn_billable?: number;
  round_reasoning?: number;
  round_tool?: number;
  round_body?: number;
  settled_request_id?: number | null;
  turn_id?: number | null;
}

/** 与 Chat.tsx 的 mergeLocalTokens 保持同一合并口径。 */
function mergeLocalTokens(prev: TokenUsage | null, next: LocalTokenDelta): TokenUsage {
  return {
    prompt: next.prompt,
    completion: next.completion,
    total: next.total,
    cached: prev?.cached ?? 0,
    cached_estimated: prev?.cached_estimated ?? false,
    reasoning: next.reasoning ?? prev?.reasoning ?? 0,
    tool: next.tool ?? prev?.tool ?? 0,
    body: next.body ?? prev?.body ?? 0,
    turn_completion: next.turn_completion ?? prev?.turn_completion ?? 0,
    turn_billable: next.turn_billable ?? prev?.turn_billable ?? 0,
    round_reasoning: next.round_reasoning ?? prev?.round_reasoning ?? 0,
    round_tool: next.round_tool ?? prev?.round_tool ?? 0,
    round_body: next.round_body ?? prev?.round_body ?? 0,
    settled_request_id:
      next.settled_request_id !== undefined
        ? next.settled_request_id
        : (prev?.settled_request_id ?? null),
    turn_id: next.turn_id !== undefined ? next.turn_id : (prev?.turn_id ?? null),
  };
}

function applyLocalDelta(
  prev: TokenUsage | null,
  cacheState: TokenCacheState,
  next: LocalTokenDelta,
): TokenUsage {
  const merged = mergeLocalTokens(prev, next);
  const local = estimateLocalCached(cacheState, merged.prompt, prev);
  return {
    ...merged,
    cached: local.cached,
    cached_estimated: local.cached_estimated,
  };
}

function applyCompactedTokens(
  prev: TokenUsage | null,
  rawTokens: number,
): TokenUsage {
  const prompt = Math.max(0, rawTokens);
  return {
    ...(prev ?? {
      prompt: 0,
      completion: 0,
      total: 0,
      cached: 0,
      cached_estimated: false,
      reasoning: 0,
    }),
    prompt,
    completion: 0,
    total: prompt,
    cached: 0,
    cached_estimated: false,
    round_reasoning: 0,
    round_tool: 0,
    round_body: 0,
  };
}

export interface ReplayTokenReductionInput {
  frames: ReadonlyArray<SSEEvent>;
  /** 无游标全量回放：从本轮开头重建；部分回放只结算权威帧，不重复累加正文估算。 */
  fullReplay: boolean;
  seedTokens: TokenUsage | null;
  seedCacheState: TokenCacheState;
  seedAuthoritative: boolean;
  cancelled?: boolean;
}

export interface ReplayTokenReduction {
  tokens: TokenUsage;
  cacheState: TokenCacheState;
  authoritative: boolean;
}

/**
 * 把回放批次中的 token 相关帧归约成一份最终状态。
 * 返回 null 表示批次中没有任何会改变用量的事实。
 */
export function reduceReplayTokens(
  input: ReplayTokenReductionInput,
): ReplayTokenReduction | null {
  const { frames, fullReplay, cancelled = false } = input;
  let tokens = input.seedTokens ? { ...input.seedTokens } : null;
  let cacheState: TokenCacheState = { ...input.seedCacheState };
  let authoritative = input.seedAuthoritative;
  let touched = false;

  // 全量回放覆盖整个当前回合：清掉旧页残留的本轮累计/去重水位，
  // 否则历史 request_id 去重会吞掉回放里的 tokens 帧。
  if (fullReplay && tokens && !cancelled) {
    tokens = {
      ...tokens,
      reasoning: 0,
      tool: 0,
      body: 0,
      turn_completion: 0,
      turn_billable: 0,
      round_reasoning: 0,
      round_tool: 0,
      round_body: 0,
      settled_request_id: null,
      turn_id: null,
    };
  }

  const localDelta = (next: LocalTokenDelta) => {
    tokens = applyLocalDelta(tokens, cacheState, next);
    authoritative = false;
    touched = true;
  };

  for (const frame of frames) {
    if (cancelled) break;
    switch (frame.type) {
      case 'user': {
        if (!fullReplay || frame.internal === true) break;
        const text = frame.display_text ?? visibleUserText(frame.content);
        const userDelta = estimateTextTokens(text);
        const prev = tokens;
        if (prev || userDelta > 0) {
          localDelta({
            prompt: (prev?.prompt ?? 0) + userDelta,
            completion: prev?.completion ?? 0,
            total: (prev?.total ?? 0) + userDelta,
            reasoning: 0,
            tool: 0,
            body: 0,
            turn_completion: 0,
            turn_billable: 0,
            round_reasoning: 0,
            round_tool: 0,
            round_body: 0,
            settled_request_id: null,
            turn_id: null,
          });
        }
        break;
      }
      case 'model_request_started': {
        // 新小轮开始：当前小轮估算清零，本轮累计与上一轮上下文占用保留。
        const prev = tokens;
        if (prev) {
          localDelta({
            prompt: prev.prompt,
            completion: 0,
            total: prev.prompt,
            round_reasoning: 0,
            round_tool: 0,
            round_body: 0,
          });
        }
        break;
      }
      case 'text': {
        if (!fullReplay) break;
        const delta = estimateTextTokens(frame.content);
        if (delta > 0) {
          const prev = tokens;
          localDelta({
            prompt: prev?.prompt ?? 0,
            completion: (prev?.completion ?? 0) + delta,
            total: (prev?.total ?? 0) + delta,
            body: (prev?.body ?? 0) + delta,
            round_body: (prev?.round_body ?? 0) + delta,
            turn_completion: (prev?.turn_completion ?? 0) + delta,
            turn_billable: (prev?.turn_billable ?? 0) + delta,
          });
        }
        break;
      }
      case 'reasoning': {
        if (!fullReplay) break;
        const delta = estimateTextTokens(frame.content);
        if (delta > 0) {
          const prev = tokens;
          localDelta({
            prompt: prev?.prompt ?? 0,
            completion: (prev?.completion ?? 0) + delta,
            total: (prev?.total ?? 0) + delta,
            reasoning: (prev?.reasoning ?? 0) + delta,
            round_reasoning: (prev?.round_reasoning ?? 0) + delta,
            turn_completion: (prev?.turn_completion ?? 0) + delta,
            turn_billable: (prev?.turn_billable ?? 0) + delta,
          });
        }
        break;
      }
      case 'tool_start': {
        if (!fullReplay) break;
        const argsStr = formatArgs(frame.arguments);
        const delta = estimateTextTokens(argsStr);
        if (delta > 0) {
          const prev = tokens;
          localDelta({
            prompt: prev?.prompt ?? 0,
            completion: (prev?.completion ?? 0) + delta,
            total: (prev?.total ?? 0) + delta,
            tool: (prev?.tool ?? 0) + delta,
            round_tool: (prev?.round_tool ?? 0) + delta,
            turn_completion: (prev?.turn_completion ?? 0) + delta,
            turn_billable: (prev?.turn_billable ?? 0) + delta,
          });
        }
        break;
      }
      case 'tokens': {
        const resolved = resolveTokenCache(
          { prompt: frame.prompt, cached: frame.cached },
          cacheState,
        );
        tokens = settleTokenUsage(tokens, frame, resolved);
        cacheState = resolved.nextState;
        authoritative = true;
        touched = true;
        break;
      }
      case 'context_compacted': {
        tokens = applyCompactedTokens(tokens, frame.tokens);
        cacheState = { lastPrompt: Math.max(0, frame.tokens), providerReportsCache: false };
        authoritative = false;
        touched = true;
        break;
      }
      case 'warning': {
        if (typeof frame.tokens_after !== 'number') break;
        tokens = applyCompactedTokens(tokens, frame.tokens_after);
        cacheState = {
          lastPrompt: Math.max(0, frame.tokens_after),
          providerReportsCache: false,
        };
        authoritative = false;
        touched = true;
        break;
      }
      default:
        break;
    }
  }

  if (!touched || !tokens) return null;
  return { tokens, cacheState, authoritative };
}

export interface ReplayBreakdownReduction {
  applied: boolean;
  value: ContextBreakdown | null;
}

/** 取回放末尾的输入构成；压缩后清空，后续新的 breakdown 再覆盖。 */
export function reduceReplayContextBreakdown(
  frames: ReadonlyArray<SSEEvent>,
): ReplayBreakdownReduction | null {
  let applied = false;
  let value: ContextBreakdown | null = null;
  for (const frame of frames) {
    if (frame.type === 'context_breakdown') {
      applied = true;
      value = contextBreakdownFromWireFields(frame) ?? {
        prompt: 0,
        systemPrompt: 0,
        userPrompt: 0,
        skillsPrompt: 0,
        mcpPrompt: 0,
        toolDefs: 0,
        userRequest: 0,
        modelOutput: 0,
        toolResult: 0,
        coldSummary: 0,
        other: 0,
        requestId: frame.request_id,
      };
    } else if (
      frame.type === 'context_compacted' ||
      (frame.type === 'warning' && typeof frame.tokens_after === 'number')
    ) {
      applied = true;
      value = null;
    }
  }
  return applied ? { applied, value } : null;
}

/** 回放批次最后一条 session_status（有序回放，末态即当前阶段）。 */
export function reduceReplaySessionStatus(
  frames: ReadonlyArray<SSEEvent>,
): string | null {
  let status: string | null = null;
  for (const frame of frames) {
    if (frame.type === 'session_status') {
      const raw = (frame as { status?: unknown }).status;
      if (typeof raw === 'string' && raw.trim()) status = raw.trim().toLowerCase();
    }
  }
  return status;
}
