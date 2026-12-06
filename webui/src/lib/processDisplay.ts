/**
 * Pure frontend View Projection for "Key Details" vs "Full Process" mode.
 *
 * Strictly read-only over `CanvasRecord[]`: never mutates session history,
 * wire events, `origIdx` indices, or search/anchor identities.
 */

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
  | { kind: 'model_switch'; key: string; model: string; origIdx: number };

export interface ProcessGroupSummary {
  toolCount: number;
  reasoningCount: number;
  runningCount: number;
  waitingApprovalCount: number;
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
  opts?: { isActiveGroupRunning?: boolean },
): ProcessGroupSummary {
  const counts = new Map<ProcessCategory, number>();
  const firstSeenOrder: ProcessCategory[] = [];
  let toolCount = 0;
  let reasoningCount = 0;
  let runningCount = 0;
  let waitingApprovalCount = 0;
  let errorCount = 0;
  let incompleteCount = 0;
  let additions = 0;
  let deletions = 0;
  let activeRunningTool: ToolRow | null = null;
  let latestTool: ToolRow | null = null;
  let latestReasoningText = '';

  for (const item of items) {
    if (item.kind === 'reasoning') {
      reasoningCount += 1;
      latestReasoningText = item.text;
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
    }
  }

  return {
    toolCount,
    reasoningCount,
    runningCount,
    waitingApprovalCount,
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

function isFoldableSystemNotice(msg: CanvasRecord): boolean {
  if (msg.role !== 'system') return false;
  const notice = msg.parts.find((part) => part.kind === 'notice');
  if (!notice) return false;
  const isCompaction =
    notice.noticeKind === 'compaction' ||
    (typeof notice.eventId === 'string' && notice.eventId.startsWith('compact:')) ||
    (typeof msg.id === 'string' && msg.id.startsWith('compact:'));
  // The live "Compacting..." phase stays outside the fold; only its settled
  // boundary line joins the chronological process path.
  return !(isCompaction && notice.status === 'active');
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
    const items = pendingProcess;
    const ownerOrigIndices = [...pendingOrigSet];
    pendingProcess = [];
    pendingOrigSet = new Set<number>();

    // 若组内没有任何思考或工具调用（仅包含压缩横线、状态提示、限流或切模型标记），
    // 则直接平铺在外层渲染，避免套上“已完成分析”的虚构折叠标题。
    const hasSubstantiveProcess = items.some(
      (item) => item.kind === 'tool' || item.kind === 'reasoning',
    );
    if (!hasSubstantiveProcess) {
      for (const item of items) {
        if (item.kind === 'notice') {
          blocks.push({ kind: 'notice', key: item.key, part: item.part, origIdx: item.origIdx });
        } else if (item.kind === 'rate_limited') {
          blocks.push({
            kind: 'rate_limited',
            key: item.key,
            text: item.text,
            origIdx: item.origIdx,
          });
        } else if (item.kind === 'model_switch') {
          blocks.push({
            kind: 'model_switch',
            key: item.key,
            model: item.model,
            origIdx: item.origIdx,
          });
        }
      }
      return;
    }

    const hasSearchHit = Boolean(
      opts.searchTrim &&
        items.some((item) => {
          if (item.kind === 'reasoning') return textMatchesSearch(item.text, opts.searchTrim);
          if (item.kind === 'tool') return toolMatchesSearch(item.tool, opts.searchTrim);
          if (item.kind === 'notice') return textMatchesSearch(item.part.text, opts.searchTrim);
          if (item.kind === 'rate_limited') return textMatchesSearch(item.text, opts.searchTrim);
          return textMatchesSearch(item.model, opts.searchTrim);
        }),
    );
    const keyBase = firstEntry.msg.id ?? `idx-${firstEntry.origIdx}`;
    const summary = summarizeProcessItems(items, {
      isActiveGroupRunning: isTrailingGroup && opts.isLive,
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
    if (msg.switchTo) {
      pendingProcess.push({
        kind: 'model_switch',
        key: `${msg.id ?? origIdx}:sw`,
        model: msg.switchTo,
        origIdx,
      });
      pendingOrigSet.add(origIdx);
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
        pendingProcess.push({
          kind: 'notice',
          key: part.id ?? `${msg.id ?? origIdx}:nt-${partIdx}`,
          part,
          origIdx,
        });
        pendingOrigSet.add(origIdx);
        continue;
      }
      if (part.kind === 'rate_limited') {
        pendingProcess.push({
          kind: 'rate_limited',
          key: `${msg.id ?? origIdx}:rl-${partIdx}`,
          text: part.text,
          origIdx,
        });
        pendingOrigSet.add(origIdx);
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
  const turnSummary =
    allProcessItems.length > 0
      ? summarizeProcessItems(allProcessItems, {
          isActiveGroupRunning: opts.isLive && processGroups.some((g) => g.summary.isRunning),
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

  for (const entry of visibleMessages) {
    if (entry.msg.role === 'user') {
      flushAssistants();
      out.push({ kind: 'user', entry });
      continue;
    }
    if (entry.msg.role === 'system') {
      if (
        isFoldableSystemNotice(entry.msg) &&
        pendingAssistants.some((pending) => pending.msg.role === 'assistant')
      ) {
        pendingAssistants.push(entry);
        continue;
      }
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
