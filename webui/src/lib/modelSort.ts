/**
 * 提供商与模型列表的统一排序规则：
 * 1. 包含当前选中模型（或全局默认模型）的项优先；
 * 2. 刚好新增且尚未使用的项（`use_count === 0 && created_at > latestUsedTs`）紧随选中项之后（按 `created_at` 降序）；
 * 3. 其余按使用频次（`use_count`）降序；
 * 4. 最近活跃时间（`last_used_at`）降序；
 * 5. 最近添加时间（`created_at`）降序；
 * 6. 名称字典序稳定兜底。
 */

export interface ActivitySortable {
  is_default?: boolean;
  last_used_at?: number | null;
  created_at?: number | null;
  use_count?: number | null;
}

export interface ProviderAccountGroup<A extends ActivitySortable, M extends ActivitySortable> {
  account: A;
  models: M[];
}

function normTs(ts?: number | null): number {
  return typeof ts === 'number' && Number.isFinite(ts) && ts > 0 ? ts : 0;
}

function normCount(count?: number | null): number {
  return typeof count === 'number' && Number.isFinite(count) && count > 0 ? count : 0;
}

export function compareActivityOrder(
  aSelected: boolean,
  aUseCount: number | null | undefined,
  aUsed: number | null | undefined,
  aCreated: number | null | undefined,
  aLabel: string,
  bSelected: boolean,
  bUseCount: number | null | undefined,
  bUsed: number | null | undefined,
  bCreated: number | null | undefined,
  bLabel: string,
  latestUsedTs = 0,
): number {
  if (aSelected !== bSelected) return aSelected ? -1 : 1;
  const cutoff = normTs(latestUsedTs);
  const aUses = normCount(aUseCount);
  const bUses = normCount(bUseCount);
  const aCreatedTs = normTs(aCreated);
  const bCreatedTs = normTs(bCreated);
  const aFresh = aUses === 0 && aCreatedTs > cutoff;
  const bFresh = bUses === 0 && bCreatedTs > cutoff;
  if (aFresh !== bFresh) return aFresh ? -1 : 1;
  if (aFresh && bFresh) {
    const freshDiff = bCreatedTs - aCreatedTs;
    if (freshDiff !== 0) return freshDiff;
    return aLabel.localeCompare(bLabel);
  }
  const useDiff = bUses - aUses;
  if (useDiff !== 0) return useDiff;
  const usedDiff = normTs(bUsed) - normTs(aUsed);
  if (usedDiff !== 0) return usedDiff;
  const createdDiff = bCreatedTs - aCreatedTs;
  if (createdDiff !== 0) return createdDiff;
  return aLabel.localeCompare(bLabel);
}

/** 对单个提供商内部的模型列表排序（返回新数组，不就地修改入参）。 */
export function sortModelsForDisplay<T extends ActivitySortable>(
  models: readonly T[],
  getKey: (m: T) => string,
  getLabel: (m: T) => string,
  activeKey?: string | null,
): T[] {
  const cleanActive = activeKey?.trim() || null;
  let latestUsedTs = 0;
  for (const m of models) {
    latestUsedTs = Math.max(latestUsedTs, normTs(m.last_used_at));
  }
  return [...models].sort((a, b) => {
    const aSelected = cleanActive ? getKey(a) === cleanActive : Boolean(a.is_default);
    const bSelected = cleanActive ? getKey(b) === cleanActive : Boolean(b.is_default);
    return compareActivityOrder(
      aSelected,
      a.use_count,
      a.last_used_at,
      a.created_at,
      getLabel(a),
      bSelected,
      b.use_count,
      b.last_used_at,
      b.created_at,
      getLabel(b),
      latestUsedTs,
    );
  });
}

/**
 * 管理面板专用的稳定排序：只按名称，忽略默认标记与活跃时间。
 */
export function compareLabelOrder(aLabel: string, bLabel: string): number {
  return (
    aLabel.localeCompare(bLabel, undefined, { numeric: true, sensitivity: 'base' })
    || aLabel.localeCompare(bLabel)
  );
}

/** 对单个提供商内部的模型做稳定排序：展示名优先，同名时按配置键兜底。 */
export function sortModelsByLabel<T>(
  models: readonly T[],
  getKey: (m: T) => string,
  getLabel: (m: T) => string,
): T[] {
  return [...models].sort((a, b) => {
    const byLabel = compareLabelOrder(getLabel(a), getLabel(b));
    return byLabel !== 0 ? byLabel : compareLabelOrder(getKey(a), getKey(b));
  });
}

/** 对提供商分组做稳定排序：只按账号 id，与默认模型和活跃时间无关。 */
export function sortProviderGroupsByAccountId<
  A extends ActivitySortable & { id: string },
  M extends ActivitySortable,
  G extends ProviderAccountGroup<A, M>,
>(groups: readonly G[]): G[] {
  return [...groups].sort((a, b) => compareLabelOrder(a.account.id, b.account.id));
}

/** 对提供商分组列表排序：选中优先 → 刚好新增（含空提供商）→ 使用频次 → 最近活跃 → 最近添加 → 名称序。 */
export function sortProviderGroups<
  A extends ActivitySortable & { id: string },
  M extends ActivitySortable,
  G extends ProviderAccountGroup<A, M> = ProviderAccountGroup<A, M>,
>(
  groups: readonly G[],
  getModelKey: (m: M) => string,
  activeModelKey?: string | null,
): G[] {
  const cleanActive = activeModelKey?.trim() || null;
  const metrics = new Map<G, { hasSelected: boolean; useCount: number; maxUsed: number; maxCreated: number }>();
  let latestUsedTs = 0;
  for (const g of groups) {
    const hasSelected = cleanActive
      ? g.models.some((m) => getModelKey(m) === cleanActive)
      : g.models.some((m) => Boolean(m.is_default));
    let maxUsed = normTs(g.account.last_used_at);
    let maxCreated = normTs(g.account.created_at);
    let sumModelUses = 0;
    for (const m of g.models) {
      maxUsed = Math.max(maxUsed, normTs(m.last_used_at));
      maxCreated = Math.max(maxCreated, normTs(m.created_at));
      sumModelUses += normCount(m.use_count);
    }
    const useCount = Math.max(normCount(g.account.use_count), sumModelUses);
    latestUsedTs = Math.max(latestUsedTs, maxUsed);
    metrics.set(g, { hasSelected, useCount, maxUsed, maxCreated });
  }

  return [...groups].sort((a, b) => {
    const ma = metrics.get(a)!;
    const mb = metrics.get(b)!;
    return compareActivityOrder(
      ma.hasSelected,
      ma.useCount,
      ma.maxUsed,
      ma.maxCreated,
      a.account.id,
      mb.hasSelected,
      mb.useCount,
      mb.maxUsed,
      mb.maxCreated,
      b.account.id,
      latestUsedTs,
    );
  });
}
