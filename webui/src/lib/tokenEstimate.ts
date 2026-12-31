import type { CanvasRecord as Message } from './canvas/records.ts';
import { estimateCacheFromHistoryPrompt, type TokenCacheState } from './chatTerminal.ts';

export interface TokenUsage {
  prompt: number;
  completion: number;
  total: number;
  cached?: number;
  cached_estimated?: boolean;
  /** 本轮（当前用户提问）跨所有模型请求累计的思考输出估算。 */
  reasoning?: number;
  /** 本轮累计的工具调用参数输出估算。 */
  tool?: number;
  /** 本轮累计的正文输出估算。 */
  body?: number;
  /** 本轮（当前用户提问）累计输出（已结算请求的权威值 + 当前请求流式估算）。 */
  turn_completion?: number;
  /** 本轮累计计费 Tokens = Σ每轮(completion + max(0, prompt - cached))。 */
  turn_billable?: number;
  /** 当前小轮流式输出三桶，结算时按权威 completion 缩放后并入本轮累计。 */
  round_reasoning?: number;
  round_tool?: number;
  round_body?: number;
  /** 最近一次已结算的 request_id（重复回放帧去重）。 */
  settled_request_id?: number | null;
  /** 本轮累计值所属的 kernel turn id（变更时重置本轮累计）。 */
  turn_id?: number | null;
}

/** Per-bucket split of the accumulated prompt input (aligned to `prompt`). */
export interface ContextBreakdown {
  prompt: number;
  systemPrompt: number;
  userPrompt: number;
  skillsPrompt: number;
  mcpPrompt: number;
  toolDefs: number;
  userRequest: number;
  modelOutput: number;
  toolResult: number;
  coldSummary: number;
  other: number;
  requestId?: number;
}

/** Wire (snake_case) breakdown payload from SSE / session `token_usage`. */
export interface ContextBreakdownWire {
  prompt?: number;
  system_prompt?: number;
  user_prompt?: number;
  skills_prompt?: number;
  mcp_prompt?: number;
  tool_defs?: number;
  user_request?: number;
  model_output?: number;
  tool_result?: number;
  cold_summary?: number;
  other?: number;
}

export function contextBreakdownFromWireFields(
  raw: ContextBreakdownWire | null | undefined,
): ContextBreakdown | null {
  if (!raw || typeof raw.prompt !== 'number' || !Number.isFinite(raw.prompt) || raw.prompt <= 0) {
    return null;
  }
  const num = (value: unknown) =>
    typeof value === 'number' && Number.isFinite(value) ? Math.max(0, value) : 0;
  return {
    prompt: raw.prompt,
    systemPrompt: num(raw.system_prompt),
    userPrompt: num(raw.user_prompt),
    skillsPrompt: num(raw.skills_prompt),
    mcpPrompt: num(raw.mcp_prompt),
    toolDefs: num(raw.tool_defs),
    userRequest: num(raw.user_request),
    modelOutput: num(raw.model_output),
    toolResult: num(raw.tool_result),
    coldSummary: num(raw.cold_summary),
    other: num(raw.other),
  };
}

export interface TokenUsageSettlementEvent {
  prompt: number;
  completion: number;
  total: number;
  request_id?: number;
  turn_id?: number;
}

/**
 * 结算一个模型请求的 Usage 事件：保留本轮（turn）累计输出/计费，把当前小轮的
 * 流式三桶估算按权威 completion 缩放后并入累计，而不是整体覆盖。
 */
export function settleTokenUsage(
  prev: TokenUsage | null | undefined,
  event: TokenUsageSettlementEvent,
  resolved: { cached: number; cached_estimated: boolean },
): TokenUsage {
  if (
    prev &&
    prev.settled_request_id != null &&
    event.request_id != null &&
    event.request_id <= prev.settled_request_id
  ) {
    return prev;
  }
  // 空 usage 帧（部分网关省略 usage / 空 200）不能把已有上下文占用清成 0：
  // 保留上一轮权威占用，仅清掉当前小轮流式桶，等待下一次真实 usage 校准。
  if (event.prompt <= 0 && event.completion <= 0 && event.total <= 0) {
    if (!prev) {
      return {
        prompt: 0,
        completion: 0,
        total: 0,
        cached: 0,
        cached_estimated: false,
        reasoning: 0,
        tool: 0,
        body: 0,
        turn_completion: 0,
        turn_billable: 0,
        round_reasoning: 0,
        round_tool: 0,
        round_body: 0,
        settled_request_id: event.request_id ?? null,
        turn_id: event.turn_id ?? null,
      };
    }
    return {
      ...prev,
      round_reasoning: 0,
      round_tool: 0,
      round_body: 0,
      settled_request_id: event.request_id ?? prev.settled_request_id ?? null,
    };
  }
  const roundReasoning = prev?.round_reasoning ?? 0;
  const roundTool = prev?.round_tool ?? 0;
  const roundBody = prev?.round_body ?? 0;
  const roundSum = roundReasoning + roundTool + roundBody;
  // 权威 turn id 变化：即使客户端漏了 user 回放/重置，也绝不能把上一 turn 的
  // 本轮累计输出叠到当前 turn 上。
  const turnChanged =
    event.turn_id != null &&
    prev?.turn_id != null &&
    event.turn_id !== prev.turn_id;
  const priorReasoning = turnChanged ? 0 : Math.max(0, (prev?.reasoning ?? 0) - roundReasoning);
  const priorTool = turnChanged ? 0 : Math.max(0, (prev?.tool ?? 0) - roundTool);
  const priorBody = turnChanged ? 0 : Math.max(0, (prev?.body ?? 0) - roundBody);
  const hasAuthoritativeCompletion = event.completion > 0;
  let finalReasoning = roundReasoning;
  let finalTool = roundTool;
  let finalBody = roundBody;
  if (hasAuthoritativeCompletion) {
    if (roundSum > 0) {
      finalReasoning = Math.round((roundReasoning * event.completion) / roundSum);
      finalTool = Math.round((roundTool * event.completion) / roundSum);
      finalBody = Math.max(0, event.completion - finalReasoning - finalTool);
    } else {
      finalReasoning = 0;
      finalTool = 0;
      finalBody = event.completion;
    }
  }
  const settledOutput = hasAuthoritativeCompletion ? event.completion : roundSum;
  const settledBillable = settledOutput + Math.max(0, event.prompt - resolved.cached);
  const turnCompletion = turnChanged
    ? settledOutput
    : Math.max(0, (prev?.turn_completion ?? roundSum) - roundSum + settledOutput);
  const turnBillable = turnChanged
    ? settledBillable
    : Math.max(0, (prev?.turn_billable ?? 0) - roundSum + settledBillable);
  return {
    prompt: event.prompt,
    completion: event.completion,
    total: event.total,
    cached: resolved.cached,
    cached_estimated: resolved.cached_estimated,
    reasoning: priorReasoning + finalReasoning,
    tool: priorTool + finalTool,
    body: priorBody + finalBody,
    turn_completion: turnCompletion,
    turn_billable: turnBillable,
    round_reasoning: 0,
    round_tool: 0,
    round_body: 0,
    settled_request_id: event.request_id ?? prev?.settled_request_id ?? null,
    turn_id: event.turn_id ?? prev?.turn_id ?? null,
  };
}

export function estimateTextTokens(text: string | null | undefined): number {
  if (!text) return 0;
  return Math.max(1, Math.ceil(text.length / 3.5));
}

/** Format token count to human friendly string (e.g. 1.2k, 128k, 1.0M). */
export function formatTokenMetric(num: number | undefined | null): string {
  if (num == null || num <= 0) return '0';
  if (num >= 1_000_000) return `${(num / 1_000_000).toFixed(1)}M`;
  if (num >= 10_000) return `${(num / 1_000).toFixed(0)}k`;
  if (num >= 1_000) return `${(num / 1_000).toFixed(1)}k`;
  return String(num);
}

/** Estimate token breakdown for a single message. */
export function estimateMessageTokens(m: Message): { prompt: number; completion: number; reasoning: number } {
  let prompt = 0;
  let completion = 0;
  let reasoning = 0;

  if (m.role === 'user') {
    for (const p of m.parts) {
      if (p.kind === 'text') prompt += estimateTextTokens(p.text);
    }
  } else if (m.role === 'assistant') {
    for (const p of m.parts) {
      if (p.kind === 'text') completion += estimateTextTokens(p.text);
      else if (p.kind === 'reasoning') reasoning += estimateTextTokens(p.text);
      else if (p.kind === 'tool') {
        prompt += estimateTextTokens((p.tool.name || '') + ' ' + (p.tool.args || '') + ' ' + (p.tool.output || ''));
      } else if (p.kind === 'notice' || p.kind === 'rate_limited') {
        prompt += estimateTextTokens(p.text);
      }
    }
  }
  return { prompt, completion, reasoning };
}

/** Estimate total token usage across all messages in a session. */
export function estimateAllMessagesTokens(messages: Message[]): TokenUsage {
  let prompt = 0;
  let completion = 0;
  let reasoning = 0;

  for (let i = 0; i < messages.length; i++) {
    const m = messages[i];
    const isLast = i === messages.length - 1;
    const est = estimateMessageTokens(m);

    if (m.role === 'assistant' && !isLast) {
      // In multi-turn chat, historical assistant text is fed back as prompt context,
      // while historical reasoning is omitted by default from next-turn prompt context.
      prompt += est.prompt + est.completion;
    } else {
      prompt += est.prompt;
      completion += est.completion;
      reasoning += est.reasoning;
    }
  }
  const total = prompt + completion + reasoning;
  return {
    prompt,
    completion: completion + reasoning,
    total,
    reasoning,
  };
}

/** Prompt tokens accumulated before the last user message (prefix-cache baseline). */
export function promptTokensBeforeLastUser(messages: Message[]): number {
  let lastUserIdx = -1;
  for (let i = messages.length - 1; i >= 0; i--) {
    if (messages[i]?.role === 'user') {
      lastUserIdx = i;
      break;
    }
  }
  if (lastUserIdx <= 0) return 0;
  let history = 0;
  for (let i = 0; i < lastUserIdx; i++) {
    const m = messages[i]!;
    const est = estimateMessageTokens(m);
    if (m.role === 'assistant') history += est.prompt + est.completion;
    else history += est.prompt;
  }
  return history;
}

export function estimateSessionTokens(
  messages: Message[],
): { tokens: TokenUsage; cacheState: TokenCacheState } {
  const base = estimateAllMessagesTokens(messages);
  const prior = promptTokensBeforeLastUser(messages);
  const cache = estimateCacheFromHistoryPrompt(base.prompt, prior);
  return {
    tokens: {
      ...base,
      cached: cache.cached,
      cached_estimated: cache.cached_estimated,
    },
    cacheState: cache.cacheState,
  };
}
