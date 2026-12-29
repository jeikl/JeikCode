import { memo } from 'preact/compat';
import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import type { VNode } from 'preact';
import {
  Activity,
  AlertTriangle,
  Brain,
  ChevronRight,
  CircleCheck,
  CircleStop,
  CircleX,
  Compass,
  FilePlus2,
  FileText,
  Globe,
  Image as ImageIcon,
  ListChecks,
  MessageCircleQuestion,
  Pencil,
  Search,
  Terminal,
  Users,
  Wrench,
  Zap,
} from 'lucide-react';
import type { Lang, MsgKey } from '../../i18n';
import {
  buildWaitGroups,
  classifyToolProcessCategory,
  countWaitGroupCompletedEvents,
  latestActiveProcessItem,
  latestReasoningSingleLine,
  processItemMatchesSearch,
  shouldAutoOpenProcessGroup,
  type AssistantTurnSegment,
  type ProcessCategory,
  type ProcessGroupBlock,
  type ProcessGroupSummary,
  type ProcessItem,
  type TurnAssistantBlock,
  type WaitGroupBlock,
} from '../../lib/processDisplay';
import { resolveInlineStatusMode } from '../../lib/compactionPhase';
import { subtasksFromTaskArgs } from '../../lib/subtasks';
import {
  compactToolDisplay,
  computeToolDiffStats,
  isShortToolDescription,
  isWritingTool,
} from '../../lib/toolDisplay';
import type { ToolRow } from '../../lib/toolRows';
import { useSettings, useT } from '../../settings';
import { Markdown } from '../Markdown';
import {
  AssistantTurnFooter,
  ModelSwitchBadge,
  useTurnFooterActions,
} from './AssistantMessageView';
import { highlightText } from './highlight';
import { NoticeCard } from './NoticeCard';
import { ReasoningBlock } from './ReasoningBlock';
import { SessionTodoPanel } from './SessionTodoPanel';
import { DiffStatBadge } from './ToolBits';
import { SystemEventCard, TaskCommandBar } from './SystemEventCard';
import { ToolGroupSummaryBar, ToolGroupView, ToolStatusTime } from './ToolViews';
import { statusLabelForMode } from './StatusRow';
import { useTaskActions } from './taskActionsContext';

function processClosedLabelKey(category: ProcessCategory): MsgKey {
  return `process.closed.${category}` as MsgKey;
}

function processRunningLabelKey(category: ProcessCategory): MsgKey {
  return `process.running.${category}` as MsgKey;
}

function formatCategorySummary(
  summary: ProcessGroupSummary,
  lang: Lang,
  t: (key: MsgKey, params?: Record<string, string | number>) => string,
): string {
  const cats = summary.rankedCategories;
  if (cats.length === 0) {
    return t('process.closed.thinking');
  }
  const labels = cats.slice(0, 3).map((cat) => t(processClosedLabelKey(cat)));
  const normalizeNext = (first: string, next: string): string => {
    if ((lang === 'zh' || lang === 'zh-TW') && first.startsWith('已') && next.startsWith('已')) {
      return next.slice(1);
    }
    if (lang === 'en' && next.length > 0) {
      return next.charAt(0).toLowerCase() + next.slice(1);
    }
    return next;
  };

  let joined: string;
  if (labels.length === 1) {
    joined = labels[0]!;
  } else if (labels.length === 2) {
    joined = t('process.joinTwo', {
      a: labels[0]!,
      b: normalizeNext(labels[0]!, labels[1]!),
    });
  } else {
    joined = t('process.joinThree', {
      a: labels[0]!,
      b: normalizeNext(labels[0]!, labels[1]!),
      c: normalizeNext(labels[1]!, labels[2]!),
    });
  }
  if (cats.length > 3) {
    return t('process.joinMore', { list: joined });
  }
  return joined;
}

function ProcessCategoryIcon({ category }: { category: ProcessCategory }) {
  const props = { size: 13.5, strokeWidth: 1.9, 'aria-hidden': true as const };
  switch (category) {
    case 'thinking':
      return <Brain {...props} />;
    case 'read':
      return <FileText {...props} />;
    case 'read_image':
      return <ImageIcon {...props} />;
    case 'search':
      return <Search {...props} />;
    case 'edit':
      return <Pencil {...props} />;
    case 'write':
      return <FilePlus2 {...props} />;
    case 'commands':
      return <Terminal {...props} />;
    case 'web_search':
      return <Globe {...props} />;
    case 'web_fetch':
      return <Compass {...props} />;
    case 'subagents':
      return <Users {...props} />;
    case 'plan':
      return <ListChecks {...props} />;
    case 'questions':
      return <MessageCircleQuestion {...props} />;
    case 'events':
      return <Zap {...props} />;
    case 'tools':
    default:
      return <Wrench {...props} />;
  }
}

function ProcessSummaryBadges({
  summary,
  t,
}: {
  summary: ProcessGroupSummary;
  t: (key: MsgKey, params?: Record<string, string | number>) => string;
}) {
  const stepTotal =
    summary.toolCount > 0
      ? summary.toolCount
      : summary.systemEventCount > 0
        ? summary.systemEventCount
        : summary.progressPulseCount > 0
          ? 0
          : 0;
  const hasStats =
    stepTotal > 0 ||
    summary.additions > 0 ||
    summary.deletions > 0 ||
    summary.waitingApprovalCount > 0 ||
    summary.promotedCount > 0 ||
    summary.detachedCount > 0 ||
    summary.handoffCount > 0 ||
    summary.progressPulseCount > 0 ||
    summary.systemEventCount > 0 ||
    summary.errorCount > 0 ||
    summary.incompleteCount > 0;
  if (!hasStats) return null;
  return (
    <span class="process-summary-meta">
      {stepTotal > 0 && (
        <>
          <span class="process-group-sep" aria-hidden="true">·</span>
          <span class="process-step-count">
            {t('process.stepCount', { n: stepTotal })}
          </span>
        </>
      )}
      {(summary.additions > 0 || summary.deletions > 0) && (
        <DiffStatBadge additions={summary.additions} deletions={summary.deletions} />
      )}
      {summary.waitingApprovalCount > 0 && (
        <span class="tool-group-badge warning">
          {summary.waitingApprovalCount} {t('tool.waiting')}
        </span>
      )}
      {summary.promotedCount > 0 && (
        <span
          class="tool-group-badge promoted"
          title={t('process.promotedSummary', { count: summary.promotedCount })}
          aria-label={t('process.promotedSummary', { count: summary.promotedCount })}
        >
          <span class="task-kind-dot kind-promoted" aria-hidden="true" />
          <span class="notranslate" translate={false}>{summary.promotedCount}</span>
        </span>
      )}
      {summary.detachedCount > 0 && (
        <span
          class="tool-group-badge detached"
          title={t('process.detachedSummary', { count: summary.detachedCount })}
          aria-label={t('process.detachedSummary', { count: summary.detachedCount })}
        >
          <span class="task-kind-dot kind-detached" aria-hidden="true" />
          <span class="notranslate" translate={false}>{summary.detachedCount}</span>
        </span>
      )}
      {summary.handoffCount > 0 && (
        <span
          class="tool-group-badge handoff"
          title={t('process.handoffSummary', { count: summary.handoffCount })}
          aria-label={t('process.handoffSummary', { count: summary.handoffCount })}
        >
          <span class="task-kind-dot kind-handoff" aria-hidden="true" />
          <span class="notranslate" translate={false}>{summary.handoffCount}</span>
        </span>
      )}
      {summary.progressPulseCount > 0 && (
        <span
          class="tool-group-badge pulse"
          title={t('process.pulseCount', { count: summary.progressPulseCount })}
          aria-label={t('process.pulseCount', { count: summary.progressPulseCount })}
        >
          <Activity size={11} strokeWidth={2.2} aria-hidden="true" />
          <span class="notranslate" translate={false}>{summary.progressPulseCount}</span>
        </span>
      )}
      {summary.completedEventCount > 0 && (
        <span
          class="tool-group-badge ev-completed"
          title={t('systemEvent.header.taskCompleted')}
          aria-label={t('systemEvent.header.taskCompleted')}
        >
          <CircleCheck size={11} strokeWidth={2.2} aria-hidden="true" />
          <span class="notranslate" translate={false}>{summary.completedEventCount}</span>
        </span>
      )}
      {summary.failedEventCount > 0 && (
        <span
          class="tool-group-badge ev-failed"
          title={t('systemEvent.header.taskFailed')}
          aria-label={t('systemEvent.header.taskFailed')}
        >
          <CircleX size={11} strokeWidth={2.2} aria-hidden="true" />
          <span class="notranslate" translate={false}>{summary.failedEventCount}</span>
        </span>
      )}
      {summary.warningEventCount > 0 && (
        <span
          class="tool-group-badge ev-warning"
          title={t('systemEvent.header.hardTimeoutWarning')}
          aria-label={t('systemEvent.header.hardTimeoutWarning')}
        >
          <AlertTriangle size={11} strokeWidth={2.2} aria-hidden="true" />
          <span class="notranslate" translate={false}>{summary.warningEventCount}</span>
        </span>
      )}
      {summary.stoppedEventCount > 0 && (
        <span
          class="tool-group-badge ev-stopped"
          title={t('systemEvent.header.userTerminated')}
          aria-label={t('systemEvent.header.userTerminated')}
        >
          <CircleStop size={11} strokeWidth={2.2} aria-hidden="true" />
          <span class="notranslate" translate={false}>{summary.stoppedEventCount}</span>
        </span>
      )}
      {summary.errorCount > 0 && (
        <span
          class="tool-group-badge error"
          title={t('tool.failed')}
          aria-label={t('tool.failed')}
        >
          {summary.errorCount}
        </span>
      )}
      {summary.incompleteCount > 0 && (
        <span
          class="tool-group-badge warning"
          title={`${summary.incompleteCount} ${t('tool.incomplete')}`}
          aria-label={`${summary.incompleteCount} ${t('tool.incomplete')}`}
        >
          {summary.incompleteCount}
        </span>
      )}
    </span>
  );
}

function ProcessPulseRow({
  item,
  sessionId,
  search,
}: {
  item: Extract<ProcessItem, { kind: 'progress_pulse' }>;
  sessionId?: string;
  search: string;
}) {
  const t = useT();
  const tasks = item.systemEvent.tasks;
  if (tasks.length === 0) return null;
  const isHandoffUpdate = tasks.every((task) => task.kind === 'user_handoff');
  const pulseTitle = t(
    isHandoffUpdate ? 'systemEvent.header.taskUpdate' : 'systemEvent.header.progressPulse',
  );
  if (tasks.length === 1) {
    const task = tasks[0]!;
    return (
      <TaskCommandBar
        task={task}
        sessionId={sessionId}
        search={search}
        showMetaPills
        tone="sky"
        statusIcon={<Activity size={13.5} strokeWidth={2.05} />}
        statusTitle={pulseTitle}
        pulseCount={isHandoffUpdate ? undefined : item.pulseCount}
        variant="card"
      />
    );
  }
  return (
    <div class="process-pulse-tasks" dir="auto">
      {tasks.map((task, idx) => (
        <TaskCommandBar
          key={`${task.task_id}:${idx}`}
          task={task}
          sessionId={sessionId}
          search={search}
          showMetaPills
          tone="sky"
          statusIcon={<Activity size={13.5} strokeWidth={2.05} />}
          statusTitle={pulseTitle}
          pulseCount={isHandoffUpdate ? undefined : item.pulseCount}
          variant="card"
        />
      ))}
    </div>
  );
}

function WaitGroupView({
  group,
  search,
  sessionId,
  registerRef,
  fullDetails,
}: {
  group: WaitGroupBlock;
  search: string;
  sessionId: string | undefined;
  registerRef: (origIdx: number, el: HTMLElement | null) => void;
  fullDetails: boolean;
}) {
  const t = useT();
  const searchTrim = search.trim().toLowerCase();
  const searchHit = useMemo(
    () =>
      Boolean(
        searchTrim && group.items.some((item) => processItemMatchesSearch(item, searchTrim)),
      ),
    [group.items, searchTrim],
  );
  const [open, setOpen] = useState(false);
  const completedEventCount = useMemo(
    () => countWaitGroupCompletedEvents(group.items),
    [group.items],
  );
  useEffect(() => {
    if (searchHit) setOpen(true);
  }, [searchHit]);
  return (
    <div class={'wait-group-block' + (open ? ' is-open' : '')} data-wait-group={group.key}>
      <button
        type="button"
        class="process-group-toggle wait-group-toggle"
        aria-expanded={open}
        aria-label={open ? t('process.collapseGroup') : t('process.expandGroup')}
        onClick={() => setOpen((v) => !v)}
      >
        <span class="process-group-icon" aria-hidden="true">
          <Activity size={13.5} strokeWidth={1.9} />
        </span>
        <span class="process-group-headline">
          <span class="wait-group-label notranslate" translate={false}>
            wait ×{group.waitCount}
          </span>
          {completedEventCount > 0 && (
            <span
              class="tool-group-badge ev-completed"
              title={t('systemEvent.header.taskCompleted')}
              aria-label={t('systemEvent.header.taskCompleted')}
            >
              <CircleCheck size={11} strokeWidth={2.2} aria-hidden="true" />
              <span class="notranslate" translate={false}>{completedEventCount}</span>
            </span>
          )}
          <span class={'process-group-chevron' + (open ? ' expanded' : '')} aria-hidden="true">
            <ChevronRight size={13.5} strokeWidth={1.9} />
          </span>
        </span>
      </button>
      {open && (
        <div class="wait-group-body process-group-body">
          {renderProcessItems(group.items, search, sessionId, registerRef, null, 0, {
            disableWaitGroups: true,
            forceReasoningExpanded: fullDetails,
          })}
        </div>
      )}
    </div>
  );
}

function renderProcessItems(
  items: ProcessItem[],
  search: string,
  sessionId: string | undefined,
  registerRef: (origIdx: number, el: HTMLElement | null) => void,
  toolBatchExpanded: boolean | null,
  toolBatchVersion: number,
  opts?: { disableWaitGroups?: boolean; forceReasoningExpanded?: boolean },
): VNode[] {
  const waitGroupByStart = new Map<number, WaitGroupBlock>();
  if (!opts?.disableWaitGroups) {
    for (const group of buildWaitGroups(items)) {
      waitGroupByStart.set(group.startIndex, group);
    }
  }
  const out: VNode[] = [];
  let i = 0;
  while (i < items.length) {
    const waitGroup = waitGroupByStart.get(i);
    if (waitGroup) {
      out.push(
        <WaitGroupView
          key={waitGroup.key}
          group={waitGroup}
          search={search}
          sessionId={sessionId}
          registerRef={registerRef}
          fullDetails={Boolean(opts?.forceReasoningExpanded)}
        />,
      );
      i = waitGroup.endIndex;
      continue;
    }
    const item = items[i]!;
    if (item.kind === 'reasoning') {
      const owner = item.origIdx;
      out.push(
        <div
          key={item.key}
          class="process-entry-anchor"
          ref={(el) => registerRef(owner, el)}
        >
          <ReasoningBlock
            text={item.text}
            search={search}
            forceExpanded={Boolean(opts?.forceReasoningExpanded)}
          />
        </div>,
      );
      i += 1;
      continue;
    }
    if (item.kind === 'notice') {
      const owner = item.origIdx;
      const isCompaction =
        item.part.noticeKind === 'compaction' ||
        (typeof item.part.eventId === 'string' && item.part.eventId.startsWith('compact:')) ||
        item.key.startsWith('compact:');
      out.push(
        <div
          key={item.key}
          class="process-entry-anchor"
          ref={(el) => registerRef(owner, el)}
        >
          {isCompaction ? (
            <div class="compaction-marker-row" role="note">
              <span class="compaction-marker-line" aria-hidden="true" />
              <span class="compaction-marker-text">
                {highlightText(item.part.text, search)}
              </span>
              <span class="compaction-marker-line" aria-hidden="true" />
            </div>
          ) : (
            <NoticeCard
              text={item.part.text}
              kind={item.part.noticeKind}
              severity={item.part.severity}
              status={item.part.status}
              search={search}
            />
          )}
        </div>,
      );
      i += 1;
      continue;
    }
    if (item.kind === 'rate_limited') {
      const owner = item.origIdx;
      out.push(
        <div
          key={item.key}
          class="process-entry-anchor"
          ref={(el) => registerRef(owner, el)}
        >
          <div class="rate-limited-notice">
            {highlightText(item.text, search)}
          </div>
        </div>,
      );
      i += 1;
      continue;
    }
    if (item.kind === 'model_switch') {
      const owner = item.origIdx;
      out.push(
        <div
          key={item.key}
          class="process-entry-anchor"
          ref={(el) => registerRef(owner, el)}
        >
          <ModelSwitchBadge model={item.model} effort={item.effort} />
        </div>,
      );
      i += 1;
      continue;
    }
    if (item.kind === 'progress_pulse') {
      const owner = item.origIdx;
      out.push(
        <div
          key={item.key}
          class="process-entry-anchor"
          ref={(el) => registerRef(owner, el)}
        >
          <ProcessPulseRow item={item} sessionId={sessionId} search={search} />
        </div>,
      );
      i += 1;
      continue;
    }
    if (item.kind === 'system_event') {
      const owner = item.origIdx;
      out.push(
        <div
          key={item.key}
          class="process-entry-anchor"
        >
          <SystemEventCard
            msg={item.msg}
            sessionId={sessionId}
            search={search}
            cardRef={(el) => registerRef(owner, el)}
          />
        </div>,
      );
      i += 1;
      continue;
    }
    const groupKey = item.key;
    const owner = item.origIdx;
    const tools: ToolRow[] = [];
    while (i < items.length && items[i]!.kind === 'tool') {
      tools.push((items[i] as Extract<ProcessItem, { kind: 'tool' }>).tool);
      i += 1;
    }
    if (tools.length > 0) {
      out.push(
        <div
          key={`pt-${groupKey}`}
          class="process-entry-anchor"
          ref={(el) => registerRef(owner, el)}
        >
          <ToolGroupView
            tools={tools}
            search={search}
            showHeader={false}
            forceExpanded={toolBatchExpanded}
            forceVersion={toolBatchVersion}
          />
        </div>,
      );
    }
  }
  return out;
}

function computeLiveToolDiffStats(tool: ToolRow) {
  // 折叠行右侧只给成功的写入类工具显示 +N -M；只读 shell diff 与失败写工具不进入折叠行。
  return isWritingTool(tool.name, tool.args)
    ? computeToolDiffStats(tool.name, tool.output, tool.args, tool.status)
    : null;
}

const PROCESS_BODY_BOTTOM_SLACK = 48;

function processItemEqual(a: ProcessItem, b: ProcessItem): boolean {
  if (a === b) return true;
  if (a.kind !== b.kind || a.key !== b.key || a.origIdx !== b.origIdx) return false;
  if (a.kind === 'tool' && b.kind === 'tool') return a.tool === b.tool;
  if (a.kind === 'reasoning' && b.kind === 'reasoning') return a.text === b.text;
  if (a.kind === 'rate_limited' && b.kind === 'rate_limited') return a.text === b.text;
  if (a.kind === 'notice' && b.kind === 'notice') return a.part === b.part;
  if (a.kind === 'model_switch' && b.kind === 'model_switch') {
    return a.model === b.model && a.effort === b.effort;
  }
  return false;
}

function processGroupEqual(a: ProcessGroupBlock, b: ProcessGroupBlock): boolean {
  if (a === b) return true;
  if (
    a.key !== b.key ||
    a.hasSearchHit !== b.hasSearchHit ||
    a.items.length !== b.items.length ||
    a.summary.runningCount !== b.summary.runningCount ||
    a.summary.errorCount !== b.summary.errorCount ||
    a.summary.toolCount !== b.summary.toolCount
  ) {
    return false;
  }
  for (let i = 0; i < a.items.length; i++) {
    if (!processItemEqual(a.items[i], b.items[i])) return false;
  }
  return true;
}

function turnBlockEqual(a: TurnAssistantBlock, b: TurnAssistantBlock): boolean {
  if (a === b) return true;
  if (a.kind !== b.kind || a.key !== b.key) return false;
  if (a.kind === 'process_group' && b.kind === 'process_group') return processGroupEqual(a, b);
  if (a.kind === 'reply' && b.kind === 'reply') return a.text === b.text && a.origIdx === b.origIdx;
  if (a.kind === 'notice' && b.kind === 'notice') return a.part === b.part && a.origIdx === b.origIdx;
  if (a.kind === 'rate_limited' && b.kind === 'rate_limited') {
    return a.text === b.text && a.origIdx === b.origIdx;
  }
  if (a.kind === 'model_switch' && b.kind === 'model_switch') {
    return a.model === b.model && a.effort === b.effort && a.origIdx === b.origIdx;
  }
  return false;
}

function turnSegmentEqual(a: AssistantTurnSegment, b: AssistantTurnSegment): boolean {
  if (a === b) return true;
  if (
    a.key !== b.key ||
    a.isLive !== b.isLive ||
    a.hasEmptyLivePlaceholder !== b.hasEmptyLivePlaceholder ||
    a.hasSearchHitInProcess !== b.hasSearchHitInProcess ||
    a.trailingTodos !== b.trailingTodos ||
    a.footerEntry.origIdx !== b.footerEntry.origIdx ||
    a.footerEntry.msg !== b.footerEntry.msg ||
    a.blocks.length !== b.blocks.length
  ) {
    return false;
  }
  for (let i = 0; i < a.blocks.length; i++) {
    if (!turnBlockEqual(a.blocks[i], b.blocks[i])) return false;
  }
  return true;
}

interface ProcessGroupCardProps {
  group: ProcessGroupBlock;
  sessionId?: string;
  search: string;
  allowLiveAnimation?: boolean;
  registerRef: (origIdx: number, el: HTMLElement | null) => void;
}

interface TurnKeyDetailsViewProps {
  segment: AssistantTurnSegment;
  isLastVisibleTurn: boolean;
  isLastInTurn: boolean;
  busy: boolean;
  timeLabel?: string;
  timeFull?: string;
  liveAnchorMs?: number;
  livePausedAtMs?: number | null;
  livePausedOffsetMs?: number;
  turnTotalMs?: number;
  turnLastText: string;
  turnAllText: string;
  isCompacting?: boolean;
  isSleeping?: boolean;
  search: string;
  sessionId?: string;
  onRegisterMatchRef: (origIdx: number, el: HTMLElement | null) => void;
  onRegenerate?: () => void;
  onFork?: (anchorEl: HTMLElement) => void;
  onDelete?: () => void;
  cwd?: string;
}

function processGroupPropsEqual(prev: ProcessGroupCardProps, next: ProcessGroupCardProps): boolean {
  return (
    prev.sessionId === next.sessionId &&
    prev.search === next.search &&
    (prev.allowLiveAnimation ?? true) === (next.allowLiveAnimation ?? true) &&
    processGroupEqual(prev.group, next.group)
  );
}

function turnKeyDetailsPropsEqual(
  prev: TurnKeyDetailsViewProps,
  next: TurnKeyDetailsViewProps,
): boolean {
  return (
    prev.isLastVisibleTurn === next.isLastVisibleTurn &&
    prev.isLastInTurn === next.isLastInTurn &&
    prev.busy === next.busy &&
    prev.timeLabel === next.timeLabel &&
    prev.timeFull === next.timeFull &&
    prev.liveAnchorMs === next.liveAnchorMs &&
    prev.livePausedAtMs === next.livePausedAtMs &&
    prev.livePausedOffsetMs === next.livePausedOffsetMs &&
    prev.turnTotalMs === next.turnTotalMs &&
    prev.turnLastText === next.turnLastText &&
    prev.turnAllText === next.turnAllText &&
    prev.isCompacting === next.isCompacting &&
    prev.isSleeping === next.isSleeping &&
    prev.search === next.search &&
    prev.sessionId === next.sessionId &&
    prev.cwd === next.cwd &&
    Boolean(prev.onRegenerate) === Boolean(next.onRegenerate) &&
    Boolean(prev.onFork) === Boolean(next.onFork) &&
    Boolean(prev.onDelete) === Boolean(next.onDelete) &&
    turnSegmentEqual(prev.segment, next.segment)
  );
}

export const ProcessGroupCard = memo(function ProcessGroupCard({
  group,
  sessionId,
  search,
  allowLiveAnimation,
  registerRef,
}: ProcessGroupCardProps) {
  const { t, lang } = useSettings();
  const autoOpenTrigger = shouldAutoOpenProcessGroup(group);
  const [open, setOpen] = useState<boolean>(() => autoOpenTrigger);
  const bodyRef = useRef<HTMLDivElement>(null);
  const followBottomRef = useRef<boolean>(true);
  const [toolBatchExpanded, setToolBatchExpanded] = useState<boolean | null>(null);
  const [toolBatchVersion, setToolBatchVersion] = useState(0);
  const allGroupTools = useMemo(
    () =>
      group.items
        .filter((it): it is Extract<ProcessItem, { kind: 'tool' }> => it.kind === 'tool')
        .map((it) => it.tool),
    [group.items],
  );

  useEffect(() => {
    if (autoOpenTrigger) {
      followBottomRef.current = true;
      setOpen(true);
    }
  }, [autoOpenTrigger]);

  const { summary } = group;
  // Gate running chrome/shimmer to the live trailing process group so settled turns
  // and closed earlier groups inside a long turn never spin 19+ animations at once.
  const isActiveRunning = summary.isRunning && (allowLiveAnimation ?? true);
  const latestItem = latestActiveProcessItem(group.items);
  const liveScrollStamp = `${group.items.length}:${summary.runningCount}:${
    latestItem
      ? latestItem.kind === 'reasoning'
        ? `r:${latestItem.text.length}`
        : latestItem.kind === 'tool'
          ? `t:${latestItem.tool.id}:${latestItem.tool.status}:${latestItem.tool.output?.length ?? 0}:${latestItem.tool.progress?.length ?? 0}:${latestItem.tool.subtasks?.length ?? 0}`
          : 'capsule'
      : 'empty'
  }`;

  const handleBodyScroll = () => {
    const el = bodyRef.current;
    if (!el) return;
    followBottomRef.current =
      el.scrollHeight - el.scrollTop - el.clientHeight <= PROCESS_BODY_BOTTOM_SLACK;
  };

  useEffect(() => {
    if (!open) return;
    const el = bodyRef.current;
    if (!el || !followBottomRef.current) return;
    const raf = window.requestAnimationFrame(() => {
      if (bodyRef.current && followBottomRef.current) {
        bodyRef.current.scrollTop = bodyRef.current.scrollHeight;
      }
    });
    return () => window.cancelAnimationFrame(raf);
  }, [open, liveScrollStamp]);

  const liveTool =
    isActiveRunning && latestItem?.kind === 'tool' ? latestItem.tool : null;
  const liveReasoning =
    latestItem?.kind === 'reasoning' &&
    summary.systemEventCount === 0 &&
    summary.progressPulseCount === 0 &&
    (isActiveRunning || summary.toolCount === 0)
      ? latestItem
      : null;

  let primaryCat: ProcessCategory;
  if (liveTool) {
    primaryCat = classifyToolProcessCategory(liveTool.name);
  } else if (liveReasoning) {
    primaryCat = 'thinking';
  } else if (isActiveRunning) {
    primaryCat = summary.liveCategory;
  } else {
    primaryCat = summary.rankedCategories[0] ?? 'thinking';
  }

  let headerMain: VNode;
  let badgesSummary: ProcessGroupSummary = summary;

  if (liveTool) {
    const subtasks =
      liveTool.subtasks && liveTool.subtasks.length > 0
        ? liveTool.subtasks
        : liveTool.name === 'task'
          ? subtasksFromTaskArgs(liveTool.args || '')
          : null;
    const compactDisplay = compactToolDisplay(liveTool.name, liveTool.args || '', {
      subtaskCount: subtasks?.length,
      firstSubtaskDescription: subtasks?.[0]?.description || subtasks?.[0]?.label,
      running: liveTool.status === 'pending' && liveTool.duration_ms == null,
    });
    const liveParamRaw = compactDisplay.params.map((p) => p.text).join('').trim();
    const fallbackProgress = !liveParamRaw && liveTool.progress ? liveTool.progress : '';
    const liveDiff = computeLiveToolDiffStats(liveTool);
    // 当前运行工具自带差异徽章时隐藏组级汇总差异，避免同一行出现双份 +N -M。
    if (liveDiff) {
      badgesSummary = { ...summary, additions: 0, deletions: 0 };
    }
    headerMain = (
      <>
        <span
          class={
            'process-live-tool-desc notranslate' +
            ((compactDisplay.isShort ?? isShortToolDescription(compactDisplay.description))
              ? ' is-short'
              : '') +
            (liveTool.status === 'pending' && liveTool.started_at == null
              ? ' codex-shimmer-status'
              : '')
          }
          translate={false}
          title={liveTool.name}
        >
          {compactDisplay.description.map((part, i) => (
            <span key={i} class={'tool-tone-' + part.tone}>
              {highlightText(part.text, search)}
            </span>
          ))}
        </span>
        {compactDisplay.params.length > 0 ? (
          <span
            class="process-live-tool-param notranslate"
            translate={false}
            title={liveParamRaw}
          >
            {compactDisplay.params.map((part, i) => (
              <span key={i} class={'tool-tone-' + part.tone}>
                {highlightText(part.text, search)}
              </span>
            ))}
          </span>
        ) : (
          fallbackProgress && (
            <span class="process-live-tool-param" title={fallbackProgress}>
              {highlightText(fallbackProgress, search)}
            </span>
          )
        )}
        {liveDiff && (
          <DiffStatBadge additions={liveDiff.additions} deletions={liveDiff.deletions} />
        )}
        <ToolStatusTime tool={liveTool} />
      </>
    );
  } else if (liveReasoning) {
    const singleLine = latestReasoningSingleLine(liveReasoning.text);
    const reasoningOnly = summary.toolCount === 0;
    const label = reasoningOnly
      ? t(isActiveRunning ? 'process.reasoningOnlyRunning' : 'process.reasoningOnlyClosed')
      : t('chat.thinking');
    headerMain = (
      <>
        <span class={'process-group-label' + (isActiveRunning ? ' codex-shimmer-status' : '')}>
          {label}
        </span>
        {!open && singleLine && (
          <span class="process-live-reasoning-preview" title={liveReasoning.text}>
            {singleLine}
          </span>
        )}
      </>
    );
  } else {
    const titleText = isActiveRunning
      ? t(processRunningLabelKey(summary.liveCategory))
      : formatCategorySummary(summary, lang, t);
    const detailText = isActiveRunning ? summary.liveDetail : '';
    headerMain = (
      <>
        <span class={'process-group-label' + (isActiveRunning ? ' codex-shimmer-status' : '')}>
          {titleText}
        </span>
        {detailText && (
          <>
            <span class="process-group-sep" aria-hidden="true">·</span>
            <span class="process-group-detail" title={detailText}>
              {detailText}
            </span>
          </>
        )}
      </>
    );
  }

  return (
    <div
      class={
        'process-group-card' +
        (open ? ' is-open' : '') +
        (isActiveRunning ? ' is-running' : '') +
        (summary.hasAttention ? ' has-attention' : '')
      }
      data-process-group={group.key}
    >
      <button
        type="button"
        class="process-group-toggle"
        aria-expanded={open}
        aria-label={open ? t('process.collapseGroup') : t('process.expandGroup')}
        onClick={() =>
          setOpen((v) => {
            const next = !v;
            if (next) {
              followBottomRef.current = true;
            }
            return next;
          })
        }
      >
        <span class="process-group-icon" aria-hidden="true">
          <ProcessCategoryIcon category={primaryCat} />
        </span>
        <span class="process-group-headline">
          {headerMain}
          <ProcessSummaryBadges summary={badgesSummary} t={t} />
          <span
            class={'process-group-chevron' + (open ? ' expanded' : '')}
            aria-hidden="true"
          >
            <ChevronRight size={13.5} strokeWidth={1.9} />
          </span>
        </span>
      </button>
      {open && (
        <div
          class="process-group-body"
          ref={bodyRef}
          onScroll={handleBodyScroll}
        >
          {allGroupTools.length > 1 && (
            <ToolGroupSummaryBar
              tools={allGroupTools}
              onExpandAll={() => {
                setToolBatchExpanded(true);
                setToolBatchVersion((v) => v + 1);
              }}
              onCollapseAll={() => {
                setToolBatchExpanded(false);
                setToolBatchVersion((v) => v + 1);
              }}
            />
          )}
          {renderProcessItems(
            group.items,
            search,
            sessionId,
            registerRef,
            toolBatchExpanded,
            toolBatchVersion,
          )}
        </div>
      )}
    </div>
  );
}, processGroupPropsEqual);

/**
 * Renders one Turn segment of consecutive assistant messages in Key Details mode:
 * Single-level chronological process groups (continuous thinking + tools merged
 * automatically; 1 click directly expands full step details with zero nested bars).
 */
export const TurnKeyDetailsView = memo(function TurnKeyDetailsView({
  segment,
  isLastVisibleTurn,
  isLastInTurn,
  busy,
  timeLabel,
  timeFull,
  liveAnchorMs,
  livePausedAtMs,
  livePausedOffsetMs,
  turnTotalMs,
  turnLastText,
  turnAllText,
  isCompacting,
  isSleeping,
  search,
  sessionId,
  onRegisterMatchRef,
  onRegenerate,
  onFork,
  onDelete,
  cwd,
}: TurnKeyDetailsViewProps) {
  const { t } = useSettings();
  const { footerEntry } = segment;
  const streaming = segment.isLive && busy;

  const cls =
    'timeline-message dot-brand turn-key-details-turn' +
    (streaming ? ' dot-blink' : '') +
    (isLastVisibleTurn ? ' is-last' : '') +
    (busy && segment.isLive ? ' is-live' : '');

  const showDoneTime = !streaming && !!timeLabel;
  const showDoneFallbackTime = !timeLabel && !streaming && turnTotalMs != null;
  const showLiveTime = streaming && (liveAnchorMs != null || segment.entries.some((e) => e.msg.elapsedMs != null));
  // 仅在整轮真正收尾的分段渲染底部操作栏，避免被前置系统事件卡截断的中间分段保留 24px 隐藏空行导致大留白。
  const copyBtn = useTurnFooterActions({
    visible: isLastInTurn && !streaming,
    turnLastText,
    turnAllText,
    onRegenerate,
    onFork,
    onDelete,
  });

  const childRefsRef = useRef<Record<number, HTMLElement | null>>({});

  const registerItemRef = (origIdx: number, el: HTMLElement | null) => {
    childRefsRef.current[origIdx] = el;
    onRegisterMatchRef(origIdx, el);
  };

  // Fallback binding for origIdx whose element may currently be collapsed.
  const bindContainerRef = (el: HTMLElement | null) => {
    for (const e of segment.entries) {
      if (!childRefsRef.current[e.origIdx]) {
        onRegisterMatchRef(e.origIdx, el);
      }
    }
  };

  const lastProcessIdx = segment.blocks.reduce(
    (last, b, idx) => (b.kind === 'process_group' ? idx : last),
    -1,
  );

  return (
    <div class={cls} ref={bindContainerRef}>
      {segment.blocks.map((block, blockIdx) => {
        if (block.kind === 'process_group') {
          return (
            <ProcessGroupCard
              key={block.key}
              group={block}
              sessionId={sessionId}
              search={search}
              allowLiveAnimation={streaming && blockIdx === lastProcessIdx}
              registerRef={registerItemRef}
            />
          );
        }
        if (block.kind === 'reply') {
          return (
            <div
              key={block.key}
              class="turn-reply-segment"
              ref={(el) => registerItemRef(block.origIdx, el)}
            >
              <Markdown content={block.text} search={search} cwd={cwd} targetContext="chat" />
            </div>
          );
        }
        if (block.kind === 'notice') {
          return (
            <div
              key={block.key}
              class="turn-notice-segment"
              ref={(el) => registerItemRef(block.origIdx, el)}
            >
              <NoticeCard
                text={block.part.text}
                kind={block.part.noticeKind}
                severity={block.part.severity}
                status={block.part.status}
                search={search}
              />
            </div>
          );
        }
        if (block.kind === 'rate_limited') {
          return (
            <div
              class="rate-limited-notice"
              key={block.key}
              ref={(el) => registerItemRef(block.origIdx, el)}
            >
              {highlightText(block.text, search)}
            </div>
          );
        }
        if (block.kind === 'model_switch') {
          return (
            <div
              key={block.key}
              class="turn-notice-segment"
              ref={(el) => registerItemRef(block.origIdx, el)}
            >
              <ModelSwitchBadge model={block.model} effort={block.effort} />
            </div>
          );
        }
        return null;
      })}

      {(() => {
        const inlineStatus = resolveInlineStatusMode({
          streaming,
          hasContent: !segment.hasEmptyLivePlaceholder,
          isTailVisible: isLastVisibleTurn,
          compacting: isCompacting,
          sleeping: isSleeping,
        });
        if (!inlineStatus) return null;
        return (
          <span
            class="codex-shimmer-status"
            aria-live="polite"
            style={
              segment.hasEmptyLivePlaceholder
                ? undefined
                : { display: 'block', marginTop: '6px' }
            }
          >
            {statusLabelForMode(t, inlineStatus)}
          </span>
        );
      })()}

      {segment.trailingTodos && segment.trailingTodos.length > 0 && (
        <SessionTodoPanel items={segment.trailingTodos} embedded />
      )}

      <AssistantTurnFooter
        showDoneTime={showDoneTime}
        showDoneFallbackTime={showDoneFallbackTime}
        showLiveTime={showLiveTime}
        timeLabel={timeLabel}
        timeFull={timeFull}
        turnTotalMs={turnTotalMs}
        liveAnchorMs={liveAnchorMs}
        livePausedAtMs={livePausedAtMs}
        livePausedOffsetMs={livePausedOffsetMs}
        readOnly={isLastInTurn && footerEntry.msg.readOnly === true}
        readOnlyReason={footerEntry.msg.readOnlyReason}
        copyBtn={copyBtn}
      />
    </div>
  );
}, turnKeyDetailsPropsEqual);
