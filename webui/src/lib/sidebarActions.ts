/**
 * Pure layout-budget and pin-sorting helpers for sidebar project & session rows.
 *
 * Keeps row action visibility responsive: when horizontal space suffices, action
 * icons sit directly on the row; when space shrinks (narrow drawer / small phone /
 * dragged narrow sidebar), lower-priority icons gracefully overflow into the row's
 * three-dots (`⋮`) menu instead of crushing titles or wrapping lines.
 */

export type ProjectOuterAction = 'explorer' | 'copy' | 'new' | 'remove';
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
const PROJECT_ROW_CHROME_PX = 36; // .session-list-body 左右 padding + .project-group-header margin/padding
const PROJECT_FOLDER_ICON_PX = 21; // 15px 图标 + 6px gap
const PROJECT_KEBAB_PX = 24; // 20px 按钮 + 4px gap
const PROJECT_MIN_TITLE_PX = 68;

const SESSION_ROW_CHROME_INDENTED_PX = 49; // 16px body padding + 19px list 缩进 + 14px row padding
const SESSION_ROW_CHROME_FLAT_PX = 30; // recents / search 无嵌套缩进
const SESSION_TIME_PX = 40; // 时间标签 + gap
const SESSION_KEBAB_PX = 22; // 20px 按钮 + 2px gap
const SESSION_STATUS_PX = 16; // 运行转圈 / 完成对勾 + gap
const SESSION_MIN_TITLE_PX = 72;

const PIN_BADGE_PX = 15; // 11px 置顶角标 + 4px gap

/**
 * 项目行外露图标保持从左到右 `[Explorer] [Copy] [+] [Trash]` 顺序（置顶已收进三个点菜单）；
 * 宽度不足时按「新会话 > 复制 > 打开目录 > 移除」优先级尽量保留高频安全操作，
 * 优先把低频/危险操作收进三个点菜单。
 */
const PROJECT_DISPLAY_ORDER: ProjectOuterAction[] = ['explorer', 'copy', 'new', 'remove'];
const PROJECT_KEEP_PRIORITY: ProjectOuterAction[] = ['new', 'copy', 'explorer', 'remove'];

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
