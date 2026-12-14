/**
 * Pure layout-budget and pin-sorting helpers for sidebar project & session rows.
 *
 * Keeps row action visibility responsive: when horizontal space suffices, action
 * icons sit directly on the row; when space shrinks (narrow drawer / small phone /
 * dragged narrow sidebar), lower-priority icons gracefully overflow into the row's
 * three-dots (`⋮`) menu instead of crushing titles or wrapping lines.
 */

export type ProjectOuterAction = 'explorer' | 'copy' | 'new';
export type SessionOuterAction = 'copy' | 'fork';

export interface ProjectActionLayout {
  visible: ProjectOuterAction[];
  overflow: ProjectOuterAction[];
}

export interface SessionActionLayout {
  visible: SessionOuterAction[];
  overflow: SessionOuterAction[];
}

/** 动作槽位视觉尺寸与固定开销预算（单位 px，与 app.css 严格对齐）。 */
const ACTION_BTN_SLOT_PX = 20;
const PROJECT_ROW_CHROME_PX = 54; // .session-list-body 左右 padding + .project-group-header margin/padding + 左侧拖拽把手
const PROJECT_FOLDER_ICON_PX = 21; // 15px 图标 + 6px gap
const PROJECT_KEBAB_PX = 24; // 20px 按钮 + 4px gap
const PROJECT_MIN_TITLE_PX = 64;

const SESSION_ROW_CHROME_INDENTED_PX = 65; // 16px body padding + 19px list 缩进 + 14px row padding + 16px 左侧拖拽把手
const SESSION_ROW_CHROME_FLAT_PX = 46; // recents / search 无嵌套缩进 + 16px 左侧拖拽把手
const SESSION_TIME_PX = 40; // 时间标签 + gap
const SESSION_KEBAB_PX = 22; // 20px 按钮 + 2px gap
const SESSION_STATUS_PX = 16; // 运行转圈 / 完成对勾 + gap
const SESSION_MIN_TITLE_PX = 72;

const PIN_BADGE_PX = 15; // 11px 置顶角标 + 4px gap

/**
 * 项目行外露图标保持从左到右 `[Explorer] [Copy] [+]` 顺序（置顶与从列表移除已收进三个点菜单）；
 * 宽度不足时按「新会话 > 复制 > 打开目录」优先级尽量保留高频安全操作，
 * 避免误触移除按钮并让列表行更整洁。
 */
const PROJECT_DISPLAY_ORDER: ProjectOuterAction[] = ['explorer', 'copy', 'new'];
const PROJECT_KEEP_PRIORITY: ProjectOuterAction[] = ['new', 'copy', 'explorer'];

export function computeVisibleProjectActions(opts: {
  containerWidth: number;
  hasWorkingDir: boolean;
  isPinned: boolean;
}): ProjectActionLayout {
  const candidates = PROJECT_DISPLAY_ORDER.filter((a) => (a === 'explorer' ? opts.hasWorkingDir : true));
  const reserved =
    PROJECT_ROW_CHROME_PX +
    PROJECT_FOLDER_ICON_PX +
    (opts.isPinned ? PIN_BADGE_PX : 0) +
    PROJECT_KEBAB_PX +
    PROJECT_MIN_TITLE_PX;
  const budget = Math.max(0, opts.containerWidth - reserved);
  const maxVisible = Math.floor(budget / ACTION_BTN_SLOT_PX);

  const kept = new Set<ProjectOuterAction>();
  for (const action of PROJECT_KEEP_PRIORITY) {
    if (!candidates.includes(action)) continue;
    if (kept.size < maxVisible) kept.add(action);
  }

  return {
    visible: candidates.filter((a) => kept.has(a)),
    overflow: candidates.filter((a) => !kept.has(a)),
  };
}

/**
 * 会话行外露图标紧跟在时间右侧：`[Copy] [Fork]`（置顶已收进三个点菜单）；
 * 宽度不足时按「复制 > 分叉」保留在外部，其余自动收进三个点菜单。
 */
const SESSION_DISPLAY_ORDER: SessionOuterAction[] = ['copy', 'fork'];
const SESSION_KEEP_PRIORITY: SessionOuterAction[] = ['copy', 'fork'];

export function computeVisibleSessionActions(opts: {
  containerWidth: number;
  canFork: boolean;
  isPinned: boolean;
  hasStatusIndicator: boolean;
  indented?: boolean;
  selectMode?: boolean;
}): SessionActionLayout {
  const candidates = SESSION_DISPLAY_ORDER.filter((a) => (a === 'fork' ? opts.canFork : true));
  if (opts.selectMode) {
    return { visible: [], overflow: [] };
  }
  const chrome = opts.indented === false ? SESSION_ROW_CHROME_FLAT_PX : SESSION_ROW_CHROME_INDENTED_PX;
  const reserved =
    chrome +
    (opts.isPinned ? PIN_BADGE_PX : 0) +
    SESSION_MIN_TITLE_PX +
    SESSION_TIME_PX +
    (opts.hasStatusIndicator ? SESSION_STATUS_PX : 0) +
    SESSION_KEBAB_PX;
  const budget = Math.max(0, opts.containerWidth - reserved);
  const maxVisible = Math.floor(budget / ACTION_BTN_SLOT_PX);

  const kept = new Set<SessionOuterAction>();
  for (const action of SESSION_KEEP_PRIORITY) {
    if (!candidates.includes(action)) continue;
    if (kept.size < maxVisible) kept.add(action);
  }

  return {
    visible: candidates.filter((a) => kept.has(a)),
    overflow: candidates.filter((a) => !kept.has(a)),
  };
}

function toTimestampMs(ts?: number): number {
  if (!ts || !Number.isFinite(ts) || ts <= 0) return 0;
  return ts < 1e11 ? ts * 1000 : ts;
}

/**
 * 项目列表独立置顶排序：
 * - 已置顶项目恒定排在最前，按置顶时间戳倒序（新置顶在前），不受运行态或活跃度影响；
 * - 未置顶项目保持原有「运行中优先 → 活跃时间戳倒序」。
 */
export function sortProjectsWithPins<T extends { hash: string }>(
  projects: T[],
  pinnedProjectsMap: Record<string, number>,
  isRunning: (project: T) => boolean,
  getActivityMs: (project: T) => number,
): T[] {
  return projects.slice().sort((a, b) => {
    const aPin = pinnedProjectsMap[a.hash] ?? 0;
    const bPin = pinnedProjectsMap[b.hash] ?? 0;
    const aPinned = aPin > 0;
    const bPinned = bPin > 0;
    if (aPinned && bPinned) {
      if (aPin !== bPin) return bPin - aPin;
      return a.hash.localeCompare(b.hash);
    }
    if (aPinned !== bPinned) return aPinned ? -1 : 1;

    const ar = isRunning(a) ? 1 : 0;
    const br = isRunning(b) ? 1 : 0;
    if (ar !== br) return br - ar;
    return getActivityMs(b) - getActivityMs(a);
  });
}

/**
 * 会话列表独立置顶排序：
 * - 已置顶会话恒定排在顶部且不受活跃度（running 状态或 updated_at）排序影响，仅按置顶时间倒序；
 * - 未置顶会话保持原有「运行中优先 → 更新/创建时间倒序」。
 */
export function sortSessionsWithPins<
  T extends { id: string; updated_at?: number; created_at?: number },
>(
  sessions: T[],
  pinnedSessionsMap: Record<string, number>,
  activeSet: ReadonlySet<string>,
): T[] {
  return sessions.slice().sort((a, b) => {
    const aPin = pinnedSessionsMap[a.id] ?? 0;
    const bPin = pinnedSessionsMap[b.id] ?? 0;
    const aPinned = aPin > 0;
    const bPinned = bPin > 0;
    if (aPinned && bPinned) {
      if (aPin !== bPin) return bPin - aPin;
      return a.id.localeCompare(b.id);
    }
    if (aPinned !== bPinned) return aPinned ? -1 : 1;

    const aAct = activeSet.has(a.id) ? 1 : 0;
    const bAct = activeSet.has(b.id) ? 1 : 0;
    if (aAct !== bAct) return bAct - aAct;
    const aMs = toTimestampMs(a.updated_at || a.created_at);
    const bMs = toTimestampMs(b.updated_at || b.created_at);
    return bMs - aMs;
  });
}

export type DropPosition = 'before' | 'after';

/**
 * 将「未置顶条目」按固定槽位锁定映射与自然排序合并：
 * - 已锁定的条目固定占据其目标槽位，不随未锁定条目的活跃度（running / updated_at）漂移；
 * - 未锁定的条目保持原有自然顺序填入其余空余槽位。
 */
export function applyLockedSlotOrder<T>(
  naturalItems: T[],
  getId: (item: T) => string,
  lockedSlots: Record<string, number>,
): T[] {
  const n = naturalItems.length;
  if (n <= 1) return naturalItems;

  const lockedEntries: Array<{ item: T; slot: number; naturalIdx: number }> = [];
  const unlocked: T[] = [];
  for (let i = 0; i < n; i += 1) {
    const item = naturalItems[i]!;
    const id = getId(item);
    const slot = lockedSlots[id];
    if (typeof slot === 'number' && Number.isFinite(slot) && slot >= 0) {
      lockedEntries.push({ item, slot: Math.round(slot), naturalIdx: i });
    } else {
      unlocked.push(item);
    }
  }
  if (lockedEntries.length === 0) return naturalItems;

  lockedEntries.sort((a, b) => (a.slot !== b.slot ? a.slot - b.slot : a.naturalIdx - b.naturalIdx));
  const result: Array<T | null> = new Array(n).fill(null);

  for (const entry of lockedEntries) {
    const desired = Math.max(0, Math.min(n - 1, entry.slot));
    let placed = false;
    for (let idx = desired; idx < n; idx += 1) {
      if (result[idx] === null) {
        result[idx] = entry.item;
        placed = true;
        break;
      }
    }
    if (!placed) {
      for (let idx = desired - 1; idx >= 0; idx -= 1) {
        if (result[idx] === null) {
          result[idx] = entry.item;
          break;
        }
      }
    }
  }

  let uIdx = 0;
  for (let i = 0; i < n; i += 1) {
    if (result[i] === null && uIdx < unlocked.length) {
      result[i] = unlocked[uIdx++]!;
    }
  }
  return result as T[];
}

/** 按当前顺序列表同步指定条目及其它已锁定条目的槽位索引，同时保留其它分组的锁定记录。 */
function buildCalibratedLockedSlots(
  orderIds: string[],
  lockedSlots: Record<string, number>,
  ensureLockedId: string,
): Record<string, number> {
  const nextLockedSlots: Record<string, number> = {};
  for (let i = 0; i < orderIds.length; i += 1) {
    const id = orderIds[i]!;
    if (id === ensureLockedId || lockedSlots[id] != null) {
      nextLockedSlots[id] = i;
    }
  }
  for (const [id, slot] of Object.entries(lockedSlots)) {
    if (!(id in nextLockedSlots) && typeof slot === 'number' && Number.isFinite(slot)) {
      nextLockedSlots[id] = slot;
    }
  }
  return nextLockedSlots;
}

/**
 * 单击未置顶条目的拖拽把手时，将其固定在当前所在的未置顶槽位（变为蓝色锁定态）。
 */
export function lockUnpinnedSlotInPlace(
  currentOrderIds: string[],
  lockedSlots: Record<string, number>,
  targetId: string,
): { nextLockedSlots: Record<string, number>; lockedNow: boolean } {
  const idx = currentOrderIds.indexOf(targetId);
  if (idx < 0 || lockedSlots[targetId] != null) {
    return { nextLockedSlots: lockedSlots, lockedNow: false };
  }
  return {
    nextLockedSlots: buildCalibratedLockedSlots(currentOrderIds, lockedSlots, targetId),
    lockedNow: true,
  };
}

/**
 * 拖拽移动未置顶条目并锁定其新位置（对应左侧蓝色三点状态）：
 * - 若拖拽落点未改变位置，返回 `moved: false`（不变蓝、不锁定）；
 * - 若移动到了别的槽位，更新被拖拽条目的锁定槽位，并同步校准其它已锁定条目的视觉槽位。
 */
export function reorderUnpinnedWithSlotLock(
  currentOrderIds: string[],
  lockedSlots: Record<string, number>,
  draggedId: string,
  targetId: string,
  position: DropPosition,
): { nextOrderIds: string[]; nextLockedSlots: Record<string, number>; moved: boolean } {
  const fromIdx = currentOrderIds.indexOf(draggedId);
  const origTargetIdx = currentOrderIds.indexOf(targetId);
  if (fromIdx < 0 || origTargetIdx < 0 || draggedId === targetId) {
    return { nextOrderIds: currentOrderIds, nextLockedSlots: lockedSlots, moved: false };
  }

  const withoutDragged = currentOrderIds.filter((id) => id !== draggedId);
  const tIdx = withoutDragged.indexOf(targetId);
  if (tIdx < 0) {
    return { nextOrderIds: currentOrderIds, nextLockedSlots: lockedSlots, moved: false };
  }
  const insertIdx = position === 'before' ? tIdx : tIdx + 1;
  if (insertIdx === fromIdx) {
    return { nextOrderIds: currentOrderIds, nextLockedSlots: lockedSlots, moved: false };
  }

  const nextOrderIds = withoutDragged.slice();
  nextOrderIds.splice(insertIdx, 0, draggedId);

  return {
    nextOrderIds,
    nextLockedSlots: buildCalibratedLockedSlots(nextOrderIds, lockedSlots, draggedId),
    moved: true,
  };
}

/**
 * 置顶区内部拖拽重排：仅更新置顶区各条目的时间戳顺序（仍保持 `bPin - aPin` 降序）。
 */
export function reorderPinnedTimestampMap(
  currentPinnedIds: string[],
  pinnedMap: Record<string, number>,
  draggedId: string,
  targetId: string,
  position: DropPosition,
  nowMs = Date.now(),
): { nextPinnedMap: Record<string, number>; moved: boolean } {
  const fromIdx = currentPinnedIds.indexOf(draggedId);
  const origTargetIdx = currentPinnedIds.indexOf(targetId);
  if (fromIdx < 0 || origTargetIdx < 0 || draggedId === targetId) {
    return { nextPinnedMap: pinnedMap, moved: false };
  }

  const withoutDragged = currentPinnedIds.filter((id) => id !== draggedId);
  const tIdx = withoutDragged.indexOf(targetId);
  if (tIdx < 0) {
    return { nextPinnedMap: pinnedMap, moved: false };
  }
  const insertIdx = position === 'before' ? tIdx : tIdx + 1;
  if (insertIdx === fromIdx) {
    return { nextPinnedMap: pinnedMap, moved: false };
  }

  const nextIds = withoutDragged.slice();
  nextIds.splice(insertIdx, 0, draggedId);

  const existingMax = Object.values(pinnedMap).reduce((m, v) => (v > m ? v : m), 0);
  const baseTs = Math.max(nowMs, existingMax + nextIds.length);
  const nextPinnedMap: Record<string, number> = { ...pinnedMap };
  for (let i = 0; i < nextIds.length; i += 1) {
    nextPinnedMap[nextIds[i]!] = baseTs - i;
  }
  return { nextPinnedMap, moved: true };
}
