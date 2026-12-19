/**
 * Canonical reasoning-effort ladder shared by every frontend dropdown.
 * Model capability recommendations may arrive in vendor/catalog order
 * (e.g. `["high", "low", "max"]`); the UI must re-sort them back into the
 * global ladder order so the selector never looks shuffled.
 */
export const STANDARD_REASONING_LEVELS = [
  'off',
  'minimal',
  'low',
  'medium',
  'high',
  'xhigh',
  'max',
];

/** 全局档位权重键：值越小越靠前，覆盖后端允许的完整档位集合（含 ultra）。 */
export const REASONING_LEVEL_WEIGHTS: Record<string, number> = {
  off: 0,
  none: 0.5,
  minimal: 1,
  low: 2,
  medium: 3,
  high: 4,
  xhigh: 5,
  max: 6,
  ultra: 7,
};

/**
 * Sort levels into the canonical global order. Unknown/custom levels keep
 * their original relative order and come after all known levels.
 * Callers remain responsible for trimming/deduping/lowercasing.
 */
export function sortReasoningLevels(levels: readonly string[]): string[] {
  return levels
    .map((level, index) => ({
      level,
      index,
      rank: REASONING_LEVEL_WEIGHTS[level.toLowerCase()] ?? Number.POSITIVE_INFINITY,
    }))
    .sort((a, b) => (a.rank === b.rank ? a.index - b.index : a.rank - b.rank))
    .map((entry) => entry.level);
}
