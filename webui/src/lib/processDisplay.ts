/**
 * Pure frontend View Projection for "Key Details" vs "Full Process" mode.
 *
 * Strictly read-only over `CanvasRecord[]`: never mutates session history,
 * wire events, `origIdx` indices, or search/anchor identities.
 */

import type { SystemEventMeta } from '../api.ts';
import type { CanvasRecord } from './canvas/records.ts';
import { textMatchesSearch, toolMatchesSearch } from './canvasSearch.ts';
import { subtasksFromTaskArgs } from './subtasks.ts';
import type { TodoItem } from './todos.ts';
import {
  compactToolDisplay,
  computeToolDiffStats,
  formatToolDetail,
  isViewOnlyShellDiff,
  isWritingTool,
  toolRendersAsDiff,
} from './toolDisplay.ts';
import type { MsgPart, ToolRow } from './toolRows.ts';

export type ProcessCategory =
  | 'thinking'
  | 'read'
  | 'read_image'
  | 'search'
  | 'edit'
  | 'write'
  | 'commands'
  | 'web_search'
  | 'web_fetch'
  | 'subagents'
  | 'plan'
  | 'questions'
  | 'tools';

export type ProcessItem =
  | { kind: 'reasoning'; key: string; text: string; origIdx: number }
  | { kind: 'tool'; key: string; tool: ToolRow; origIdx: number }
  | { kind: 'notice'; key: string; part: Extract<MsgPart, { kind: 'notice' }>; origIdx: number }
  | { kind: 'rate_limited'; key: string; text: string; origIdx: number }
  | { kind: 'model_switch'; key: string; model: string; origIdx: number }
  | { kind: 'progress_pulse'; key: string; text: string; systemEvent: SystemEventMeta; origIdx: number };

export interface ProcessGroupSummary {
  toolCount: number;
  reasoningCount: number;
  runningCount: number;
  waitingApprovalCount: number;
  /** 本过程组内已转入前台托管的蓝卡工具数（20s 退让）。 */
  promotedCount: number;
  /** 本过程组内主动转入后台常驻的紫卡工具数。 */
  detachedCount: number;
  /** “关键细节”模式下收拢进过程组的进度巡检次数。 */
  progressPulseCount: number;
  /** Errors after the latest successful tool; earlier failures count as recovered. */
  errorCount: number;
  incompleteCount: number;
  additions: number;
  deletions: number;
  rankedCategories: ProcessCategory[];
  liveCategory: ProcessCategory;
  liveDetail: string;
  isRunning: boolean;
  hasAttention: boolean;
}

export interface ProcessGroupBlock {
  kind: 'process_group';
  key: string;
  items: ProcessItem[];
  summary: ProcessGroupSummary;
  ownerOrigIndices: number[];
  hasSearchHit: boolean;
}

export type TurnAssistantBlock =
  | ProcessGroupBlock
  | { kind: 'reply'; key: string; text: string; origIdx: number }
  | { kind: 'notice'; key: string; part: Extract<MsgPart, { kind: 'notice' }>; origIdx: number }
  | { kind: 'rate_limited'; key: string; text: string; origIdx: number }
  | { kind: 'model_switch'; key: string; model: string; origIdx: number };

export interface AssistantTurnSegment {
  kind: 'assistant_turn';
  key: string;
  entries: Array<{ msg: CanvasRecord; origIdx: number }>;
  firstOrigIdx: number;
  lastOrigIdx: number;
  blocks: TurnAssistantBlock[];
  processGroups: ProcessGroupBlock[];
  turnSummary: ProcessGroupSummary | null;
  canFoldWholeTurn: boolean;
  isLive: boolean;
  hasEmptyLivePlaceholder: boolean;
  trailingTodos: TodoItem[] | null;
  hasSearchHitInProcess: boolean;
  footerEntry: { msg: CanvasRecord; origIdx: number };
}

export type TimelineProjectionItem =
  | { kind: 'user'; entry: { msg: CanvasRecord; origIdx: number } }
  | { kind: 'system'; entry: { msg: CanvasRecord; origIdx: number } }
  | { kind: 'system_event'; entry: { msg: CanvasRecord; origIdx: number } }
  | { kind: 'assistant_standalone'; entry: { msg: CanvasRecord; origIdx: number } }
  | AssistantTurnSegment;

export function isStandaloneErrorRecord(msg: CanvasRecord): boolean {
  if (msg.role !== 'assistant') return false;
  const hasTools = msg.parts.some((p) => p.kind === 'tool');
  const hasReasoning = msg.parts.some((p) => p.kind === 'reasoning');
  if (hasTools || hasReasoning) return false;
  const trimmed = msg.parts
    .map((p) => (p.kind === 'text' ? p.text : ''))
    .join('')
    .trim();
  return (
    trimmed.startsWith('[错误:') ||
    trimmed.startsWith('[连接错误:') ||
    trimmed.startsWith('[Error:') ||
    trimmed.startsWith('[Connection error:')
  );
}

/** Classify a tool name into a display category matching DeepSeek Harness grouping rules. */
export function classifyToolProcessCategory(name: string): ProcessCategory {
  const raw = name.trim();
  const lower = raw.toLowerCase();
  if (lower === 'read' || lower === 'read_file') return 'read';
  if (lower === 'read_image' || lower === 'view_image') return 'read_image';
  if (lower === 'grep' || lower === 'glob' || lower === 'code_explore' || lower.endsWith('_inspect')) {
    return 'search';
  }
  if (lower === 'write' || lower === 'write_file' || lower === 'create_file') return 'write';
  if (
    lower === 'edit' ||
    lower === 'edit_file' ||
    lower === 'apply_patch' ||
    lower === 'search_replace' ||
    lower === 'parallel_edit_files'
  ) {
    return 'edit';
  }
  if (
    lower === 'bash' ||
    lower === 'run_command' ||
    lower === 'pwsh' ||
    lower === 'exec_command' ||
    lower === 'write_stdin' ||
    lower.startsWith('terminal_')
  ) {
    return 'commands';
  }
  if (lower === 'web_search') return 'web_search';
  if (lower === 'web_fetch') return 'web_fetch';
  if (lower === 'task' || lower === 'subagent' || lower.startsWith('subagent_')) {
    return 'subagents';
  }
  if (
    lower === 'todo_write' ||
    lower === 'todo' ||
    lower === 'create_goal' ||
    lower === 'update_goal' ||
    lower === 'get_goal'
  ) {
    return 'plan';
  }
  if (lower === 'request_user_input' || lower === 'ask_user_question') {
    return 'questions';
  }
  return 'tools';
}

function truncateLiveDetail(text: string, maxChars = 110): string {
  const normalized = text.replace(/\*\*/g, '').replace(/\s+/g, ' ').trim();
  if (!normalized) return '';
  if (normalized.length <= maxChars) return normalized;
  return normalized.slice(0, maxChars - 1).trimEnd() + '…';
}

/** Latest substantive single line from streaming/settled reasoning for 1-line live refresh. */
export function latestReasoningSingleLine(text: string): string {
  const lines = text
    .split(/\r?\n/)
    .map((line) => line.replace(/^#+\s*/, '').replace(/^[-*]\s+/, '').replace(/\*\*/g, '').trim())
    .filter(Boolean);
  if (lines.length === 0) return '';
  return lines[lines.length - 1]!.replace(/\s+/g, ' ').trim();
}

/** Pick the active running tool (if any) or the latest process item in arrival order. */
export function latestActiveProcessItem(items: ProcessItem[]): ProcessItem | null {
  let latest: ProcessItem | null = null;
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i]!;
    if (item.kind !== 'tool' && item.kind !== 'reasoning') continue;
    if (
      item.kind === 'tool' &&
      (item.tool.status === 'pending' || item.tool.status === 'waiting_approval')
    ) {
      return item;
    }
    latest ??= item;
  }
  return latest;
}

function extractReasoningPreview(text: string): string {
  return truncateLiveDetail(latestReasoningSingleLine(text));
}

function extractToolLiveDetail(tool: ToolRow): string {
  const subtasks =
    tool.subtasks && tool.subtasks.length > 0
      ? tool.subtasks
      : tool.name === 'task'
        ? subtasksFromTaskArgs(tool.args || '')
        : null;
  const compact = compactToolDisplay(tool.name, tool.args || '', {
    subtaskCount: subtasks?.length,
    firstSubtaskDescription: subtasks?.[0]?.description || subtasks?.[0]?.label,
  });
  const paramText = compact.params.map((p) => p.text).join('').trim();
  if (paramText) return truncateLiveDetail(paramText);
  const fallback = formatToolDetail(tool.name, tool.args || '').trim();
  return truncateLiveDetail(fallback);
}

function shouldComputeDiffForTool(tool: ToolRow): boolean {
  const cat = classifyToolProcessCategory(tool.name);
  if (cat !== 'commands') {
    return toolRendersAsDiff(tool.name) || cat === 'write' || cat === 'edit';
  }
  return isWritingTool(tool.name, tool.args) || isViewOnlyShellDiff(tool.name, tool.output, tool.args);
}

export function summarizeProcessItems(
  items: ProcessItem[],
  opts?: { isActiveGroupRunning?: boolean; pulseCountOverride?: number },
): ProcessGroupSummary {
  const counts = new Map<ProcessCategory, number>();
  const firstSeenOrder: ProcessCategory[] = [];
  let toolCount = 0;
  let reasoningCount = 0;
  let runningCount = 0;
  let waitingApprovalCount = 0;
  let promotedCount = 0;
  let detachedCount = 0;
  let progressPulseCount = 0;
  let errorCount = 0;
  let incompleteCount = 0;
  let additions = 0;
  let deletions = 0;
  let activeRunningTool: ToolRow | null = null;
  let latestTool: ToolRow | null = null;
  let latestReasoningText = '';
  let latestPulseDetail = '';

  for (const item of items) {
    if (item.kind === 'reasoning') {
      reasoningCount += 1;
      latestReasoningText = item.text;
      continue;
    }
    if (item.kind === 'progress_pulse') {
      progressPulseCount += 1;
      const summary =
        item.systemEvent.tasks.find((t) => t.progress_summary)?.progress_summary ??
        latestReasoningSingleLine(item.text);
      if (summary) latestPulseDetail = truncateLiveDetail(summary);
      continue;
    }
    if (item.kind !== 'tool') continue;
    const { tool } = item;
    toolCount += 1;
    latestTool = tool;
    const cat = classifyToolProcessCategory(tool.name);
    if (!counts.has(cat)) firstSeenOrder.push(cat);
    counts.set(cat, (counts.get(cat) ?? 0) + 1);

    if (tool.status === 'pending') {
      runningCount += 1;
      activeRunningTool = tool;
    } else if (tool.status === 'waiting_approval') {
      runningCount += 1;
      waitingApprovalCount += 1;
      activeRunningTool = tool;
    } else if (tool.status === 'promoted') {
      promotedCount += 1;
    } else if (tool.status === 'detached') {
      detachedCount += 1;
    } else if (tool.status === 'error') {
      errorCount += 1;
    } else if (tool.status === 'done') {
      // A later successful tool is the UI-level self-heal boundary. Detailed
      // rows still keep their own status; only the aggregate badge recovers.
      errorCount = 0;
    } else if (tool.status === 'incomplete') {
      incompleteCount += 1;
    }

    if (shouldComputeDiffForTool(tool)) {
      const diff = computeToolDiffStats(tool.name, tool.output, tool.args);
      if (diff) {
        additions += diff.additions;
        deletions += diff.deletions;
      }
    }
  }

  const orderIndex = new Map<ProcessCategory, number>();
  firstSeenOrder.forEach((cat, idx) => orderIndex.set(cat, idx));
  const rankedCategories = [...counts.entries()]
    .sort((a, b) => {
      if (b[1] !== a[1]) return b[1] - a[1];
      return (orderIndex.get(a[0]) ?? 0) - (orderIndex.get(b[0]) ?? 0);
    })
    .map(([cat]) => cat);

  const isRunning = runningCount > 0 || Boolean(opts?.isActiveGroupRunning);
  let liveCategory: ProcessCategory = 'thinking';
  let liveDetail = '';

  if (activeRunningTool) {
    liveCategory = classifyToolProcessCategory(activeRunningTool.name);
    liveDetail = extractToolLiveDetail(activeRunningTool);
  } else if (opts?.isActiveGroupRunning) {
    if (latestReasoningText) {
      liveCategory = 'thinking';
      liveDetail = extractReasoningPreview(latestReasoningText);
    } else if (latestTool) {
      liveCategory = classifyToolProcessCategory(latestTool.name);
      liveDetail = extractToolLiveDetail(latestTool);
    } else if (latestPulseDetail) {
      liveCategory = 'commands';
      liveDetail = latestPulseDetail;
    }
  }

  return {
    toolCount,
    reasoningCount,
    runningCount,
    waitingApprovalCount,
    promotedCount,
    detachedCount,
    progressPulseCount: opts?.pulseCountOverride ?? progressPulseCount,
    errorCount,
    incompleteCount,
    additions,
    deletions,
    rankedCategories,
    liveCategory,
    liveDetail,
    isRunning,
    hasAttention: errorCount > 0 || incompleteCount > 0 || waitingApprovalCount > 0,
  };
}

/** Clear failures in every group when a later group already proved recovery. */
function clearRecoveredProcessGroupErrors(groups: ProcessGroupBlock[]): void {
  const flat = groups.flatMap((group) => group.items);
  let lastSuccessIndex = -1;
  flat.forEach((item, index) => {
    if (item.kind === 'tool' && item.tool.status === 'done') lastSuccessIndex = index;
  });
  if (lastSuccessIndex < 0) return;

  let offset = 0;
  for (const group of groups) {
    let errorCount = 0;
    for (const item of group.items) {
      const index = offset++;
      if (
        index > lastSuccessIndex &&
        item.kind === 'tool' &&
        item.tool.status === 'error'
      ) {
        errorCount += 1;
      }
    }
    if (errorCount === group.summary.errorCount) continue;
    group.summary.errorCount = errorCount;
    group.summary.hasAttention =
      errorCount > 0 ||
      group.summary.incompleteCount > 0 ||
      group.summary.waitingApprovalCount > 0;
  }
}

export function buildAssistantTurnSegment(
  entries: Array<{ msg: CanvasRecord; origIdx: number }>,
  opts: { isLive: boolean; searchTrim: string },
): AssistantTurnSegment {
  const firstEntry =
    entries.find((entry) => entry.msg.role === 'assistant') ?? entries[0]!;
  const footerEntry =
    [...entries].reverse().find((entry) => entry.msg.role === 'assistant') ??
    entries[entries.length - 1]!;
  const blocks: TurnAssistantBlock[] = [];
  let trailingTodos: TodoItem[] | null = null;
  let pendingProcess: ProcessItem[] = [];
  let pendingOrigSet = new Set<number>();
  let groupOrdinal = 0;

  const flushPendingProcess = (isTrailingGroup: boolean) => {
    if (pendingProcess.length === 0) return;
    const rawItems = pendingProcess;
    const ownerOrigIndices = [...pendingOrigSet];
    pendingProcess = [];
    pendingOrigSet = new Set<number>();

    const matchesItemSearch = (item: ProcessItem) => {
      if (!opts.searchTrim) return false;
      if (item.kind === 'reasoning') return textMatchesSearch(item.text, opts.searchTrim);
      if (item.kind === 'tool') return toolMatchesSearch(item.tool, opts.searchTrim);
      if (item.kind === 'notice') return textMatchesSearch(item.part.text, opts.searchTrim);
      if (item.kind === 'rate_limited') return textMatchesSearch(item.text, opts.searchTrim);
      if (item.kind === 'progress_pulse') {
        return (
          textMatchesSearch(item.text, opts.searchTrim) ||
          item.systemEvent.tasks.some(
            (t) =>
              textMatchesSearch(t.command, opts.searchTrim) ||
              textMatchesSearch(t.task_id, opts.searchTrim) ||
              (t.progress_summary ? textMatchesSearch(t.progress_summary, opts.searchTrim) : false),
          )
        );
      }
      return textMatchesSearch(item.model, opts.searchTrim);
    };

    const hasSearchHit = Boolean(opts.searchTrim && rawItems.some(matchesItemSearch));

    // “关键细节”模式下同一过程折叠组内只呈现最新 1 条进度巡检（保留累计次数用于汇总徽章），
    // 防止长任务连续脉冲把工具与思考细节淹没成流水账。
    let rawPulseCount = 0;
    let lastPulseIdx = -1;
    let lastSearchHitPulseIdx = -1;
    rawItems.forEach((item, idx) => {
      if (item.kind === 'progress_pulse') {
        rawPulseCount += 1;
        lastPulseIdx = idx;
        if (matchesItemSearch(item)) lastSearchHitPulseIdx = idx;
      }
    });
    const keptPulseIdx = lastSearchHitPulseIdx >= 0 ? lastSearchHitPulseIdx : lastPulseIdx;
    const items =
      rawPulseCount > 1
        ? rawItems.filter((item, idx) => item.kind !== 'progress_pulse' || idx === keptPulseIdx)
        : rawItems;

    const keyBase = firstEntry.msg.id ?? `idx-${firstEntry.origIdx}`;
    const summary = summarizeProcessItems(items, {
      isActiveGroupRunning: isTrailingGroup && opts.isLive,
      pulseCountOverride: rawPulseCount,
    });
    blocks.push({
      kind: 'process_group',
      key: `${keyBase}:pg-${groupOrdinal++}`,
      items,
      summary,
      ownerOrigIndices,
      hasSearchHit,
    });
  };

  for (const entry of entries) {
    const { msg, origIdx } = entry;
    if (msg.role === 'user' && msg.systemEvent?.kind === 'progress_pulse') {
      const text = msg.parts
        .map((p) => (p.kind === 'text' ? p.text : ''))
        .join('\n')
        .trim();
      pendingProcess.push({
        kind: 'progress_pulse',
        key: msg.id ?? `${origIdx}:pp`,
        text,
        systemEvent: msg.systemEvent,
        origIdx,
      });
      pendingOrigSet.add(origIdx);
      continue;
    }
    if (msg.switchTo) {
      // 模型切换是轮次属性回执（下一轮回答跑在哪个模型上），外置独立渲染，
      // 不并入工具/推理折叠组，避免折叠后完全不可见。
      flushPendingProcess(false);
      blocks.push({
        kind: 'model_switch',
        key: `${msg.id ?? origIdx}:sw`,
        model: msg.switchTo,
        origIdx,
      });
    }
    for (let partIdx = 0; partIdx < msg.parts.length; partIdx++) {
      const part = msg.parts[partIdx]!;
      if (part.kind === 'todo_list') {
        trailingTodos = part.items;
        continue;
      }
      if (part.kind === 'reasoning') {
        if (!part.text.trim()) continue;
        pendingProcess.push({
          kind: 'reasoning',
          key: part.id ?? `${msg.id ?? origIdx}:rs-${partIdx}`,
          text: part.text,
          origIdx,
        });
        pendingOrigSet.add(origIdx);
        continue;
      }
      if (part.kind === 'tool') {
        pendingProcess.push({
          kind: 'tool',
          key: part.tool.id || `${msg.id ?? origIdx}:tl-${partIdx}`,
          tool: part.tool,
          origIdx,
        });
        pendingOrigSet.add(origIdx);
        continue;
      }
      if (part.kind === 'text') {
        if (!part.text) continue;
        flushPendingProcess(false);
        blocks.push({
          kind: 'reply',
          key: part.id ?? `${msg.id ?? origIdx}:tx-${partIdx}`,
          text: part.text,
          origIdx,
        });
        continue;
      }
      if (part.kind === 'notice') {
        // 系统通知（压缩边界/重试等）外置独立成块：折叠组只收工具与推理。
        flushPendingProcess(false);
        blocks.push({
          kind: 'notice',
          key: part.id ?? `${msg.id ?? origIdx}:nt-${partIdx}`,
          part,
          origIdx,
        });
        continue;
      }
      if (part.kind === 'rate_limited') {
        // 限流/异常提示外置独立成块，保证折叠后仍可见。
        flushPendingProcess(false);
        blocks.push({
          kind: 'rate_limited',
          key: `${msg.id ?? origIdx}:rl-${partIdx}`,
          text: part.text,
          origIdx,
        });
      }
    }
  }
  // Trailing process group (still running only if no reply text closed it in the active message).
  const endedWithReply =
    blocks.length > 0 && blocks[blocks.length - 1]?.kind === 'reply' && pendingProcess.length === 0;
  flushPendingProcess(!endedWithReply);

  const processGroups = blocks.filter(
    (b): b is ProcessGroupBlock => b.kind === 'process_group',
  );
  clearRecoveredProcessGroupErrors(processGroups);
  const allProcessItems = processGroups.flatMap((g) => g.items);
  const totalPulseCount = processGroups.reduce(
    (sum, g) => sum + g.summary.progressPulseCount,
    0,
  );
  const turnSummary =
    allProcessItems.length > 0
      ? summarizeProcessItems(allProcessItems, {
          isActiveGroupRunning: opts.isLive && processGroups.some((g) => g.summary.isRunning),
          pulseCountOverride: totalPulseCount,
        })
      : null;
  const hasSearchHitInProcess = processGroups.some((g) => g.hasSearchHit);
  const hasEmptyLivePlaceholder =
    opts.isLive &&
    blocks.length === 0 &&
    (!trailingTodos || trailingTodos.length === 0);

  // Only completed turns without errors/incomplete/pending tools fold cleanly at the Turn level.
  const canFoldWholeTurn = Boolean(
    turnSummary &&
      !opts.isLive &&
      !turnSummary.hasAttention &&
      turnSummary.runningCount === 0,
  );

  return {
    kind: 'assistant_turn',
    key: `turn-${firstEntry.msg.id ?? firstEntry.origIdx}`,
    entries,
    firstOrigIdx: firstEntry.origIdx,
    lastOrigIdx: footerEntry.origIdx,
    blocks,
    processGroups,
    turnSummary,
    canFoldWholeTurn,
    isLive: opts.isLive,
    hasEmptyLivePlaceholder,
    trailingTodos,
    hasSearchHitInProcess,
    footerEntry,
  };
}

/**
 * Decide whether a collapsed Key Details process card should auto-expand.
 * Errors and incomplete steps remain summarized on the bar pill unless an
 * approval interaction is pending or a search match lives inside the drawer.
 */
export function shouldAutoOpenProcessGroup(
  group: Pick<ProcessGroupBlock, 'summary' | 'hasSearchHit'>,
): boolean {
  return group.summary.waitingApprovalCount > 0 || group.hasSearchHit;
}

/**
 * Project visible canvas messages into timeline items for "Key Details" mode.
 * Breaks segments at every user message, system row, or standalone error row.
 */
export function projectTimelineForKeyDetails(
  visibleMessages: Array<{ msg: CanvasRecord; origIdx: number }>,
  opts: { busy: boolean; lastNonSystemIdx: number; searchTrim?: string },
): TimelineProjectionItem[] {
  const out: TimelineProjectionItem[] = [];
  let pendingAssistants: Array<{ msg: CanvasRecord; origIdx: number }> = [];
  const searchTrim = (opts.searchTrim ?? '').trim().toLowerCase();

  const flushAssistants = () => {
    if (pendingAssistants.length === 0) return;
    const lastEntry = pendingAssistants[pendingAssistants.length - 1]!;
    const lastAssistant =
      [...pendingAssistants].reverse().find((entry) => entry.msg.role === 'assistant') ??
      lastEntry;
    const isLive = opts.busy && lastAssistant.origIdx === opts.lastNonSystemIdx;
    out.push(buildAssistantTurnSegment(pendingAssistants, { isLive, searchTrim }));
    pendingAssistants = [];
  };

  // 系统级事件（压缩、通知、限流、模型切换）一律外置：它们是回合间/轮次的
  // 边界标记或轮次属性回执，必须在时间线上独立可见，不随工具/推理折叠。
  for (let [index, entry] of visibleMessages.entries()) {
    if (entry.msg.role === 'user' && entry.msg.systemEvent) {
      // 定时进度巡检在“关键细节”模式下收入过程折叠组内部；其余 7 类系统事件卡独立外置在对话流中。
      if (entry.msg.systemEvent.kind === 'progress_pulse') {
        pendingAssistants.push(entry);
        continue;
      }
      flushAssistants();
      out.push({ kind: 'system_event', entry });
      continue;
    }
    if (entry.msg.role === 'user') {
      flushAssistants();
      out.push({ kind: 'user', entry });
      continue;
    }
    if (entry.msg.role === 'system') {
      // 系统通知（压缩/重试/限流等）一律外置独立成行，不并入助手回合折叠框。
      flushAssistants();
      out.push({ kind: 'system', entry });
      continue;
    }
    if (isStandaloneErrorRecord(entry.msg)) {
      flushAssistants();
      out.push({ kind: 'assistant_standalone', entry });
      continue;
    }
    pendingAssistants.push(entry);
  }
  flushAssistants();
  return out;
}
