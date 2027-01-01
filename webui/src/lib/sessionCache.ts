/**
 * 会话画布缓存（L1 内存 LRU + L2 IndexedDB）。
 *
 * 四条铁律（与 `refactor-plan/canvas-message-plan-v2.md` 对齐）：
 * 1. **单写者**：只有本模块能写缓存；调用方只提交 patch，不提交整条快照；
 * 2. **版本闸门**：`revision` 只许前进。旧快照永远不能覆盖新快照；
 * 3. **未传即保留，null 才清空**：避免「忘传一个参数就抹掉一整块数据」；
 * 4. **结构版本变更即整条作废**：`CACHE_SCHEMA` 变化时旧条目直接丢弃。
 *
 * 缓存不是画布的副本，而是「某个 revision 下的已提交记录快照」。
 * 瞬态（Working / 在途待办 / 转向卡 / 本地提示）永远不进这里。
 */

import { normalizeCanvas } from './canvas/canvasStore.ts';
import { stripTransientNoticeRows } from './sessionProjection.ts';
import { readStreamCursor } from './streamCursor.ts';

/// 缓存结构版本。任何字段语义 / 坐标系变更都必须 +1：
/// 旧条目会被 `getSessionCache` 视为不兼容并丢弃，由服务端重新水合。
///
/// v7: 引入 `revision` 版本闸门；`undefined` 改为「保留」，只有 `null` 才清空；
///     删除会就地改写 L1 数组的 `appendMessageToSessionCache`。
/// v8: 丢弃被「刷新回放跨 round 重复」污染的旧画布（工具边界之后的思考/正文被重开一份）。
/// v9: 身份唯一化后不再保留无 id 行的文本兜底，旧画布整体作废。
/// v10: 引入 wire `part_rev`；旧画布没有 revision，无法与新 replay 做
///      幂等合并，必须整体作废后由服务端重新水合。
/// v11: 缓存快照附带已应用的 stream `lastSeq`；旧条目没有游标快照，整体作废。
/// v12: 移除空 assistant 占位与画布清洗；旧缓存可能含这些瞬态行，整体作废。
/// v13: 废弃旧版带临时序号伪造的画布。
/// v14: 彻底废弃被因果断层（a e f）污染的历史缓存；反写强制落盘权威切片 offset 与 total。
/// v15: 废弃被「快照已合并正文 + 回放 part_seq 后缀」重复污染的画布；规范块判据改为
///      同一 message_id + kind 只允许一个显示块（见 `resolveDeltaPartIndex`）。
/// v16: 废弃在「display 只有首问 / streaming partial 未投影」时把 promoted/pending
///      steer 提前缓存在 assistant 之前的画布；服务端已改为先投影 inflight tail
///      与当前 streaming partial，再投影 pending/promoted steer。
/// v17: 废弃被 idle standby replay 污染的画布：窗口起点之前的上一轮 assistant
///      终态曾被 held 缓冲释放到时间线末尾（q2 之后出现旧回合 r1stop）。
///      replayFold 已改为在命中窗口开场提问时把 held 段标记为 above-fold。
/// v18: 服务端 `revision` 改由 `mutation_revision` 提供（仅破坏性变更递进），与无损压缩
///      `cache_epoch` 严格隔离；旧缓存条目中按 `cache_epoch` 落盘的较高版本号必须整体作废，
///      避免升级后旧 `revision` 永久卡住写缓存版本闸门。
export const CACHE_SCHEMA = 18;

/** @deprecated 使用 [`CACHE_SCHEMA`]；保留别名仅为兼容既有导入。 */
export const CACHE_DISPLAY_VERSION = CACHE_SCHEMA;

export interface CachedSessionData {
  sessionId: string;
  projectHash: string;
  messages: any[];
  displayVersion?: number;
  /** 后端权威版本（`SessionDetail.revision` / `session_mutated.revision`）。 */
  revision?: number;
  /** Highest stream `seq` already applied when this snapshot was written. */
  lastSeq?: number;
  /** Snapshot provenance: a live snapshot may be a partial in-flight tail. */
  phase?: 'live' | 'terminal';
  /** Operation that produced this snapshot (new daemon). */
  operationId?: string | null;
  todos?: any[] | null;
  /** Server-assigned monotonic revision of `todos` in this snapshot. */
  todoRevision?: number;
  /** Queue snapshot (cards may carry image bytes); never a source of truth. */
  queue?: any[] | null;
  queueRevision?: number;
  turns?: any[] | null;
  tokenUsage?: any | null;
  /** tokenUsage 是否来自一次已提交的压缩；刷新后优先于服务端压缩前的旧 usage。 */
  compacted?: boolean | null;
  historyOffset?: number;
  historyTotal?: number;
  timestamp: number;
  /** Last read/write time; LRU eviction uses this instead of write time. */
  lastAccess?: number;
  /** Approximate stored bytes (UTF-8 JSON payload). */
  size?: number;
  mtime_ms?: number;
  approvalMode?: string | null;
  preferredModel?: string | null;
  reasoningEffort?: string | null;
  thinkingBudget?: number | null;
}

/**
 * 一次缓存写入的补丁。
 *
 * 三个值的语义必须严格区分：
 * - `undefined` → **保持原值**（本次没有这个信息）；
 * - `null`      → **显式清空**（例如回合结束后不再有在途待办）；
 * - 其它值      → 覆盖。
 */
export interface CachePatch {
  messages?: any[] | null;
  revision?: number | null;
  lastSeq?: number | null;
  phase?: 'live' | 'terminal' | null;
  operationId?: string | null;
  todos?: any[] | null;
  todoRevision?: number | null;
  queue?: any[] | null;
  queueRevision?: number | null;
  turns?: any[] | null;
  tokenUsage?: any | null;
  compacted?: boolean | null;
  historyOffset?: number | null;
  historyTotal?: number | null;
  approvalMode?: string | null;
  preferredModel?: string | null;
  reasoningEffort?: string | null;
  thinkingBudget?: number | null;
  mtimeMs?: number | null;
}

/**
 * Drop local-only provisional outline rows that have no matching user message.
 * A queue card or an interrupted steer must never leave a ghost in the rail
 * after refresh; the authoritative server outline or the canvas row restores
 * the title once the input is really persisted.
 */
export function stripUnbackedProvisionalTurns(
  turns: any[] | null | undefined,
  messages: any[] | null | undefined,
): any[] | null {
  if (!Array.isArray(turns)) return turns ?? null;
  const userIds = new Set<string>();
  for (const message of messages ?? []) {
    if (message?.role !== 'user') continue;
    if (typeof message.id === 'string' && message.id) userIds.add(message.id);
    if (typeof message.clientInputId === 'string' && message.clientInputId) {
      userIds.add(message.clientInputId);
    }
  }
  return turns.filter((turn) => (
    turn?.provisional !== true ||
    (typeof turn.id === 'string' && userIds.has(turn.id))
  ));
}

const DB_NAME = 'jeikcode_cache';
const DB_VERSION = 4;
const STORE_SESSIONS = 'sessions';
const STORE_SESSIONS_META = 'sessions_meta';
const STORE_SESSION_CHUNKS = 'session_chunks';
const STORE_FILES = 'files';
const STORE_TREES = 'trees';
const SESSION_CHUNK_SIZE = 48;
/** Skip periodic background writes of a single oversized dirty tail bucket during
 *  active streaming; terminal commits, switch, hide, and unload flush it once. */
const LIVE_CHUNK_FLUSH_MAX_BYTES = 512 * 1024;
const MAX_MEMORY_ENTRIES = 30;
/** L1 memory budget so multi-MB long sessions evict back to IndexedDB instead of bloating renderer RAM. */
const MAX_MEMORY_BYTES = 48 * 1024 * 1024;
/** L2 IndexedDB budget. Keep it well below typical browser quotas. */
const MAX_DB_BYTES = 64 * 1024 * 1024;
const MAX_DB_ENTRIES = 200;
const DB_TARGET_RATIO = 0.8;
let evictionScheduled = false;

// L1 内存 LRU 缓存 (0.00ms 极速响应)
import { recordPerfSpan } from './perfMonitor.ts';

const MAX_FILE_CACHE_ENTRIES = 64;
const MAX_FILE_CACHE_CHARS = 4 * 1024 * 1024;
const MAX_TREE_CACHE_ENTRIES = 64;

const memoryCache = new Map<string, CachedSessionData>();
let memoryCacheBytes = 0;
/** 已见过的最大 revision（按 key）。即使 L1 尚未水合，也能拦住旧快照回写。 */
const knownRevisions = new Map<string, number>();
const fileMemoryCache = new Map<string, string>();
let fileMemoryCacheChars = 0;
const treeMemoryCache = new Map<string, any>();

function setFileMemoryCache(key: string, content: string): void {
  const prev = fileMemoryCache.get(key);
  if (prev !== undefined) {
    fileMemoryCacheChars = Math.max(0, fileMemoryCacheChars - prev.length);
    fileMemoryCache.delete(key);
  }
  if (content.length > MAX_FILE_CACHE_CHARS) return;
  fileMemoryCache.set(key, content);
  fileMemoryCacheChars += content.length;
  while (fileMemoryCache.size > MAX_FILE_CACHE_ENTRIES || fileMemoryCacheChars > MAX_FILE_CACHE_CHARS) {
    const oldest = fileMemoryCache.keys().next().value;
    if (oldest === undefined) break;
    const removed = fileMemoryCache.get(oldest) ?? '';
    fileMemoryCache.delete(oldest);
    fileMemoryCacheChars = Math.max(0, fileMemoryCacheChars - removed.length);
  }
}

function setTreeMemoryCache(key: string, tree: any): void {
  if (treeMemoryCache.has(key)) treeMemoryCache.delete(key);
  treeMemoryCache.set(key, tree);
  while (treeMemoryCache.size > MAX_TREE_CACHE_ENTRIES) {
    const oldest = treeMemoryCache.keys().next().value;
    if (oldest === undefined) break;
    treeMemoryCache.delete(oldest);
  }
}

function makeKey(projectHash: string, sessionId: string): string {
  return `${projectHash}:${sessionId}`;
}

/**
 * 估算缓存体积（仅用于 LRU 预算）。
 *
 * 不再对整条会话做 `JSON.stringify`：带 base64 图片时那会在每一次去抖写上
 * 分配几十 MB 的字符串。这里按结构累加，误差对淘汰策略足够。
 */
function estimateCachedBytes(data: CachedSessionData): number {
  let bytes = 512;
  const messages = Array.isArray(data.messages) ? data.messages : [];
  for (const message of messages) {
    bytes += 96;
    if (typeof message?.content === 'string') bytes += message.content.length * 2;
    const parts = Array.isArray(message?.parts) ? message.parts : [];
    for (const part of parts) {
      if (typeof part?.text === 'string') bytes += part.text.length * 2;
      if (typeof part?.tool?.args === 'string') bytes += part.tool.args.length * 2;
      if (typeof part?.tool?.output === 'string') bytes += part.tool.output.length * 2;
      if (typeof part?.tool?.progress === 'string') bytes += part.tool.progress.length;
    }
    const images = Array.isArray(message?.images) ? message.images : [];
    for (const image of images) {
      bytes += typeof image?.data === 'string' ? image.data.length : 0;
    }
  }
  for (const [key, value] of Object.entries(data)) {
    if (key === 'messages' || key === 'size') continue;
    if (typeof value === 'string') bytes += value.length * 2;
  }
  return bytes;
}

// ============================================================================
// 纯函数：合并与闸门（可直接单测，不依赖 IndexedDB）
// ============================================================================

/**
 * 版本闸门。
 *
 * - `incoming == null`（旧 daemon / 未提供）→ 允许写入：调用方仍可能写入
 *   比已存更新鲜的画布，拒绝会丢数据；此时只依赖 schema 与后续版本纠偏。
 * - `stored == null`（首次写入）→ 允许。
 * - 其余 → `incoming >= stored` 才允许。**绝不允许低版本覆盖高版本。**
 */
export function shouldAcceptCacheWrite(
  stored: number | null | undefined,
  incoming: number | null | undefined,
): boolean {
  if (incoming == null) return true;
  if (stored == null) return true;
  return incoming >= stored;
}

/** 取补丁值：`undefined` 保留 `previous`，`null` 清空，其它覆盖。 */
function pick<T>(patchValue: T | null | undefined, previous: T | undefined): T | undefined {
  if (patchValue === undefined) return previous;
  if (patchValue === null) return undefined;
  return patchValue;
}

/**
 * 把一次 patch 合并到已有快照上。**唯一**的字段合并实现。
 *
 * 与旧实现的区别：`todos` / `tokenUsage` 不再因为调用方没传就被清空；
 * 需要清空时必须显式传 `null`。
 */
export function mergeCachePatch(
  projectHash: string,
  sessionId: string,
  previous: CachedSessionData | undefined,
  patch: CachePatch,
  now = Date.now(),
): CachedSessionData {
  const messages = patch.messages === undefined
    ? (previous?.messages ?? [])
    : patch.messages === null
      ? []
      : patch.messages;
  // 只有本次真正提交了画布 messages（或显式传入 patch.lastSeq）时才采样实时流游标：
  // 仅更新模型/模式元数据（patch.messages === undefined）绝不能把超前的流游标写进旧画布快照，
  // 否则刷新续传会跳过尚未写入 messages 的中间帧（如 steered 气泡）。
  // 同时只有当 patch 未改写 operationId，或新旧 operationId 均存在且严格相等时，才允许继承
  // previous.lastSeq；旧缓存无 operationId 而新 patch 携带 operationId 时绝不能继承旧高水位。
  const nextOperationId = pick(patch.operationId, previous?.operationId);
  const sameOperation =
    patch.operationId === undefined ||
    (patch.operationId !== null && previous?.operationId === patch.operationId);
  let lastSeq: number | undefined;
  if (patch.lastSeq === null) {
    lastSeq = undefined;
  } else {
    const cursorSeq = patch.messages !== undefined ? readStreamCursor(sessionId)?.seq : undefined;
    const seqCandidates = [
      patch.lastSeq,
      sameOperation ? previous?.lastSeq : undefined,
      cursorSeq,
    ].filter((value): value is number => typeof value === 'number' && Number.isFinite(value));
    lastSeq = seqCandidates.length > 0 ? Math.max(...seqCandidates) : undefined;
  }
  const data: CachedSessionData = {
    sessionId,
    projectHash,
    displayVersion: CACHE_SCHEMA,
    messages,
    revision: pick(patch.revision, previous?.revision),
    lastSeq,
    phase: pick(patch.phase, previous?.phase),
    operationId: nextOperationId,
    todos: pick(patch.todos, previous?.todos),
    todoRevision: pick(patch.todoRevision, previous?.todoRevision),
    queue: pick(patch.queue, previous?.queue),
    queueRevision: pick(patch.queueRevision, previous?.queueRevision),
    turns: pick(patch.turns, previous?.turns),
    tokenUsage: pick(patch.tokenUsage, previous?.tokenUsage),
    compacted: pick(patch.compacted, previous?.compacted),
    historyOffset: pick(patch.historyOffset, previous?.historyOffset),
    historyTotal: pick(patch.historyTotal, previous?.historyTotal),
    timestamp: now,
    lastAccess: now,
    mtime_ms: pick(patch.mtimeMs, previous?.mtime_ms),
    approvalMode: pick(patch.approvalMode, previous?.approvalMode),
    preferredModel: pick(patch.preferredModel, previous?.preferredModel),
    reasoningEffort: pick(patch.reasoningEffort, previous?.reasoningEffort),
    thinkingBudget: pick(patch.thinkingBudget, previous?.thinkingBudget),
  };
  data.size = estimateCachedBytes(data);
  return data;
}

// ============================================================================
// L2 持久化（单写者：只有本文件能调用）
// ============================================================================

function persistSessionCacheAccess(projectHash: string, sessionId: string, data: CachedSessionData): void {
  void (async () => {
    const db = await getDB();
    if (!db || !db.objectStoreNames.contains(STORE_SESSIONS_META)) return;
    try {
      const key = makeKey(projectHash, sessionId);
      const tx = db.transaction(STORE_SESSIONS_META, 'readwrite');
      // Only update the tiny metadata index (~80 B) instead of re-reading and
      // re-writing a 38 MB session payload just to bump `lastAccess`.
      tx.objectStore(STORE_SESSIONS_META).put({
        key,
        size: entrySizeBytes(data),
        lastAccess: data.lastAccess ?? Date.now(),
      });
    } catch {
      // best effort: LRU accuracy does not justify surfacing a cache error
    }
  })();
}

const EVICTION_MIN_INTERVAL_MS = 60_000;
let lastEvictionAt = 0;
let evictionInFlight = false;

function scheduleSessionCacheEviction(): void {
  if (evictionScheduled || evictionInFlight) return;
  evictionScheduled = true;
  // Throttle LRU budget sweeps so streaming saves never pile up eviction transactions.
  const elapsed = Date.now() - lastEvictionAt;
  const delayMs = lastEvictionAt === 0 ? 10_000 : Math.max(10_000, EVICTION_MIN_INTERVAL_MS - elapsed);
  const timer = typeof window !== 'undefined' ? window.setTimeout : globalThis.setTimeout;
  timer(() => {
    evictionScheduled = false;
    void evictSessionCacheBudget();
  }, delayMs);
}

async function evictSessionCacheBudget(): Promise<void> {
  if (evictionInFlight) return;
  evictionInFlight = true;
  try {
    await runSessionCacheEviction();
  } finally {
    lastEvictionAt = Date.now();
    evictionInFlight = false;
  }
}

async function runSessionCacheEviction(): Promise<void> {
  const db = await getDB();
  if (!db || !db.objectStoreNames.contains(STORE_SESSIONS_META)) return;
  const entries: Array<{ key: string; size: number; lastAccess: number }> = [];
  try {
    await new Promise<void>((resolve) => {
      // Scan only the tiny `sessions_meta` store (~80 B/row) so eviction NEVER
      // deserializes multi-MB session canvases into the JS heap every 60 seconds.
      const tx = db.transaction(STORE_SESSIONS_META, 'readonly');
      const req = tx.objectStore(STORE_SESSIONS_META).openCursor();
      req.onsuccess = () => {
        const cursor = req.result;
        if (!cursor) {
          resolve();
          return;
        }
        const value = cursor.value as { key?: string; size?: number; lastAccess?: number };
        entries.push({
          key: value.key ?? (cursor.primaryKey as string),
          size: typeof value.size === 'number' && Number.isFinite(value.size) ? value.size : 0,
          lastAccess: typeof value.lastAccess === 'number' ? value.lastAccess : 0,
        });
        cursor.continue();
      };
      req.onerror = () => resolve();
    });
  } catch {
    return;
  }

  let total = entries.reduce((sum, entry) => sum + entry.size, 0);
  if (total <= MAX_DB_BYTES && entries.length <= MAX_DB_ENTRIES) return;

  entries.sort((a, b) => a.lastAccess - b.lastAccess);
  const targetBytes = Math.floor(MAX_DB_BYTES * DB_TARGET_RATIO);
  const targetEntries = Math.floor(MAX_DB_ENTRIES * DB_TARGET_RATIO);
  const deleted: string[] = [];
  const hasChunks = db.objectStoreNames.contains(STORE_SESSION_CHUNKS);
  const tx = db.transaction(
    hasChunks ? [STORE_SESSIONS, STORE_SESSIONS_META, STORE_SESSION_CHUNKS] : [STORE_SESSIONS, STORE_SESSIONS_META],
    'readwrite',
  );
  const store = tx.objectStore(STORE_SESSIONS);
  const metaStore = tx.objectStore(STORE_SESSIONS_META);
  const chunkStore = hasChunks ? tx.objectStore(STORE_SESSION_CHUNKS) : null;
  for (const entry of entries) {
    if (total <= targetBytes && entries.length - deleted.length <= targetEntries) break;
    store.delete(entry.key);
    metaStore.delete(entry.key);
    if (chunkStore) deleteSessionChunksInTx(chunkStore, entry.key);
    deleted.push(entry.key);
    total -= entry.size;
  }
  for (const key of deleted) {
    deleteMemoryEntry(key);
    clearPersistedTracker(key);
    knownRevisions.delete(key);
  }
}

function deleteSessionChunksInTx(chunkStore: IDBObjectStore, sessionKey: string): void {
  if (!chunkStore.indexNames.contains('by_session')) return;
  try {
    const idx = chunkStore.index('by_session');
    const req = idx.openKeyCursor(IDBKeyRange.only(sessionKey));
    req.onsuccess = () => {
      const cursor = req.result;
      if (!cursor) return;
      chunkStore.delete(cursor.primaryKey);
      cursor.continue();
    };
  } catch {
    // best effort cleanup
  }
}

let dbPromise: Promise<IDBDatabase | null> | null = null;

function getDB(): Promise<IDBDatabase | null> {
  if (typeof window === 'undefined' || !window.indexedDB) {
    return Promise.resolve(null);
  }
  if (!dbPromise) {
    dbPromise = new Promise((resolve) => {
      try {
        const req = window.indexedDB.open(DB_NAME, DB_VERSION);
        req.onupgradeneeded = (e) => {
          const db = (e.target as IDBOpenDBRequest).result;
          if (!db.objectStoreNames.contains(STORE_SESSIONS)) {
            db.createObjectStore(STORE_SESSIONS, { keyPath: 'key' });
          }
          if (!db.objectStoreNames.contains(STORE_SESSIONS_META)) {
            db.createObjectStore(STORE_SESSIONS_META, { keyPath: 'key' });
          }
          if (!db.objectStoreNames.contains(STORE_SESSION_CHUNKS)) {
            const chunks = db.createObjectStore(STORE_SESSION_CHUNKS, { keyPath: 'key' });
            chunks.createIndex('by_session', 'sessionKey', { unique: false });
          }
          if (!db.objectStoreNames.contains(STORE_FILES)) {
            db.createObjectStore(STORE_FILES, { keyPath: 'path' });
          }
          if (!db.objectStoreNames.contains(STORE_TREES)) {
            db.createObjectStore(STORE_TREES, { keyPath: 'path' });
          }
        };
        req.onsuccess = () => resolve(req.result);
        req.onerror = () => {
          console.warn('[SessionCache] IndexedDB open failed, falling back to memory only');
          resolve(null);
        };
      } catch {
        resolve(null);
      }
    });
  }
  return dbPromise;
}

// ============================================================================
// L1 读
// ============================================================================

/** 同步快速检查 L1 内存中是否已存在该会话 (0.00ms) */
export function hasMemorySession(projectHash: string, sessionId: string): boolean {
  const key = makeKey(projectHash, sessionId);
  return memoryCache.has(key);
}

/** 同步从 L1 内存获取该会话 (0.00ms) */
export function getMemorySession(projectHash: string, sessionId: string): CachedSessionData | null {
  const key = makeKey(projectHash, sessionId);
  const data = memoryCache.get(key);
  if (data && data.displayVersion === CACHE_SCHEMA) {
    // LRU: 刷新访问顺序
    memoryCache.delete(key);
    memoryCache.set(key, data);
    return data;
  }
  return null;
}

/** 同步取某会话已缓存的版本号（0 = 未知）。 */
export function getMemorySessionRevision(projectHash: string, sessionId: string): number {
  const data = getMemorySession(projectHash, sessionId);
  return typeof data?.revision === 'number' ? data.revision : 0;
}

/** 读取缓存时清理旧版本误持久化的瞬时提示（不改写 DB，下一次保存自然收敛）。 */
function cleanCachedSession(
  data: CachedSessionData | undefined,
): CachedSessionData | undefined {
  if (!data || !Array.isArray(data.messages)) return data;
  const stripped = stripTransientNoticeRows(data.messages);
  let changed = stripped !== data.messages;
  const messages = stripped.map((row: any) => {
    // 旧版把 turn_diagnostic（压缩标记/告警）伪装成 assistant 行。
    // 只有 notice 部件的 assistant 行不是回答，归一化为 system，
    // 否则刷新后仍会以“回答”的身份挂在时间线上。
    if (row?.role !== 'assistant' || !Array.isArray(row.parts) || row.parts.length === 0) {
      return row;
    }
    const onlyNotices = row.parts.every(
      (part: any) => part?.kind === 'notice' || part?.kind === 'rate_limited',
    );
    if (!onlyNotices) return row;
    changed = true;
    return { ...row, role: 'system' };
  });
  return changed ? { ...data, messages } : data;
}

/**
 * 异步获取会话缓存：优先 L1 内存，次选 L2 IndexedDB (1~3ms)
 * 当 projectHash 未知时（如冷启动首帧），自动按 sessionId 检索，实现真正的 0ms 离线秒出。
 */
export async function getSessionCache(
  projectHash: string,
  sessionId: string,
  opts?: { preferPersisted?: boolean },
): Promise<CachedSessionData | null> {
  if (!opts?.preferPersisted) {
    if (projectHash) {
      const mem = getMemorySession(projectHash, sessionId);
      if (mem) return cleanCachedSession(mem) ?? null;
    } else {
      for (const data of memoryCache.values()) {
        if (data.sessionId === sessionId && data.displayVersion === CACHE_SCHEMA) {
          return cleanCachedSession(data) ?? null;
        }
      }
    }
  }

  const db = await getDB();
  if (!db) return null;

  return new Promise((resolve) => {
    const finishLoaded = (raw: (CachedSessionData & { key?: string; chunkBuckets?: number[] }) | undefined, keyHint?: string) => {
      if (!raw || raw.displayVersion !== CACHE_SCHEMA) {
        resolve(null);
        return;
      }
      const key = raw.key ?? keyHint ?? makeKey(raw.projectHash, raw.sessionId);
      const finalize = (messages: any[], seedChunks: boolean) => {
        const merged: CachedSessionData = { ...raw, messages };
        const result = cleanCachedSession(merged);
        if (!result || !Array.isArray(result.messages)) {
          resolve(null);
          return;
        }
        result.lastAccess = Date.now();
        if (typeof result.size !== 'number') result.size = estimateCachedBytes(result);
        if (typeof result.revision === 'number') knownRevisions.set(key, result.revision);
        if (seedChunks && result.messages === merged.messages) {
          const offset = result.historyOffset ?? 0;
          const built = buildSessionChunks(result.messages, offset);
          seedPersistedTracker(key, result.messages, offset, built);
        }
        setMemorySession(result.projectHash, result.sessionId, result);
        persistSessionCacheAccess(result.projectHash, result.sessionId, result);
        resolve(result);
      };
      // Legacy pre-v4 monolithic row: read directly and migrate lazily on next write.
      if (Array.isArray(raw.messages)) {
        finalize(raw.messages, false);
        return;
      }
      if (!Array.isArray(raw.chunkBuckets) || !db.objectStoreNames.contains(STORE_SESSION_CHUNKS)) {
        resolve(null);
        return;
      }
      if (raw.chunkBuckets.length === 0) {
        finalize([], true);
        return;
      }
      try {
        const cTx = db.transaction(STORE_SESSION_CHUNKS, 'readonly');
        const cStore = cTx.objectStore(STORE_SESSION_CHUNKS);
        if (!cStore.indexNames.contains('by_session')) {
          resolve(null);
          return;
        }
        const cReq = cStore.index('by_session').getAll(IDBKeyRange.only(key));
        cReq.onsuccess = () => {
          const rows = (cReq.result as Array<{ bucket: number; messages: any[] }> | undefined) ?? [];
          rows.sort((a, b) => a.bucket - b.bucket);
          const assembled: any[] = [];
          for (const row of rows) {
            if (Array.isArray(row?.messages)) {
              for (const m of row.messages) assembled.push(m);
            }
          }
          finalize(assembled, true);
        };
        cReq.onerror = () => resolve(null);
      } catch {
        resolve(null);
      }
    };

    try {
      const tx = db.transaction(STORE_SESSIONS, 'readonly');
      const store = tx.objectStore(STORE_SESSIONS);
      if (projectHash) {
        const key = makeKey(projectHash, sessionId);
        const req = store.get(key);
        req.onsuccess = () => finishLoaded(req.result as any, key);
        req.onerror = () => resolve(null);
      } else {
        const req = store.openCursor();
        req.onsuccess = () => {
          const cursor = req.result;
          if (cursor) {
            const candidate = cursor.value as CachedSessionData & { key?: string; chunkBuckets?: number[] };
            if (
              candidate &&
              candidate.sessionId === sessionId &&
              candidate.displayVersion === CACHE_SCHEMA &&
              (Array.isArray(candidate.messages) || Array.isArray(candidate.chunkBuckets))
            ) {
              finishLoaded(candidate, candidate.key ?? (cursor.primaryKey as string));
              return;
            }
            cursor.continue();
          } else {
            resolve(null);
          }
        };
        req.onerror = () => resolve(null);
      }
    } catch {
      resolve(null);
    }
  });
}

function entrySizeBytes(data: CachedSessionData): number {
  return typeof data.size === 'number' && Number.isFinite(data.size) && data.size >= 0
    ? data.size
    : estimateCachedBytes(data);
}

function deleteMemoryEntry(key: string): void {
  const existing = memoryCache.get(key);
  if (!existing) return;
  memoryCache.delete(key);
  memoryCacheBytes = Math.max(0, memoryCacheBytes - entrySizeBytes(existing));
}

function setMemorySession(projectHash: string, sessionId: string, data: CachedSessionData): void {
  const key = makeKey(projectHash, sessionId);
  const size = entrySizeBytes(data);
  if (typeof data.size !== 'number') data.size = size;
  if (memoryCache.has(key)) {
    deleteMemoryEntry(key);
  }
  memoryCache.set(key, data);
  memoryCacheBytes += size;
  // Always keep at least the newest entry warm even if one giant session exceeds MAX_MEMORY_BYTES.
  while (
    memoryCache.size > MAX_MEMORY_ENTRIES ||
    (memoryCache.size > 1 && memoryCacheBytes > MAX_MEMORY_BYTES)
  ) {
    const oldestKey = memoryCache.keys().next().value;
    if (!oldestKey) break;
    deleteMemoryEntry(oldestKey);
  }
}

// ============================================================================
// 分块增量落盘（元数据分离 + 48 条不可变历史块，彻底消除 400x 写放大）
// ============================================================================

export interface SessionChunk {
  bucket: number;
  messages: any[];
  sig: string;
  bytes: number;
}

const persistedChunkSigs = new Map<string, Map<number, string>>();
const persistedMessageRefs = new Map<string, any[]>();
const persistedOffsets = new Map<string, number>();

function clearPersistedTracker(key: string): void {
  persistedChunkSigs.delete(key);
  persistedMessageRefs.delete(key);
  persistedOffsets.delete(key);
}

function seedPersistedTracker(
  key: string,
  messages: any[],
  offset: number,
  chunks: SessionChunk[],
): void {
  const sigs = new Map<number, string>();
  for (const c of chunks) sigs.set(c.bucket, c.sig);
  persistedChunkSigs.set(key, sigs);
  persistedMessageRefs.set(key, messages);
  persistedOffsets.set(key, offset);
}

function hashStep(h: number, v: number): number {
  return Math.imul(h ^ (v | 0), 0x01000193) >>> 0;
}

function hashStr(h: number, s: string): number {
  let acc = hashStep(h, s.length);
  if (s.length <= 64) {
    for (let i = 0; i < s.length; i++) acc = hashStep(acc, s.charCodeAt(i));
    return acc;
  }
  for (let i = 0; i < 32; i++) acc = hashStep(acc, s.charCodeAt(i));
  for (let i = s.length - 32; i < s.length; i++) acc = hashStep(acc, s.charCodeAt(i));
  return acc;
}

function estimateMessageBytes(message: any): number {
  let bytes = 96;
  if (typeof message?.content === 'string') bytes += message.content.length * 2;
  const parts = Array.isArray(message?.parts) ? message.parts : [];
  for (const part of parts) {
    if (typeof part?.text === 'string') bytes += part.text.length * 2;
    if (typeof part?.tool?.args === 'string') bytes += part.tool.args.length * 2;
    if (typeof part?.tool?.output === 'string') bytes += part.tool.output.length * 2;
    if (typeof part?.tool?.progress === 'string') bytes += part.tool.progress.length;
  }
  const images = Array.isArray(message?.images) ? message.images : [];
  for (const image of images) {
    bytes += typeof image?.data === 'string' ? image.data.length : 0;
  }
  return bytes;
}

/**
 * Partition `messages` into fixed `SESSION_CHUNK_SIZE`-row buckets anchored on
 * absolute timeline index (`historyOffset + i`). Prepending an older page shifts
 * `historyOffset` by `-48` while keeping every already-seen bucket's index and
 * signature identical, so scrolled history is written once and never rewritten.
 */
export function buildSessionChunks(messages: any[], historyOffset = 0): SessionChunk[] {
  const base = Number.isFinite(historyOffset) && historyOffset > 0 ? Math.floor(historyOffset) : 0;
  const groups = new Map<number, any[]>();
  for (let i = 0; i < messages.length; i++) {
    const bucket = Math.floor((base + i) / SESSION_CHUNK_SIZE);
    let list = groups.get(bucket);
    if (!list) {
      list = [];
      groups.set(bucket, list);
    }
    list.push(messages[i]);
  }
  const out: SessionChunk[] = [];
  for (const [bucket, list] of groups) {
    let h1 = 0x811c9dc5;
    let h2 = 0x9e3779b9;
    let bytes = 0;
    for (const msg of list) {
      bytes += estimateMessageBytes(msg);
      if (typeof msg?.id === 'string') h1 = hashStr(h1, msg.id);
      if (typeof msg?.role === 'string') h2 = hashStr(h2, msg.role);
      if (typeof msg?.status === 'string') h2 = hashStr(h2, msg.status);
      if (typeof msg?.content === 'string') {
        h1 = hashStr(h1, msg.content);
        h2 = hashStep(h2, msg.content.length);
      }
      if (typeof msg?.elapsed_ms === 'number') h2 = hashStep(h2, msg.elapsed_ms);
      if (typeof msg?.timestamp === 'number') h1 = hashStep(h1, msg.timestamp);
      const parts = Array.isArray(msg?.parts) ? msg.parts : [];
      h1 = hashStep(h1, parts.length);
      for (const p of parts) {
        if (typeof p?.kind === 'string') h1 = hashStr(h1, p.kind);
        if (typeof p?.type === 'string') h1 = hashStr(h1, p.type);
        if (typeof p?.part_rev === 'number') h2 = hashStep(h2, p.part_rev);
        if (typeof p?.text === 'string') {
          h1 = hashStr(h1, p.text);
          h2 = hashStep(h2, p.text.length);
        }
        const tool = p?.tool;
        if (tool) {
          if (typeof tool.id === 'string') h1 = hashStr(h1, tool.id);
          if (typeof tool.status === 'string') h2 = hashStr(h2, tool.status);
          if (typeof tool.args === 'string') h1 = hashStr(h1, tool.args);
          if (typeof tool.output === 'string') h1 = hashStr(h1, tool.output);
          if (typeof tool.progress === 'string') h2 = hashStep(h2, tool.progress.length);
        }
      }
      const images = Array.isArray(msg?.images) ? msg.images : [];
      h2 = hashStep(h2, images.length);
    }
    out.push({
      bucket,
      messages: list,
      sig: `${list.length}:${h1.toString(16)}:${h2.toString(16)}`,
      bytes,
    });
  }
  out.sort((a, b) => a.bucket - b.bucket);
  return out;
}

export function diffSessionChunks(
  prevSigs: Map<number, string> | undefined,
  nextChunks: SessionChunk[],
): { dirty: SessionChunk[]; removedBuckets: number[]; dirtyBytes: number } {
  const dirty: SessionChunk[] = [];
  let dirtyBytes = 0;
  const nextSet = new Set<number>();
  for (const c of nextChunks) {
    nextSet.add(c.bucket);
    if (prevSigs?.get(c.bucket) !== c.sig) {
      dirty.push(c);
      dirtyBytes += c.bytes;
    }
  }
  const removedBuckets: number[] = [];
  if (prevSigs) {
    for (const bucket of prevSigs.keys()) {
      if (!nextSet.has(bucket)) removedBuckets.push(bucket);
    }
  }
  return { dirty, removedBuckets, dirtyBytes };
}

async function persistEntry(
  entry: CachedSessionData,
  allowLargeLiveChunk: boolean,
): Promise<{ wroteBytes: number; dirtyChunks: number; skippedLargeLive: boolean }> {
  const db = await getDB();
  if (!db) return { wroteBytes: 0, dirtyChunks: 0, skippedLargeLive: false };
  try {
    const key = makeKey(entry.projectHash, entry.sessionId);
    const hasMeta = db.objectStoreNames.contains(STORE_SESSIONS_META);
    const hasChunks = db.objectStoreNames.contains(STORE_SESSION_CHUNKS);
    const offset = entry.historyOffset ?? 0;
    const sameMessages =
      hasChunks &&
      persistedMessageRefs.get(key) === entry.messages &&
      persistedOffsets.get(key) === offset &&
      persistedChunkSigs.has(key);

    const { messages: _omitMessages, ...headerFields } = entry;
    const sizeBytes = entrySizeBytes(entry);
    const lastAccess = entry.lastAccess ?? entry.timestamp ?? Date.now();

    if (sameMessages) {
      // Metadata-only update (~480 B): NEVER re-clone or rewrite the message canvas.
      const prevSigs = persistedChunkSigs.get(key)!;
      const chunkBuckets = [...prevSigs.keys()].sort((a, b) => a - b);
      const tx = db.transaction(
        hasMeta ? [STORE_SESSIONS, STORE_SESSIONS_META] : [STORE_SESSIONS],
        'readwrite',
      );
      tx.objectStore(STORE_SESSIONS).put({
        key,
        ...headerFields,
        chunkBuckets,
        messageCount: entry.messages.length,
      });
      if (hasMeta) {
        tx.objectStore(STORE_SESSIONS_META).put({ key, size: sizeBytes, lastAccess });
      }
      return { wroteBytes: 512, dirtyChunks: 0, skippedLargeLive: false };
    }

    if (!hasChunks) {
      // Fallback only if IndexedDB failed upgrade.
      const tx = db.transaction(
        hasMeta ? [STORE_SESSIONS, STORE_SESSIONS_META] : [STORE_SESSIONS],
        'readwrite',
      );
      tx.objectStore(STORE_SESSIONS).put({ key, ...entry });
      if (hasMeta) {
        tx.objectStore(STORE_SESSIONS_META).put({ key, size: sizeBytes, lastAccess });
      }
      scheduleSessionCacheEviction();
      return { wroteBytes: sizeBytes, dirtyChunks: 1, skippedLargeLive: false };
    }

    const chunks = buildSessionChunks(entry.messages, offset);
    const prevSigs = persistedChunkSigs.get(key);
    const { dirty, removedBuckets, dirtyBytes } = diffSessionChunks(prevSigs, chunks);

    if (
      !allowLargeLiveChunk &&
      entry.phase === 'live' &&
      dirtyBytes > LIVE_CHUNK_FLUSH_MAX_BYTES
    ) {
      // Defer giant active tail bucket until terminal/switch/hide/unload while
      // leaving the entry queued so it never gets dropped.
      return { wroteBytes: 0, dirtyChunks: 0, skippedLargeLive: true };
    }

    const stores = [STORE_SESSIONS, STORE_SESSION_CHUNKS];
    if (hasMeta) stores.push(STORE_SESSIONS_META);
    const tx = db.transaction(stores, 'readwrite');
    const cStore = tx.objectStore(STORE_SESSION_CHUNKS);
    for (const c of dirty) {
      cStore.put({
        key: `${key}#${c.bucket}`,
        sessionKey: key,
        bucket: c.bucket,
        messages: c.messages,
      });
    }
    for (const b of removedBuckets) {
      cStore.delete(`${key}#${b}`);
    }
    tx.objectStore(STORE_SESSIONS).put({
      key,
      ...headerFields,
      chunkBuckets: chunks.map((c) => c.bucket),
      messageCount: entry.messages.length,
    });
    if (hasMeta) {
      tx.objectStore(STORE_SESSIONS_META).put({ key, size: sizeBytes, lastAccess });
    }
    seedPersistedTracker(key, entry.messages, offset, chunks);
    scheduleSessionCacheEviction();
    return {
      wroteBytes: dirtyBytes + 512,
      dirtyChunks: dirty.length,
      skippedLargeLive: false,
    };
  } catch (err) {
    console.warn('[SessionCache] Failed to write to IndexedDB:', err);
    return { wroteBytes: 0, dirtyChunks: 0, skippedLargeLive: false };
  }
}

/**
 * 弱网/流式期间的 L2 写入合并（#7）。
 *
 * 流式每个 token 批次都提交画布时，逐次 `IndexedDB.put` 会把主线程写入与
 * 结构化克隆开销叠加在渲染上。这里把同一会话的多次提交合并成一次，并在
 * `requestIdleCallback`（无则 setTimeout）里落盘：
 * - 同一 key 只保留最后一次（画布是快照，旧版本无意义）；
 * - 页面隐藏/卸载前强制冲刷（flushPendingPersist），绝不丢最后状态。
 */
const PERSIST_MIN_INTERVAL_MS = 12_000;
const pendingPersist = new Map<string, CachedSessionData>();
let persistScheduled = false;
let persistTimer: ReturnType<typeof setTimeout> | null = null;
let lastPersistAt = 0;

function clearScheduledPersist(): void {
  if (persistTimer !== null) {
    const clear = typeof window !== 'undefined' ? window.clearTimeout : globalThis.clearTimeout;
    clear(persistTimer);
    persistTimer = null;
  }
  persistScheduled = false;
}

function scheduleFlush(): void {
  if (persistScheduled) return;
  persistScheduled = true;
  const runIdle = () => {
    persistTimer = null;
    persistScheduled = false;
    void flushPendingPersist(false);
  };
  const enqueueIdle = () => {
    const ric = (globalThis as { requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number })
      .requestIdleCallback;
    if (typeof ric === 'function') {
      persistTimer = null;
      ric(runIdle, { timeout: 1200 });
    } else {
      const setT = typeof window !== 'undefined' ? window.setTimeout : globalThis.setTimeout;
      persistTimer = setT(runIdle, 60);
    }
  };
  const elapsed = Date.now() - lastPersistAt;
  if (lastPersistAt === 0 || elapsed >= PERSIST_MIN_INTERVAL_MS) {
    enqueueIdle();
    return;
  }
  // Throttle multi-MB streaming snapshots so IndexedDB structured clones run at
  // most once every few seconds; switch/hide/unload still flushes immediately.
  const setT = typeof window !== 'undefined' ? window.setTimeout : globalThis.setTimeout;
  persistTimer = setT(enqueueIdle, PERSIST_MIN_INTERVAL_MS - elapsed);
}

/** 立即把所有待落盘条目写入 L2（页面隐藏/切会话/卸载前调用）。 */
export async function flushPendingPersist(allowLargeLiveChunk = true): Promise<void> {
  clearScheduledPersist();
  if (pendingPersist.size === 0) return;
  const entries = [...pendingPersist.entries()];
  pendingPersist.clear();
  lastPersistAt = Date.now();
  for (const [key, entry] of entries) {
    const t0 = typeof performance !== 'undefined' ? performance.now() : 0;
    const res = await persistEntry(entry, allowLargeLiveChunk);
    if (res.skippedLargeLive) {
      if (!pendingPersist.has(key)) pendingPersist.set(key, entry);
      continue;
    }
    if (t0 > 0 && res.wroteBytes > 0) {
      recordPerfSpan(
        'idb_persist',
        performance.now() - t0,
        res.wroteBytes,
        `${entry.sessionId.slice(0, 8)}:${res.dirtyChunks}chk/${entry.messages?.length ?? 0}rows`,
      );
    }
  }
}

/** 延后落盘的入口：同 key 覆盖，idle 时按不可变分块增量落盘，元数据变化绝不重写旧消息块。 */
function queuePersist(entry: CachedSessionData): void {
  const key = makeKey(entry.projectHash, entry.sessionId);
  pendingPersist.set(key, entry);
  scheduleFlush();
}

/**
 * 提交一次缓存 patch（**唯一**写入口）。
 *
 * 同步更新 L1，异步落 L2。返回是否真的写入（版本闸门拒绝时返回 false）。
 * 调用方必须先有 `projectHash` 与 `sessionId`，**不得**在 await 之后再读
 * “当前会话 id”来决定写谁。
 */
export function writeSessionCache(
  projectHash: string,
  sessionId: string,
  patch: CachePatch,
): boolean {
  if (!projectHash || !sessionId) return false;
  const key = makeKey(projectHash, sessionId);
  const previous = memoryCache.get(key);
  const storedRevision = previous?.revision ?? knownRevisions.get(key);
  if (!shouldAcceptCacheWrite(storedRevision, patch.revision)) return false;
  // 单写者兼最后一道幂等闸门：落盘前按 id 归一，任何调用点都不可能把
  // 同一条消息写成两份（旧缓存条目已由 schema v7 丢弃）。
  const normalizedPatch = Array.isArray(patch.messages)
    ? { ...patch, messages: normalizeCanvas(patch.messages) }
    : patch;
  const next = mergeCachePatch(projectHash, sessionId, previous, normalizedPatch);
  const outline = stripUnbackedProvisionalTurns(next.turns, next.messages);
  if (outline !== next.turns) {
    next.turns = outline ?? undefined;
    next.size = estimateCachedBytes(next);
  }
  if (typeof next.revision === 'number') knownRevisions.set(key, next.revision);
  setMemorySession(projectHash, sessionId, next);
  queuePersist(next);
  return true;
}

/**
 * 生产代码唯一的画布缓存提交边界。组件与事件处理只调用它；底层
 * `writeSessionCache` 仅保留给存储层单测与 meta patch。
 */
export function commitCanvasCache(
  projectHash: string,
  sessionId: string,
  patch: CachePatch,
): boolean {
  // 瞬时通知（notice / rate_limited）绝不进缓存：它们属于“当前轮次的反馈”，
  // 一旦随快照落盘，后续每一轮都会把新回答排在它后面（用户看到提示粘在所有
  // 回答下面）。需要时由当前轮自己的事件重新生成。
  const cleaned = Array.isArray(patch.messages)
    ? { ...patch, messages: stripTransientNoticeRows(patch.messages) }
    : patch;
  return writeSessionCache(projectHash, sessionId, cleaned);
}

/**
 * 就地更新会话缓存中的「会话级配置」字段（模型 / 模式 / 强度），不触碰消息画布。
 *
 * 用于下拉框一行变更就立即落库：即使随后切走会话或刷新，也不会被另一会话的
 * 选择或全局默认值覆盖。若尚无缓存条目则静默跳过（首屏拉取会补全）。
 */
export function updateSessionCacheMeta(
  projectHash: string,
  sessionId: string,
  patch: {
    approvalMode?: string | null;
    preferredModel?: string | null;
    reasoningEffort?: string | null;
    thinkingBudget?: number | null;
  },
): void {
  if (!projectHash || !sessionId) return;
  const key = makeKey(projectHash, sessionId);
  if (!memoryCache.has(key)) return;
  writeSessionCache(projectHash, sessionId, patch);
}

/**
 * 删除某会话的本地缓存（L1 内存 + L2 IndexedDB）。
 *
 * 会话被删除（本端操作或跨实例推送）后必须立即失效：否则侧栏/正文一旦
 * 再次读到旧缓存，幽灵会话就会复活到下一次冷启动重拉为止。
 */
export async function deleteSessionCache(
  projectHash: string,
  sessionId: string,
): Promise<void> {
  const key = makeKey(projectHash, sessionId);
  deleteMemoryEntry(key);
  pendingPersist.delete(key);
  clearPersistedTracker(key);
  knownRevisions.delete(key);
  const db = await getDB();
  if (!db) return;
  try {
    const stores = [STORE_SESSIONS, STORE_SESSIONS_META, STORE_SESSION_CHUNKS].filter((name) =>
      db.objectStoreNames.contains(name)
    );
    if (stores.length === 0) return;
    const tx = db.transaction(stores, 'readwrite');
    if (db.objectStoreNames.contains(STORE_SESSIONS)) {
      tx.objectStore(STORE_SESSIONS).delete(key);
    }
    if (db.objectStoreNames.contains(STORE_SESSIONS_META)) {
      tx.objectStore(STORE_SESSIONS_META).delete(key);
    }
    if (db.objectStoreNames.contains(STORE_SESSION_CHUNKS)) {
      deleteSessionChunksInTx(tx.objectStore(STORE_SESSION_CHUNKS), key);
    }
  } catch (err) {
    console.warn('[SessionCache] Failed to delete from IndexedDB:', err);
  }
}

/**
 * Ctrl + F5 强制清理：一网打尽清空所有 L1 内存与 L2 IndexedDB 缓存
 */
export async function clearAllSessionCache(): Promise<void> {
  clearScheduledPersist();
  pendingPersist.clear();
  persistedChunkSigs.clear();
  persistedMessageRefs.clear();
  persistedOffsets.clear();
  lastPersistAt = 0;
  memoryCache.clear();
  memoryCacheBytes = 0;
  knownRevisions.clear();
  fileMemoryCache.clear();
  fileMemoryCacheChars = 0;
  treeMemoryCache.clear();
  const db = await getDB();
  if (!db) return;
  try {
    const stores = [
      STORE_SESSIONS,
      STORE_SESSIONS_META,
      STORE_SESSION_CHUNKS,
      STORE_FILES,
      STORE_TREES,
    ].filter((name) => db.objectStoreNames.contains(name));
    if (stores.length === 0) return;
    const tx = db.transaction(stores, 'readwrite');
    for (const name of stores) {
      tx.objectStore(name).clear();
    }
  } catch {
    // 忽略清空错误
  }
}

// ==================== 文件内容与目录树 IndexedDB 缓存 (打破 5MB 限制) ====================

/**
 * 异步获取文件内容缓存：优先 L1 内存，次选 L2 IndexedDB (1~2ms 极速直出)
 */
export async function getCachedFileContent(path: string): Promise<string | null> {
  const norm = path.replace(/\\/g, '/');
  if (fileMemoryCache.has(norm)) return fileMemoryCache.get(norm)!;

  const db = await getDB();
  if (!db || !db.objectStoreNames.contains(STORE_FILES)) return null;

  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE_FILES, 'readonly');
      const store = tx.objectStore(STORE_FILES);
      const req = store.get(norm);
      req.onsuccess = () => {
        const res = req.result;
        if (res && typeof res.content === 'string') {
          setFileMemoryCache(norm, res.content);
          resolve(res.content);
        } else {
          resolve(null);
        }
      };
      req.onerror = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
}

/**
 * 同步将文件内容写入 L1 内存并异步持久化至 L2 IndexedDB
 */
export async function saveCachedFileContent(path: string, content: string): Promise<void> {
  const norm = path.replace(/\\/g, '/');
  setFileMemoryCache(norm, content);

  const db = await getDB();
  if (!db || !db.objectStoreNames.contains(STORE_FILES)) return;

  try {
    const tx = db.transaction(STORE_FILES, 'readwrite');
    const store = tx.objectStore(STORE_FILES);
    store.put({ path: norm, content, timestamp: Date.now() });
  } catch {}
}

/**
 * 获取目录树缓存（L1 内存 + L2 IndexedDB，彻底解除 sessionStorage 5MB 限制）
 */
export async function getCachedDirectoryTree<T = any>(path: string): Promise<T | null> {
  const norm = (path || 'root').replace(/\\/g, '/');
  if (treeMemoryCache.has(norm)) return treeMemoryCache.get(norm) as T;

  const db = await getDB();
  if (!db || !db.objectStoreNames.contains(STORE_TREES)) return null;

  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE_TREES, 'readonly');
      const store = tx.objectStore(STORE_TREES);
      const req = store.get(norm);
      req.onsuccess = () => {
        const res = req.result;
        if (res && res.tree) {
          setTreeMemoryCache(norm, res.tree);
          resolve(res.tree as T);
        } else {
          resolve(null);
        }
      };
      req.onerror = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
}

/**
 * 持久化目录树快照至 L1 内存与 L2 IndexedDB
 */
export async function saveCachedDirectoryTree(path: string, tree: any): Promise<void> {
  const norm = (path || 'root').replace(/\\/g, '/');
  setTreeMemoryCache(norm, tree);

  const db = await getDB();
  if (!db || !db.objectStoreNames.contains(STORE_TREES)) return;

  try {
    const tx = db.transaction(STORE_TREES, 'readwrite');
    const store = tx.objectStore(STORE_TREES);
    store.put({ path: norm, tree, timestamp: Date.now() });
  } catch {}
}

/** Read-only L1 memory occupancy snapshot for opt-in `perfMonitor`. */
export function getSessionCacheStats(): Record<string, unknown> {
  let fileCacheChars = 0;
  for (const content of fileMemoryCache.values()) {
    fileCacheChars += content.length;
  }
  const topSessions = [...memoryCache.values()]
    .map((entry) => ({
      sid: entry.sessionId.slice(0, 8),
      rows: entry.messages?.length ?? 0,
      bytes: entrySizeBytes(entry),
      phase: entry.phase ?? 'unknown',
    }))
    .sort((a, b) => b.bytes - a.bytes)
    .slice(0, 8);
  return {
    memory_entries: memoryCache.size,
    memory_bytes: memoryCacheBytes,
    known_revisions: knownRevisions.size,
    pending_persist: pendingPersist.size,
    file_cache_entries: fileMemoryCache.size,
    file_cache_chars: fileCacheChars,
    tree_cache_entries: treeMemoryCache.size,
    top_sessions: topSessions,
  };
}
