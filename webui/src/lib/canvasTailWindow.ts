/**
 * 轮次对齐的尾窗折叠（对齐 daemon `tail=N` / 旧页分页的边界规则）。
 *
 * 后端 `resolve_page_indices`（crates/jeikcode-daemon/src/lib.rs）的规则：
 * 以消息行数 N 取尾窗，再让起点回退到最近的「用户提问」行（整轮对齐），
 * 保证窗口绝不从一轮问答的中间开始。
 *
 * 前端缓存折叠复用同一套边界：无缓存时窗口由后端切好返回；有全量缓存时
 * 前端用这里的纯函数切出**完全一致**的窗口。两条路径共用同一判据。
 */

export interface TailWindowRowLike {
  role?: string;
  sourceIndex?: number;
  systemEvent?: unknown;
  isSteer?: boolean;
}

export interface TailWindowTurnLike {
  /** 该轮提问在完整 transcript 中的绝对消息下标。 */
  index: number;
}

export interface TailWindowSlice<T> {
  rows: T[];
  /** 窗口首行的绝对下标（server `full_messages` 坐标，即 historyOffset）。 */
  offset: number;
  /** 是否真的发生了折叠（窗口比全量窄）。 */
  folded: boolean;
}

function rowAbsIndex(row: { sourceIndex?: number } | undefined, fallback: number): number {
  const value = row?.sourceIndex;
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

/** 画布行是否为“用户提问”轮次起点（排除系统事件卡与转向卡）。 */
function isVisibleUserQuestion(row: TailWindowRowLike | undefined): boolean {
  if (!row) return false;
  if (row.role !== 'user') return false;
  if (row.systemEvent != null) return false;
  if (row.isSteer === true) return false;
  return true;
}

/**
 * 找到窗口起点在 `rows` 中的数组下标：
 * 1) 服务端大纲优先：取 `turn.index <= 窗口起步绝对下标` 的最后一个 turn；
 * 2) 回退：从窗口起步往前找最近的用户提问行；
 * 3) 都找不到则保持原地（与后端 `turn_start.unwrap_or(offset)` 一致）。
 */
function locateTurnStartIndex<T extends TailWindowRowLike>(
  rows: T[],
  rawStart: number,
  turns?: ReadonlyArray<TailWindowTurnLike> | null,
): number {
  const rawAbs = rowAbsIndex(rows[rawStart], rawStart);
  if (Array.isArray(turns) && turns.length > 0) {
    let turnIndex: number | null = null;
    for (const turn of turns) {
      const idx = turn?.index;
      if (typeof idx !== 'number' || !Number.isFinite(idx)) continue;
      if (idx <= rawAbs && (turnIndex === null || idx > turnIndex)) turnIndex = idx;
    }
    if (turnIndex !== null) {
      for (let i = rawStart; i >= 0; i -= 1) {
        if (rows[i]?.sourceIndex === turnIndex) return i;
      }
      // 大纲下标对应的行可能不在画布内（缓存缺头部）：落在第一个 >= 的行。
      for (let i = 0; i <= rawStart; i += 1) {
        const abs = rows[i]?.sourceIndex;
        if (typeof abs === 'number' && abs >= turnIndex) return i;
      }
    }
  }
  for (let i = rawStart; i >= 0; i -= 1) {
    if (isVisibleUserQuestion(rows[i]!)) return i;
  }
  return rawStart;
}

/**
 * 把全量画布折成默认尾窗（对齐 daemon `tail=N`）。
 *
 * - `rows.length <= maxRows` → 原样返回，`folded=false`；
 * - 否则从 `rows.length - maxRows` 回退到最近的用户提问行，返回该轮起的整段。
 */
export function foldCanvasTailWindow<T extends TailWindowRowLike>(
  rows: T[],
  maxRows: number,
  opts?: { turns?: ReadonlyArray<TailWindowTurnLike> | null },
): TailWindowSlice<T> {
  if (!Array.isArray(rows) || rows.length === 0) {
    return { rows: Array.isArray(rows) ? rows : [], offset: 0, folded: false };
  }
  const total = rows.length;
  const limit = Math.max(1, Math.floor(maxRows) || 1);
  if (total <= limit) {
    return { rows, offset: rowAbsIndex(rows[0], 0), folded: false };
  }
  const rawStart = total - limit;
  const start = locateTurnStartIndex(rows, rawStart, opts?.turns);
  if (start <= 0) {
    return { rows, offset: rowAbsIndex(rows[0], 0), folded: false };
  }
  return {
    rows: rows.slice(start),
    offset: rowAbsIndex(rows[start], start),
    folded: true,
  };
}

/**
 * 向上翻页时的页起点对齐（对齐 daemon `before_seq` / `offset+limit` 分页）：
 * 候选起点落在某一轮中间时，回退到这一轮的提问行，保证一页不把问答劈开。
 * 返回对齐后的绝对下标（服务器 `full_messages` 坐标）。
 */
export function snapOlderPageStart<T extends TailWindowRowLike>(
  fullRows: T[],
  candidateOffset: number,
  opts?: { turns?: ReadonlyArray<TailWindowTurnLike> | null },
): number {
  if (!Array.isArray(fullRows) || fullRows.length === 0) {
    return Math.max(0, candidateOffset);
  }
  const candidate = Math.max(0, Math.floor(candidateOffset));
  if (candidate <= 0) return 0;
  let pos = -1;
  for (let i = 0; i < fullRows.length; i += 1) {
    const abs = fullRows[i]?.sourceIndex;
    if (typeof abs !== 'number' || !Number.isFinite(abs)) continue;
    if (abs <= candidate) pos = i;
    else break;
  }
  if (pos < 0) return candidate;
  const turns = opts?.turns ?? null;
  if (Array.isArray(turns) && turns.length > 0) {
    let turnIndex: number | null = null;
    for (const turn of turns) {
      const idx = turn?.index;
      if (typeof idx !== 'number' || !Number.isFinite(idx)) continue;
      if (idx <= candidate && (turnIndex === null || idx > turnIndex)) turnIndex = idx;
    }
    if (turnIndex !== null) return turnIndex;
  }
  for (let i = pos; i >= 0; i -= 1) {
    if (isVisibleUserQuestion(fullRows[i]!)) {
      const abs = rowAbsIndex(fullRows[i], i);
      if (abs <= candidate) return abs;
    }
  }
  return candidate;
}
