import type {
  ModelInfo,
  SessionRequestParams,
  SessionRequestParamsPatch,
  SessionRequestParamSeed,
} from '../api.ts';

export interface DraftSessionRequestOverride {
  model: string;
  context_window?: number;
  reasoning_history?: 'include' | 'exclude';
}

export type DraftSessionRequestOverrides = Record<string, DraftSessionRequestOverride>;

/**
 * 在落地页（`sessionId === null`）就地更新某提供商的草稿临时请求参数，绝不污染模型配置。
 */
export function applyDraftSessionRequestPatch(
  drafts: DraftSessionRequestOverrides,
  modelInfo: Pick<ModelInfo, 'provider' | 'model'>,
  patch: SessionRequestParamsPatch,
): DraftSessionRequestOverrides {
  const prev = drafts[modelInfo.provider];
  const base: DraftSessionRequestOverride = prev && prev.model === modelInfo.model
    ? { ...prev }
    : { model: modelInfo.model };

  if (patch.clear_context_window) {
    delete base.context_window;
  } else if (typeof patch.context_window === 'number' && Number.isFinite(patch.context_window) && patch.context_window > 0) {
    base.context_window = Math.floor(patch.context_window);
  }

  if (patch.clear_reasoning_history) {
    delete base.reasoning_history;
  } else if (patch.reasoning_history === 'include' || patch.reasoning_history === 'exclude') {
    base.reasoning_history = patch.reasoning_history;
  }

  const next = { ...drafts };
  if (base.context_window == null && base.reasoning_history == null) {
    delete next[modelInfo.provider];
  } else {
    next[modelInfo.provider] = base;
  }
  return next;
}

/**
 * 按模型默认配置合并草稿覆盖，产出完整的有效会话请求参数；model id 变更时自动失效旧覆盖。
 */
export function resolveDraftSessionRequestParams(
  modelInfo: Pick<ModelInfo, 'provider' | 'model' | 'context_window' | 'reasoning_history'>,
  override?: DraftSessionRequestOverride,
): SessionRequestParams | null {
  const matched = override && override.model === modelInfo.model ? override : undefined;
  const contextWindow = matched?.context_window ?? modelInfo.context_window ?? 0;
  if (!Number.isFinite(contextWindow) || contextWindow <= 0) return null;
  const reasoningHistory: 'include' | 'exclude' =
    matched?.reasoning_history
    ?? (modelInfo.reasoning_history === 'include' ? 'include' : 'exclude');
  return {
    model: modelInfo.model,
    context_window: contextWindow,
    reasoning_history: reasoningHistory,
    context_window_source: matched?.context_window != null ? 'session' : 'model',
    reasoning_history_source: matched?.reasoning_history != null ? 'session' : 'model',
  };
}

/**
 * 为当前可见模型目录构建完整的临时请求参数映射。
 */
export function buildDraftSessionRequestParamsMap(
  drafts: DraftSessionRequestOverrides,
  models: Array<Pick<ModelInfo, 'provider' | 'model' | 'context_window' | 'reasoning_history'>>,
): Record<string, SessionRequestParams> {
  const out: Record<string, SessionRequestParams> = {};
  for (const m of models) {
    const resolved = resolveDraftSessionRequestParams(m, drafts[m.provider]);
    if (resolved) out[m.provider] = resolved;
  }
  return out;
}

export interface ChatPromptEffortSeed {
  reasoning_effort?: string;
  thinking_budget?: number;
}

/**
 * 序列化落地页首条消息附带的思考强度/预算；未显式选择时返回 `undefined`。
 * 后端仅对新会话写入 meta，避免覆盖 provider 全局默认。
 */
export function buildChatPromptEffortSeed(
  effort: string | null | undefined,
  budget: number | null | undefined,
): ChatPromptEffortSeed | undefined {
  const seed: ChatPromptEffortSeed = {};
  const trimmed = typeof effort === 'string' ? effort.trim() : '';
  if (trimmed) {
    seed.reasoning_effort = trimmed;
  }
  if (typeof budget === 'number' && Number.isFinite(budget) && budget > 0) {
    seed.thinking_budget = Math.floor(budget);
  }
  return Object.keys(seed).length > 0 ? seed : undefined;
}

/**
 * 序列化首次发送消息时附带给后端的落地页临时请求参数；无显式覆盖时返回 `undefined`。
 */
export function buildChatPromptSessionRequestSeed(
  drafts: DraftSessionRequestOverrides,
): Record<string, SessionRequestParamSeed> | undefined {
  const seed: Record<string, SessionRequestParamSeed> = {};
  for (const [provider, entry] of Object.entries(drafts)) {
    const item: SessionRequestParamSeed = {};
    if (typeof entry.context_window === 'number' && Number.isFinite(entry.context_window) && entry.context_window > 0) {
      item.context_window = Math.floor(entry.context_window);
    }
    if (entry.reasoning_history === 'include' || entry.reasoning_history === 'exclude') {
      item.reasoning_history = entry.reasoning_history;
    }
    if (item.context_window !== undefined || item.reasoning_history !== undefined) {
      seed[provider] = item;
    }
  }
  return Object.keys(seed).length > 0 ? seed : undefined;
}
