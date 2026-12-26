/**
 * Pure frontend View Projection for "Key Details" vs "Full Process" mode.
 *
 * Strictly read-only over `CanvasRecord[]`: never mutates session history,
 * wire events, `origIdx` indices, or search/anchor identities.
 */

import type { SystemEventKind, SystemEventMeta, TaskKind } from '../api.ts';
import type { CanvasRecord } from './canvas/records.ts';
import { textMatchesSearch, toolMatchesSearch } from './canvasSearch.ts';
import { subtasksFromTaskArgs } from './subtasks.ts';
import type { TodoItem } from './todos.ts';
import {
  compactToolDisplay,
  computeToolDiffStats,
  formatToolDetail,
  isWritingTool,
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
  | 'events'
  | 'tools';

export type ProcessItem =
  | { kind: 'reasoning'; key: string; text: string; origIdx: number }
  | { kind: 'tool'; key: string; tool: ToolRow; origIdx: number }
  | { kind: 'notice'; key: string; part: Extract<MsgPart, { kind: 'notice' }>; origIdx: number }
  | { kind: 'rate_limited'; key: string; text: string; origIdx: number }
  | { kind: 'model_switch'; key: string; model: string; effort?: string; origIdx: number }
  | {
      kind: 'progress_pulse';
      key: string;
      text: string;
      systemEvent: SystemEventMeta;
      pulseCount: number;
      origIdx: number;
    }
  | {
      kind: 'system_event';
      key: string;
      msg: CanvasRecord;
      text: string;
      systemEvent: SystemEventMeta;
      origIdx: number;
    };

export interface ProcessGroupSummary {
  toolCount: number;
  reasoningCount: number;
  runningCount: number;
  waitingApprovalCount: number;
  /** 本过程组内已转入前台托管的蓝卡工具数（20s 退让）。 */
  promotedCount: number;
  /** 本过程组内主动转入后台常驻的青绿卡工具数。 */
  detachedCount: number;
  /** 本过程组内移交给用户控制的 handoff 任务数。 */
  handoffCount: number;
  /** “关键细节”模式下尚未被进程终结扣减的进度巡检次数（≥ 0）。 */
  progressPulseCount: number;
  /** 收拢进过程组的非巡检类任务中断卡数量及语义计数。 */
  systemEventCount: number;
  completedEventCount: number;
  failedEventCount: number;
  warningEventCount: number;
  stoppedEventCount: number;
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

export interface WaitGroupBlock {
  kind: 'wait_group';
  key: string;
  /** Number of `wait` tool calls in `items` (thinking/system events excluded). */
  waitCount: number;
  items: ProcessItem[];
  startIndex: number;
  /** Exclusive end index in the original ProcessItem[] array. */
  endIndex: number;
}

export function isWaitToolItem(item: ProcessItem): boolean {
  return item.kind === 'tool' && item.tool.name.trim().toLowerCase() === 'wait';
}

function isWaitGroupMember(item: ProcessItem): boolean {
  return (
    isWaitToolItem(item) ||
    item.kind === 'reasoning' ||
    item.kind === 'progress_pulse' ||
    item.kind === 'system_event'
  );
}

/**
 * Shared wait-group rule (mirrored by TUI /process): maximal runs of wait +
 * thinking + progress/system events fold into `wait ×N` only when at least
 * two wait calls are present; single waits stay flat in original order.
 */
export function buildWaitGroups(items: ProcessItem[]): WaitGroupBlock[] {
  const groups: WaitGroupBlock[] = [];
  let i = 0;
  while (i < items.length) {
    if (!isWaitGroupMember(items[i]!)) {
      i += 1;
      continue;
    }
    const start = i;
    let waitCount = 0;
    while (i < items.length && isWaitGroupMember(items[i]!)) {
      if (isWaitToolItem(items[i]!)) waitCount += 1;
      i += 1;
    }
    if (waitCount >= 2) {
      const anchor = items[start]!.key || `idx-${start}`;
      groups.push({
        kind: 'wait_group',
        key: `wg:${anchor}`,
        waitCount,
        items: items.slice(start, i),
        startIndex: start,
        endIndex: i,
      });
    }
  }
  return groups;
}

/// Count green task-completed system events inside a wait-group body so the
/// second-level `wait ×N` fold can display its own green badge without
/// changing the outer process-group summary count.
export function countWaitGroupCompletedEvents(items: ProcessItem[]): number {
  let count = 0;
  for (const item of items) {
    if (item.kind === 'system_event' && item.systemEvent.kind === 'task_completed') {
      count += Math.max(1, item.systemEvent.tasks.length);
    }
  }
  return count;
}

export function processItemMatchesSearch(item: ProcessItem, searchTrim: string): boolean {
  if (!searchTrim) return false;
  if (item.kind === 'reasoning') return textMatchesSearch(item.text, searchTrim);
  if (item.kind === 'tool') return toolMatchesSearch(item.tool, searchTrim);
  if (item.kind === 'notice') return textMatchesSearch(item.part.text, searchTrim);
  if (item.kind === 'rate_limited') return textMatchesSearch(item.text, searchTrim);
  if (item.kind === 'progress_pulse' || item.kind === 'system_event') {
    return systemEventMatchesSearch(item.systemEvent, item.text, searchTrim);
  }
  return textMatchesSearch(item.model, searchTrim);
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
  | { kind: 'model_switch'; key: string; model: string; effort?: string; origIdx: number };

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
    lower === 'task_ctl' ||
    lower === 'taskctl' ||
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
  // 仅成功的写入类工具计入折叠条汇总的 +N -M；只读 shell diff 与失败/未完成的写工具不计入。
  if (tool.status === 'error' || tool.status === 'incomplete') return false;
  return isWritingTool(tool.name, tool.args);
}

function systemEventMatchesSearch(
  meta: SystemEventMeta,
  bodyText: string,
  searchTrim: string,
): boolean {
  return (
    textMatchesSearch(bodyText, searchTrim) ||
    meta.tasks.some(
      (t) =>
        textMatchesSearch(t.command, searchTrim) ||
        textMatchesSearch(t.task_id, searchTrim) ||
        (t.progress_summary ? textMatchesSearch(t.progress_summary, searchTrim) : false) ||
        (t.reason_detail ? textMatchesSearch(t.reason_detail, searchTrim) : false) ||
        (t.error_snippet ? textMatchesSearch(t.error_snippet, searchTrim) : false),
    )
  );
}

function pulseTaskSignature(meta: SystemEventMeta): string {
  if (!meta.tasks || meta.tasks.length === 0) return 'empty';
  return meta.tasks
    .map((task) => task.task_id || task.command)
    .slice()
    .sort()
    .join('\u0000');
}

/** 已终结后台任务的系统事件类型：命中后蓝/绿后台计数不再计入该 task。 */
const SETTLED_BACKGROUND_EVENT_KINDS: ReadonlySet<SystemEventKind> = new Set([
  'task_completed',
  'task_failed',
  'hard_timeout',
  'user_terminated',
  'external_killed',
  'daemon_restarted',
]);

function collectSettledTaskIds(
  target: Set<string>,
  meta: SystemEventMeta | undefined,
): void {
  if (!meta || !SETTLED_BACKGROUND_EVENT_KINDS.has(meta.kind)) return;
  for (const task of meta.tasks) {
    const taskId = task.task_id?.trim();
    if (taskId) target.add(taskId);
  }
}

function isBashToolName(name: string): boolean {
  return name === 'run_command' || name === 'bash';
}

function eventTaskKind(task: { kind: TaskKind }): TaskKind {
  return task.kind;
}

/** 周期进度脉冲覆盖 promoted_foreground 与 agent 拥有的 PTY；user_handoff 为事件驱动更新，不计入脉冲计数。 */
function promotedTaskUnits(
  tasks: ReadonlyArray<{ kind: TaskKind; pty?: boolean }>,
): number {
  return tasks.reduce((count, task) => {
    const kind = eventTaskKind(task);
    const monitored = kind === 'promoted_foreground' || (task.pty === true && kind !== 'user_handoff');
    return count + (monitored ? 1 : 0);
  }, 0);
}

function localProgressPulseCount(items: ProcessItem[]): number {
  let count = 0;
  for (const item of items) {
    if (item.kind === 'progress_pulse') {
      const pulseUnits = promotedTaskUnits(item.systemEvent.tasks);
      count += item.pulseCount * pulseUnits;
    } else if (
      item.kind === 'system_event' &&
      SETTLED_BACKGROUND_EVENT_KINDS.has(item.systemEvent.kind)
    ) {
      count = Math.max(0, count - promotedTaskUnits(item.systemEvent.tasks));
    }
  }
  return count;
}

function terminalPromotedUnits(items: ProcessItem[]): number {
  let units = 0;
  for (const item of items) {
    if (
      item.kind === 'system_event' &&
      SETTLED_BACKGROUND_EVENT_KINDS.has(item.systemEvent.kind)
    ) {
      units += promotedTaskUnits(item.systemEvent.tasks);
    }
  }
  return units;
}

/**
 * Reconcile pulse and failed-event counters across process groups (reverse
 * chronological): a terminal event consumes one earlier pulse (floor 0), and a
 * later successful foreground/background bash consumes one earlier failed event
 * of the same task kind (floor 0) without matching exact commands/task ids.
 */
function reconcileProcessCounters(groups: ProcessGroupBlock[]): void {
  let laterTerminalUnits = 0;
  for (let i = groups.length - 1; i >= 0; i--) {
    const group = groups[i]!;
    const localPulse = localProgressPulseCount(group.items);
    group.summary.progressPulseCount = Math.max(0, localPulse - laterTerminalUnits);
    laterTerminalUnits += terminalPromotedUnits(group.items);
  }

  const laterSuccess: Record<TaskKind, number> = {
    promoted_foreground: 0,
    detached_service: 0,
    user_handoff: 0,
  };
  for (let i = groups.length - 1; i >= 0; i--) {
    const group = groups[i]!;
    let remainingFailures = 0;
    let genericFailures = 0;
    for (let j = group.items.length - 1; j >= 0; j--) {
      const item = group.items[j]!;
      if (item.kind === 'tool') {
        if (item.tool.status === 'done' && isBashToolName(item.tool.name)) {
          const kind: TaskKind = item.tool.background_kind ?? 'promoted_foreground';
          laterSuccess[kind] += 1;
        }
        continue;
      }
      if (item.kind !== 'system_event') continue;
      const meta = item.systemEvent;
      if (meta.kind === 'task_completed') {
        for (const task of meta.tasks) laterSuccess[eventTaskKind(task)] += 1;
      } else if (meta.kind === 'task_failed' || meta.kind === 'hard_timeout') {
        if (meta.tasks.length === 0) {
          genericFailures += 1;
        } else {
          for (const task of meta.tasks) {
            const kind = eventTaskKind(task);
            if (laterSuccess[kind] > 0) laterSuccess[kind] -= 1;
            else remainingFailures += 1;
          }
        }
      }
    }
    group.summary.failedEventCount = remainingFailures + genericFailures;
  }
}

export function summarizeProcessItems(
  items: ProcessItem[],
  opts?: {
    isActiveGroupRunning?: boolean;
    pulseCountOverride?: number;
    /** 跨组/跨轮已终结的 task_id；纯派生集合天然幂等，多任务同时结束无需共享可变计数器。 */
    settledTaskIds?: ReadonlySet<string>;
  },
): ProcessGroupSummary {
  const counts = new Map<ProcessCategory, number>();
  const firstSeenOrder: ProcessCategory[] = [];
  let toolCount = 0;
  let reasoningCount = 0;
  let runningCount = 0;
  let waitingApprovalCount = 0;
  let promotedCount = 0;
  let detachedCount = 0;
  let handoffCount = 0;
  let progressPulseCount = 0;
  let systemEventCount = 0;
  let completedEventCount = 0;
  let failedEventCount = 0;
  let failedPromotedEventCount = 0;
  let failedDetachedEventCount = 0;
  let failedHandoffEventCount = 0;
  let genericFailedEventCount = 0;
  let warningEventCount = 0;
  let stoppedEventCount = 0;
  let errorCount = 0;
  let incompleteCount = 0;
  let additions = 0;
  let deletions = 0;
  let activeRunningTool: ToolRow | null = null;
  let latestTool: ToolRow | null = null;
  let latestReasoningText = '';
  let latestPulseDetail = '';

  // 已完成/失败/超时/外部终止/用户取消/守护进程重启的后台任务都不再算作“仍在后台”，
  // 对应蓝/绿计数不显示；仅 progress_pulse / hard_timeout_warning 等运行态仍计入。
  const settledTaskIds = new Set<string>();
  if (opts?.settledTaskIds) {
    for (const taskId of opts.settledTaskIds) settledTaskIds.add(taskId);
  }
  for (const item of items) {
    if (item.kind === 'system_event') {
      collectSettledTaskIds(settledTaskIds, item.systemEvent);
    }
  }

  for (const item of items) {
    if (item.kind === 'reasoning') {
      reasoningCount += 1;
      latestReasoningText = item.text;
      continue;
    }
    if (item.kind === 'progress_pulse') {
      const pulseUnits = promotedTaskUnits(item.systemEvent.tasks);
      if (pulseUnits === 0) {
        // User-owned handoff update events reuse the progress_pulse wire kind but
        // are one-off notifications, not periodic pulse ticks.
        systemEventCount += Math.max(1, item.systemEvent.tasks.length);
        continue;
      }
      progressPulseCount += item.pulseCount * pulseUnits;
      const summary =
        item.systemEvent.tasks.find((t) => t.progress_summary)?.progress_summary ??
        latestReasoningSingleLine(item.text);
      if (summary) latestPulseDetail = truncateLiveDetail(summary);
      continue;
    }
    if (item.kind === 'system_event') {
      const taskUnits = Math.max(1, item.systemEvent.tasks.length);
      systemEventCount += 1;
      if (SETTLED_BACKGROUND_EVENT_KINDS.has(item.systemEvent.kind)) {
        progressPulseCount = Math.max(
          0,
          progressPulseCount - promotedTaskUnits(item.systemEvent.tasks),
        );
      }
      switch (item.systemEvent.kind) {
        case 'task_completed':
          completedEventCount += taskUnits;
          for (const task of item.systemEvent.tasks) {
            const kind = eventTaskKind(task);
            if (kind === 'detached_service') {
              failedDetachedEventCount = Math.max(0, failedDetachedEventCount - 1);
            } else if (kind === 'user_handoff') {
              failedHandoffEventCount = Math.max(0, failedHandoffEventCount - 1);
            } else {
              failedPromotedEventCount = Math.max(0, failedPromotedEventCount - 1);
            }
          }
          break;
        case 'task_failed':
        case 'hard_timeout':
          if (item.systemEvent.tasks.length === 0) {
            genericFailedEventCount += 1;
          } else {
            for (const task of item.systemEvent.tasks) {
              const kind = eventTaskKind(task);
              if (kind === 'detached_service') failedDetachedEventCount += 1;
              else if (kind === 'user_handoff') failedHandoffEventCount += 1;
              else failedPromotedEventCount += 1;
            }
          }
          break;
        case 'hard_timeout_warning':
        case 'daemon_restarted':
          warningEventCount += taskUnits;
          break;
        case 'user_terminated':
        case 'external_killed':
          stoppedEventCount += taskUnits;
          break;
      }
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
      if (!(tool.task_id && settledTaskIds.has(tool.task_id.trim()))) promotedCount += 1;
    } else if (tool.status === 'detached') {
      if (!(tool.task_id && settledTaskIds.has(tool.task_id.trim()))) detachedCount += 1;
    } else if (tool.status === 'handoff') {
      if (!(tool.task_id && settledTaskIds.has(tool.task_id.trim()))) handoffCount += 1;
    } else if (tool.status === 'error') {
      errorCount += 1;
    } else if (tool.status === 'done') {
      // A later successful tool is the UI-level self-heal boundary. Detailed
      // rows still keep their own status; only the aggregate badge recovers.
      errorCount = 0;
    } else if (tool.status === 'incomplete') {
      incompleteCount += 1;
    }

    if (tool.status === 'done' && isBashToolName(tool.name)) {
      const kind: TaskKind = tool.background_kind ?? 'promoted_foreground';
      if (kind === 'detached_service') {
        failedDetachedEventCount = Math.max(0, failedDetachedEventCount - 1);
      } else if (kind === 'user_handoff') {
        failedHandoffEventCount = Math.max(0, failedHandoffEventCount - 1);
      } else {
        failedPromotedEventCount = Math.max(0, failedPromotedEventCount - 1);
      }
    }

    if (shouldComputeDiffForTool(tool)) {
      const diff = computeToolDiffStats(tool.name, tool.output, tool.args, tool.status);
      if (diff) {
        additions += diff.additions;
        deletions += diff.deletions;
      }
    }
  }

  if (counts.size === 0 && (systemEventCount > 0 || progressPulseCount > 0)) {
    firstSeenOrder.push('events');
    counts.set('events', systemEventCount || progressPulseCount);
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
  const hasEventOnlyItems = (systemEventCount > 0 || progressPulseCount > 0) && toolCount === 0;
  let liveCategory: ProcessCategory = hasEventOnlyItems ? 'events' : 'thinking';
  let liveDetail = '';

  if (activeRunningTool) {
    liveCategory = classifyToolProcessCategory(activeRunningTool.name);
    liveDetail = extractToolLiveDetail(activeRunningTool);
  } else if (opts?.isActiveGroupRunning) {
    if (hasEventOnlyItems) {
      liveCategory = 'events';
      liveDetail = latestPulseDetail || (latestReasoningText ? extractReasoningPreview(latestReasoningText) : '');
    } else if (latestReasoningText) {
      liveCategory = 'thinking';
      liveDetail = extractReasoningPreview(latestReasoningText);
    } else if (latestTool) {
      liveCategory = classifyToolProcessCategory(latestTool.name);
      liveDetail = extractToolLiveDetail(latestTool);
    }
  }

  failedEventCount =
    failedPromotedEventCount +
    failedDetachedEventCount +
    failedHandoffEventCount +
    genericFailedEventCount;

  return {
    toolCount,
    reasoningCount,
    runningCount,
    waitingApprovalCount,
    promotedCount,
    detachedCount,
    handoffCount,
    progressPulseCount: opts?.pulseCountOverride ?? progressPulseCount,
    systemEventCount,
    completedEventCount,
    failedEventCount,
    warningEventCount,
    stoppedEventCount,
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
  opts: { isLive: boolean; searchTrim: string; settledTaskIds?: ReadonlySet<string> },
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
  const segmentSettledTaskIds = new Set<string>();
  if (opts.settledTaskIds) {
    for (const taskId of opts.settledTaskIds) segmentSettledTaskIds.add(taskId);
  }
  for (const entry of entries) {
    collectSettledTaskIds(segmentSettledTaskIds, entry.msg.systemEvent);
  }

  const flushPendingProcess = (isTrailingGroup: boolean) => {
    if (pendingProcess.length === 0) return;
    const rawItems = pendingProcess;
    const ownerOrigIndices = [...pendingOrigSet];
    pendingProcess = [];
    pendingOrigSet = new Set<number>();

    const hasSearchHit = Boolean(
      opts.searchTrim && rawItems.some((item) => processItemMatchesSearch(item, opts.searchTrim!)),
    );

    // 连续的相同任务脉冲块合并为一个脉冲块，只保留最新状态并累加脉冲次数；
    // 不同任务的脉冲或被工具/思考/其他事件打断的脉冲保持各自独立块顺序。
    const items: ProcessItem[] = [];
    let lastPulseSig: string | null = null;
    for (const item of rawItems) {
      if (item.kind === 'progress_pulse') {
        const sig = pulseTaskSignature(item.systemEvent);
        const prev = items[items.length - 1];
        if (prev && prev.kind === 'progress_pulse' && lastPulseSig === sig) {
          items[items.length - 1] = {
            ...item,
            key: prev.key,
            pulseCount: prev.pulseCount + item.pulseCount,
          };
          continue;
        }
        lastPulseSig = sig;
        items.push(item);
        continue;
      }
      lastPulseSig = null;
      items.push(item);
    }

    const keyBase = firstEntry.msg.id ?? `idx-${firstEntry.origIdx}`;
    const summary = summarizeProcessItems(items, {
      isActiveGroupRunning: isTrailingGroup && opts.isLive,
      settledTaskIds: segmentSettledTaskIds,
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
    if (entry.msg.role === 'user' && entry.msg.systemEvent) {
      const text = entry.msg.parts
        .map((p) => (p.kind === 'text' ? p.text : ''))
        .join('\n')
        .trim();
      if (entry.msg.systemEvent.kind === 'progress_pulse') {
        pendingProcess.push({
          kind: 'progress_pulse',
          key: entry.msg.id ?? `${entry.origIdx}:pp`,
          text,
          systemEvent: entry.msg.systemEvent,
          pulseCount: 1,
          origIdx: entry.origIdx,
        });
      } else {
        pendingProcess.push({
          kind: 'system_event',
          key: entry.msg.id ?? `${entry.origIdx}:se`,
          msg: entry.msg,
          text,
          systemEvent: entry.msg.systemEvent,
          origIdx: entry.origIdx,
        });
      }
      pendingOrigSet.add(entry.origIdx);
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
        ...(msg.switchEffort ? { effort: msg.switchEffort } : {}),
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
  reconcileProcessCounters(processGroups);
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
          settledTaskIds: segmentSettledTaskIds,
        })
      : null;
  if (turnSummary) {
    turnSummary.progressPulseCount = totalPulseCount;
    turnSummary.failedEventCount = processGroups.reduce(
      (sum, g) => sum + g.summary.failedEventCount,
      0,
    );
  }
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

type CachedTurnSegment = {
  entries: CanvasRecord[];
  origIdxs: number[];
  searchTrim: string;
  settledKey: string;
  segment: AssistantTurnSegment;
};

// Weakly keyed by the first message object so completed historical turns skip
// full re-grouping/summarization on every streaming tick and GC automatically.
const completedTurnSegmentCache = new WeakMap<CanvasRecord, CachedTurnSegment>();

function cloneMutableTurnSegment(segment: AssistantTurnSegment): AssistantTurnSegment {
  // Clone each process_group block once and reuse the same object in both
  // `blocks` and `processGroups` so cross-turn counter reconciliation updates both.
  const blocks = segment.blocks.map((block) =>
    block.kind === 'process_group'
      ? { ...block, summary: { ...block.summary } }
      : block,
  );
  const processGroups = blocks.filter(
    (block): block is ProcessGroupBlock => block.kind === 'process_group',
  );
  return {
    ...segment,
    blocks,
    processGroups,
    turnSummary: segment.turnSummary ? { ...segment.turnSummary } : null,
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
  const visibleSettledTaskIds = new Set<string>();
  for (const entry of visibleMessages) {
    collectSettledTaskIds(visibleSettledTaskIds, entry.msg.systemEvent);
  }
  const settledKey =
    visibleSettledTaskIds.size > 0 ? [...visibleSettledTaskIds].sort().join('\0') : '';

  const flushAssistants = () => {
    if (pendingAssistants.length === 0) return;
    const lastEntry = pendingAssistants[pendingAssistants.length - 1]!;
    const lastAssistant =
      [...pendingAssistants].reverse().find((entry) => entry.msg.role === 'assistant') ??
      lastEntry;
    const isLive = opts.busy && lastAssistant.origIdx === opts.lastNonSystemIdx;
    if (!isLive) {
      const firstMsg = pendingAssistants[0]!.msg;
      const cached = completedTurnSegmentCache.get(firstMsg);
      if (
        cached &&
        cached.searchTrim === searchTrim &&
        cached.settledKey === settledKey &&
        cached.entries.length === pendingAssistants.length &&
        cached.entries.every(
          (m, idx) =>
            m === pendingAssistants[idx]!.msg &&
            cached.origIdxs[idx] === pendingAssistants[idx]!.origIdx,
        )
      ) {
        out.push(cloneMutableTurnSegment(cached.segment));
        pendingAssistants = [];
        return;
      }
      const built = buildAssistantTurnSegment(pendingAssistants, {
        isLive: false,
        searchTrim,
        settledTaskIds: visibleSettledTaskIds,
      });
      completedTurnSegmentCache.set(firstMsg, {
        entries: pendingAssistants.map((entry) => entry.msg),
        origIdxs: pendingAssistants.map((entry) => entry.origIdx),
        searchTrim,
        settledKey,
        segment: cloneMutableTurnSegment(built),
      });
      out.push(built);
      pendingAssistants = [];
      return;
    }
    out.push(
      buildAssistantTurnSegment(pendingAssistants, {
        isLive,
        searchTrim,
        settledTaskIds: visibleSettledTaskIds,
      }),
    );
    pendingAssistants = [];
  };

  // 系统级事件（压缩、通知、限流、模型切换）一律外置：它们是回合间/轮次的
  // 边界标记或轮次属性回执，必须在时间线上独立可见，不随工具/推理折叠。
  for (let [index, entry] of visibleMessages.entries()) {
    if (entry.msg.role === 'user' && entry.msg.systemEvent) {
      // 中断任务卡与进度巡检在“关键细节”模式下统一收入过程折叠组，仅由正文、系统通知、压缩线与模型切换分段。
      pendingAssistants.push(entry);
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
  // 跨回合收尾：后续回合里成功的 bash 同样回扣之前回合残留的脉冲/失败任务计数。
  const allGroups = out.flatMap((item) =>
    item.kind === 'assistant_turn' ? item.processGroups : [],
  );
  if (allGroups.length > 0) {
    reconcileProcessCounters(allGroups);
    for (const item of out) {
      if (item.kind !== 'assistant_turn' || !item.turnSummary) continue;
      item.turnSummary.progressPulseCount = item.processGroups.reduce(
        (sum, g) => sum + g.summary.progressPulseCount,
        0,
      );
      item.turnSummary.failedEventCount = item.processGroups.reduce(
        (sum, g) => sum + g.summary.failedEventCount,
        0,
      );
    }
  }
  return out;
}
