/**
 * 提供商与模型列表的统一排序规则：
 * 1. 包含当前选中模型（或全局默认模型）的项优先；
 * 2. 最近活跃时间（`last_used_at`）降序；
 * 3. 最近添加时间（`created_at`）降序；
 * 4. 名称字典序稳定兜底。
 */

export interface ActivitySortable {
  is_default?: boolean;
  last_used_at?: number | null;
  created_at?: number | null;
}

export interface ProviderAccountGroup<A extends ActivitySortable, M extends ActivitySortable> {
  account: A;
  models: M[];
}

function normTs(ts?: number | null): number {
  return typeof ts === 'number' && Number.isFinite(ts) && ts > 0 ? ts : 0;
}

export function compareActivityOrder(
  aSelected: boolean,
  aUsed: number | null | undefined,
  aCreated: number | null | undefined,
  aLabel: string,
  bSelected: boolean,
  bUsed: number | null | undefined,
  bCreated: number | null | undefined,
  bLabel: string,
): number {
  if (aSelected !== bSelected) return aSelected ? -1 : 1;
  const usedDiff = normTs(bUsed) - normTs(aUsed);
  if (usedDiff !== 0) return usedDiff;
  const createdDiff = normTs(bCreated) - normTs(aCreated);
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
  return [...models].sort((a, b) => {
    const aSelected = cleanActive ? getKey(a) === cleanActive : Boolean(a.is_default);
    const bSelected = cleanActive ? getKey(b) === cleanActive : Boolean(b.is_default);
    return compareActivityOrder(
      aSelected,
      a.last_used_at,
      a.created_at,
      getLabel(a),
      bSelected,
      b.last_used_at,
      b.created_at,
      getLabel(b),
    );
  });
}

/**
 * 管理面板专用的稳定排序：只按名称，忽略默认标记与活跃时间。
 * 模型配置面板里的「设为默认 / 最近使用」不能改变分组与模型的先后，
 * 否则每次激活都会让整组跳到顶部、原来的分组被挤出视野。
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
>(groups: readonly ProviderAccountGroup<A, M>[]): ProviderAccountGroup<A, M>[] {
  return [...groups].sort((a, b) => compareLabelOrder(a.account.id, b.account.id));
}

/** 对提供商分组列表排序：选中模型的提供商优先 → 最近活跃 → 最近添加 → 名称字母序。 */
export function sortProviderGroups<
  A extends ActivitySortable & { id: string },
  M extends ActivitySortable,
>(
  groups: readonly ProviderAccountGroup<A, M>[],
  getModelKey: (m: M) => string,
  activeModelKey?: string | null,
): ProviderAccountGroup<A, M>[] {
  const cleanActive = activeModelKey?.trim() || null;
  const groupMetrics = (g: ProviderAccountGroup<A, M>) => {
    const hasSelected = cleanActive
      ? g.models.some((m) => getModelKey(m) === cleanActive)
      : g.models.some((m) => Boolean(m.is_default));
    let maxUsed = normTs(g.account.last_used_at);
    let maxCreated = normTs(g.account.created_at);
    for (const m of g.models) {
      maxUsed = Math.max(maxUsed, normTs(m.last_used_at));
      maxCreated = Math.max(maxCreated, normTs(m.created_at));
    }
    return { hasSelected, maxUsed, maxCreated };
  };

  return [...groups].sort((a, b) => {
    const ma = groupMetrics(a);
    const mb = groupMetrics(b);
    return compareActivityOrder(
      ma.hasSelected,
      ma.maxUsed,
      ma.maxCreated,
      a.account.id,
      mb.hasSelected,
      mb.maxUsed,
      mb.maxCreated,
      b.account.id,
    );
  });
}
