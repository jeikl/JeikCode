/** 对齐内核 agent.rs::OUTPUT_WATERMARK_BUFFER，所有水位按扣除输出预留后的有效输入预算计算。 */
export const OUTPUT_WATERMARK_BUFFER = 20_000;

export const MIN_PRECOMPACT_LEAD_K = 5;
export const MAX_PRECOMPACT_LEAD_K = 200;
export const MIN_PRECOMPACT_LEAD_TOKENS = MIN_PRECOMPACT_LEAD_K * 1_000;
export const MAX_PRECOMPACT_LEAD_TOKENS = MAX_PRECOMPACT_LEAD_K * 1_000;
export const DEFAULT_PRECOMPACT_CUSTOM_LEAD_K = 45;
const FALLBACK_UNKNOWN_WINDOW_LEAD_TOKENS = 45_000;
const AUTO_LEAD_BASE_TOKENS = 48_000;
const AUTO_LEAD_ANCHOR_BUDGET = 350_000;
const AUTO_LEAD_EXPONENT = 0.32;
const AUTO_LEAD_MIN_TOKENS = 16_000;
const AUTO_LEAD_MAX_TOKENS = 48_000;
const DEFAULT_MIN_RUNWAY_TOKENS = 15_000;
const SMALL_WINDOW_MIN_RUNWAY_TOKENS = 6_000;

/**
 * 规范化 `precompact_lead_tokens`：
 * - `0` 表示「自动（按模型窗口动态计算，封顶 48K）」；
 * - 非 0 正值夹紧至 `5_000..=200_000`。
 */
export function normalizePrecompactLeadTokens(raw: unknown, fallback = 0): number {
  if (typeof raw !== 'number' || !Number.isFinite(raw)) {
    return fallback;
  }
  const rounded = Math.round(raw);
  if (rounded <= 0) {
    return 0;
  }
  return Math.min(MAX_PRECOMPACT_LEAD_TOKENS, Math.max(MIN_PRECOMPACT_LEAD_TOKENS, rounded));
}

export function inputWatermarkBudget(windowTokens: number): { budget: number; reserve: number } {
  const reserve = Math.min(OUTPUT_WATERMARK_BUFFER, Math.floor(windowTokens / 4));
  return { budget: Math.max(0, windowTokens - reserve), reserve };
}

/**
 * 按有效输入预算与当前标准压缩水位计算最终生效的预压缩提前量（tokens）：
 * - 手动自定义（`> 0`）直接返回规范化固定值；
 * - 自动模式（`0`）：`clamp(round_1k(48K * (W / 350K)^0.32), 16K, 48K)`，并受 `floor(wm * 0.50 / 1K) * 1K` 护栏约束。
 */
export function effectivePrecompactLeadTokens(
  configuredLeadTokens: number,
  budget: number,
  compactThreshold: number,
): number {
  const normalized = normalizePrecompactLeadTokens(configuredLeadTokens, 0);
  if (normalized > 0) {
    return normalized;
  }
  if (budget <= 0) {
    return FALLBACK_UNKNOWN_WINDOW_LEAD_TOKENS;
  }
  const rawK = Math.round(
    (AUTO_LEAD_BASE_TOKENS / 1_000) * Math.pow(budget / AUTO_LEAD_ANCHOR_BUDGET, AUTO_LEAD_EXPONENT),
  );
  const raw = Math.min(AUTO_LEAD_MAX_TOKENS, Math.max(AUTO_LEAD_MIN_TOKENS, rawK * 1_000));
  const wm = Math.floor(budget * compactThreshold);
  const halfWm = Math.floor((wm * 0.5) / 1_000) * 1_000;
  return Math.min(raw, halfWm);
}

/**
 * 小窗异步预压缩所需最小跑道：`clamp(floor(W * 0.15), 6_000, 15_000)`，以解锁 64K 窗口预压缩。
 */
export function minPrecompactRunwayTokens(budget: number): number {
  if (budget <= 0) {
    return DEFAULT_MIN_RUNWAY_TOKENS;
  }
  return Math.min(
    DEFAULT_MIN_RUNWAY_TOKENS,
    Math.max(SMALL_WINDOW_MIN_RUNWAY_TOKENS, Math.floor(budget * 0.15)),
  );
}

export type ImageCleanScope = 'synthetic_only' | 'all';
export type ImageCompressionMode = 'auto' | 'none';

export const DEFAULT_MAX_SINGLE_REQUEST_IMAGES = 10;
export const MIN_MAX_SINGLE_REQUEST_IMAGES = 1;
export const MAX_MAX_SINGLE_REQUEST_IMAGES = 100;

export const DEFAULT_MAX_HISTORY_IMAGES = 0;
export const MIN_MAX_HISTORY_IMAGES = 1;
export const MAX_MAX_HISTORY_IMAGES = 500;

export const DEFAULT_MAX_HISTORY_IMAGE_MB = 32;
export const MIN_MAX_HISTORY_IMAGE_MB = 1;
export const MAX_MAX_HISTORY_IMAGE_MB = 512;

/**
 * 规范化「0 表示关闭/不限，正数夹紧至 [min, max]」类整数设置，供多模态裁剪契约与 Mock 复用。
 */
export function normalizeZeroOrClampedInt(
  raw: unknown,
  fallback: number,
  min: number,
  max: number,
): number {
  if (typeof raw !== 'number' || !Number.isFinite(raw)) {
    return fallback;
  }
  const rounded = Math.round(raw);
  if (rounded <= 0) {
    return 0;
  }
  return Math.min(max, Math.max(min, rounded));
}

export function normalizePositiveClampedInt(
  raw: unknown,
  fallback: number,
  min: number,
  max: number,
): number {
  if (typeof raw !== 'number' || !Number.isFinite(raw)) {
    return fallback;
  }
  const rounded = Math.round(raw);
  if (rounded <= 0) {
    return fallback;
  }
  return Math.min(max, Math.max(min, rounded));
}

export function normalizeImageCleanScope(
  raw: unknown,
  fallback: ImageCleanScope = 'synthetic_only',
): ImageCleanScope {
  return raw === 'all' || raw === 'synthetic_only' ? raw : fallback;
}

export function normalizeImageCompressionMode(
  raw: unknown,
  fallback: ImageCompressionMode = 'auto',
): ImageCompressionMode {
  return raw === 'auto' || raw === 'none' ? raw : fallback;
}

export function normalizeMaxSingleRequestImages(
  raw: unknown,
  fallback = DEFAULT_MAX_SINGLE_REQUEST_IMAGES,
): number {
  return normalizePositiveClampedInt(
    raw,
    fallback,
    MIN_MAX_SINGLE_REQUEST_IMAGES,
    MAX_MAX_SINGLE_REQUEST_IMAGES,
  );
}

export function normalizeMaxHistoryImages(
  raw: unknown,
  fallback = DEFAULT_MAX_HISTORY_IMAGES,
): number {
  return normalizeZeroOrClampedInt(raw, fallback, MIN_MAX_HISTORY_IMAGES, MAX_MAX_HISTORY_IMAGES);
}

export function normalizeMaxHistoryImageMb(
  raw: unknown,
  fallback = DEFAULT_MAX_HISTORY_IMAGE_MB,
): number {
  return normalizeZeroOrClampedInt(
    raw,
    fallback,
    MIN_MAX_HISTORY_IMAGE_MB,
    MAX_MAX_HISTORY_IMAGE_MB,
  );
}

export function precomputeWindowEligible(
  budget: number,
  compactThreshold: number,
  configuredLeadTokens: number,
): boolean {
  if (budget <= 0) {
    return false;
  }
  const wm = Math.floor(budget * compactThreshold);
  const lead = effectivePrecompactLeadTokens(configuredLeadTokens, budget, compactThreshold);
  const runway = minPrecompactRunwayTokens(budget);
  return wm >= lead + runway;
}
