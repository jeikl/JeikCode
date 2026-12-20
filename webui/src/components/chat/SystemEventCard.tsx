import type { JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import {
  Activity,
  Check,
  ChevronRight,
  CircleCheck,
  CircleStop,
  CircleX,
  Copy,
  Hourglass,
  PowerOff,
  RotateCcw,
} from 'lucide-react';
import type { SystemEventKind, SystemEventMeta, SystemEventTaskRef } from '../../api';
import type { MsgKey } from '../../i18n';
import type { CanvasRecord } from '../../lib/canvas/records';
import { copyTextToClipboard } from '../../lib/clipboard';
import { formatTurnElapsed } from '../../lib/turnTimer';
import { useT } from '../../settings';
import { showToast } from '../Toast';
import { highlightText } from './highlight';
import { useTaskActions } from './taskActionsContext';

function taskKindClass(
  task: Pick<SystemEventTaskRef, 'kind' | 'pty'>,
): 'promoted' | 'detached' | 'handoff' | 'agent-pty' {
  if (task.pty === true) return 'agent-pty';
  if (task.kind === 'detached_service') return 'detached';
  if (task.kind === 'user_handoff') return 'handoff';
  return 'promoted';
}

function taskKindKey(kind: SystemEventTaskRef['kind'], pty?: boolean): MsgKey {
  if (kind === 'detached_service') {
    return pty ? 'systemEvent.kind.agentPty' : 'systemEvent.kind.detachedService';
  }
  if (kind === 'user_handoff') return 'systemEvent.kind.userHandoff';
  return 'systemEvent.kind.promotedForeground';
}

export type CardTone = 'green' | 'rose' | 'amber' | 'neutral' | 'sky';

function headerKeyForKind(kind: SystemEventKind): MsgKey {
  switch (kind) {
    case 'task_completed':
      return 'systemEvent.header.taskCompleted';
    case 'task_failed':
      return 'systemEvent.header.taskFailed';
    case 'user_terminated':
      return 'systemEvent.header.userTerminated';
    case 'external_killed':
      return 'systemEvent.header.externalKilled';
    case 'hard_timeout':
      return 'systemEvent.header.hardTimeout';
    case 'hard_timeout_warning':
      return 'systemEvent.header.hardTimeoutWarning';
    case 'daemon_restarted':
      return 'systemEvent.header.daemonRestarted';
    case 'progress_pulse':
      return 'systemEvent.header.progressPulse';
    case 'task_update':
      return 'systemEvent.header.taskUpdate';
  }
}

/** 根据强类型 `SystemEventMeta` 决定卡片语义色板（完成绿 / 失败红 / 预警重启琥珀 / 终止淡灰 / 巡检天蓝）。 */
function resolveCardTone(meta: SystemEventMeta): CardTone {
  switch (meta.kind) {
    case 'task_completed':
      return 'green';
    case 'task_failed':
    case 'hard_timeout':
      return 'rose';
    case 'hard_timeout_warning':
    case 'daemon_restarted':
      return 'amber';
    case 'user_terminated':
    case 'external_killed':
      return 'neutral';
    case 'progress_pulse':
      return meta.tasks.length > 0 && meta.tasks.every((task) => task.pty === true)
        ? 'amber'
        : 'sky';
    case 'task_update':
      return meta.tasks.length > 0 &&
        meta.tasks.every((task) => task.pty === true || task.kind === 'user_handoff')
        ? 'amber'
        : 'sky';
  }
}

function CardIcon({ kind }: { kind: SystemEventKind }): JSX.Element {
  switch (kind) {
    case 'task_completed':
      return <CircleCheck size={13.5} strokeWidth={2.05} />;
    case 'task_failed':
    case 'hard_timeout':
      return <CircleX size={13.5} strokeWidth={2.05} />;
    case 'hard_timeout_warning':
      return <Hourglass size={13.5} strokeWidth={2.05} />;
    case 'user_terminated':
      return <CircleStop size={13.5} strokeWidth={2.05} />;
    case 'external_killed':
      return <PowerOff size={13.5} strokeWidth={2.05} />;
    case 'daemon_restarted':
      return <RotateCcw size={13.5} strokeWidth={2.05} />;
    case 'progress_pulse':
    case 'task_update':
      return <Activity size={13.5} strokeWidth={2.05} />;
  }
}

/** 剥离落盘提示文本外层的 `<system-event ...>` XML 标签壳，仅作兜底摘要展示。 */
function stripSystemEventWrapper(raw: string): string {
  return raw
    .replace(/^\s*<system-event\b[^>]*>\s*/i, '')
    .replace(/\s*<\/system-event>\s*$/i, '')
    .trim();
}

/** 单行可点击后台任务条：全图标化状态 + 蓝/青绿光点 + 单行自适应省略命令 + 仅耗时/报错退出码。 */
export function TaskCommandBar({
  task,
  sessionId,
  search = '',
  showMetaPills = true,
  tone,
  statusIcon,
  statusTitle,
  pulseCount,
  variant = 'bar',
  rootId,
  rootRef,
  isActiveSearchMatch = false,
  showKindDot = true,
}: {
  task: SystemEventTaskRef;
  sessionId?: string;
  search?: string;
  showMetaPills?: boolean;
  tone?: CardTone;
  statusIcon?: JSX.Element;
  statusTitle?: string;
  pulseCount?: number;
  variant?: 'card' | 'bar';
  rootId?: string;
  rootRef?: (el: HTMLElement | null) => void;
  isActiveSearchMatch?: boolean;
  /** 蓝/青绿后台类型点只用于仍在后台的任务；完成/失败/取消/重启等终态卡不再展示。 */
  showKindDot?: boolean;
}) {
  const t = useT();
  const taskActions = useTaskActions();
  const [copied, setCopied] = useState(false);

  const kindClass = taskKindClass(task);
  const isPtyTask = task.pty === true;
  const ownerLabel =
    task.kind === 'user_handoff' || task.pty !== true
      ? ''
      : task.owner === 'user'
        ? t('systemEvent.owner.user')
        : task.owner === 'agent'
          ? t('systemEvent.owner.agent')
          : task.owner
            ? task.owner
            : '';
  const kindLabel = isPtyTask
    ? ownerLabel || t('systemEvent.owner.agent')
    : t(taskKindKey(task.kind, task.pty));
  const durStr = formatTurnElapsed(task.duration_secs * 1000);
  const canOpenLog = Boolean((task.log_path || task.task_id) && taskActions);
  const displayCommand = task.command.trim() || kindLabel;

  const handleOpenLog = () => {
    if (!canOpenLog || !taskActions) return;
    taskActions.openTaskLog({
      taskId: task.task_id,
      sessionId,
      command: task.command,
      kind: task.kind,
      logPath: task.log_path,
      owner: task.owner,
      reasonCode: task.reason_code,
      reasonDetail: task.reason_detail,
      pty: task.pty,
      inputOwner:
        task.owner === 'user' ? 'user' : task.owner === 'agent' ? 'agent' : undefined,
    });
  };

  const tooltipParts: string[] = [];
  if (statusTitle) {
    let head = `${statusTitle} (${kindLabel})`;
    if (tone === 'rose' && task.exit_code != null && task.exit_code !== 0) {
      head += ` · ${t('systemEvent.exitCode', { code: String(task.exit_code) })}`;
    }
    if (task.duration_secs > 0) {
      head += ` · ${t('systemEvent.duration', { duration: durStr })}`;
    }
    tooltipParts.push(head);
  }
  if (ownerLabel) tooltipParts.push(ownerLabel);
  if (task.reason_code && task.reason_detail) {
    tooltipParts.push(`${task.reason_code}: ${task.reason_detail}`);
  } else if (task.reason_detail) {
    tooltipParts.push(task.reason_detail);
  } else if (task.reason_code) {
    tooltipParts.push(task.reason_code);
  }
  if (task.command) tooltipParts.push(task.command);
  if (canOpenLog) tooltipParts.push(t('systemEvent.viewFullLog'));

  const resolvedTone = tone ?? 'sky';
  const rootClass =
    variant === 'card'
      ? 'system-event-card is-single-line variant-' +
        resolvedTone +
        (canOpenLog ? ' is-clickable' : '') +
        (isActiveSearchMatch ? ' is-active-search-match' : '')
      : 'system-event-command-bar' +
        (tone ? ' tone-' + tone : '') +
        (canOpenLog ? ' is-clickable' : '');

  return (
    <div
      ref={rootRef}
      id={rootId}
      class={rootClass}
      role={canOpenLog ? 'button' : variant === 'card' ? 'status' : undefined}
      tabIndex={canOpenLog ? 0 : undefined}
      dir="auto"
      title={tooltipParts.join('\n') || kindLabel}
      aria-label={
        canOpenLog
          ? `${statusTitle ? `${statusTitle} · ` : ''}${kindLabel}: ${displayCommand} (${t('systemEvent.viewFullLog')})`
          : `${statusTitle ? `${statusTitle} · ` : ''}${kindLabel}: ${displayCommand}`
      }
      onClick={canOpenLog ? handleOpenLog : undefined}
      onKeyDown={
        canOpenLog
          ? (e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                handleOpenLog();
              }
            }
          : undefined
      }
    >
      {statusIcon && (
        <span
          class={'system-event-icon-pill tone-' + resolvedTone}
          aria-hidden="true"
          title={statusTitle}
        >
          {statusIcon}
        </span>
      )}
      {showKindDot && (
        <span class={'task-kind-dot kind-' + kindClass} aria-hidden="true" title={kindLabel} />
      )}
      {showMetaPills && (
        <span class={'system-event-kind-pill kind-' + kindClass}>{kindLabel}</span>
      )}
      <code class="system-event-command-text notranslate" translate={false} dir="auto">
        {highlightText(displayCommand, search)}
      </code>
      {showMetaPills && tone === 'rose' && task.exit_code != null && task.exit_code !== 0 && (
        <span
          class="system-event-exit-pill is-err notranslate"
          translate={false}
          title={t('systemEvent.exitCode', { code: String(task.exit_code) })}
        >
          {task.exit_code}
        </span>
      )}
      {pulseCount != null && pulseCount > 1 && (
        <span
          class="system-event-pulse-pill notranslate"
          translate={false}
          title={t('process.pulseCount', { count: String(pulseCount) })}
          aria-label={t('process.pulseCount', { count: String(pulseCount) })}
        >
          ×{pulseCount}
        </span>
      )}
      {showMetaPills && task.duration_secs > 0 && (
        <span
          class="system-event-duration-text notranslate"
          translate={false}
          title={t('systemEvent.duration', { duration: durStr })}
        >
          {durStr}
        </span>
      )}
      {task.command && (
        <button
          type="button"
          class={'system-event-btn is-icon' + (copied ? ' is-copied' : '')}
          title={copied ? t('copy.copied') : t('systemEvent.copyCommand')}
          aria-label={copied ? t('copy.copied') : t('systemEvent.copyCommand')}
          onClick={(e) => {
            e.stopPropagation();
            void copyTextToClipboard(task.command).then((ok) => {
              if (!ok) {
                showToast(t('copy.failed'), 'error');
                return;
              }
              setCopied(true);
              window.setTimeout(() => setCopied(false), 1200);
            });
          }}
          onKeyDown={(e) => e.stopPropagation()}
        >
          {copied ? <Check size={12} /> : <Copy size={12} />}
        </button>
      )}
      {canOpenLog && (
        <span class="system-event-command-chevron" aria-hidden="true">
          <ChevronRight size={13} />
        </span>
      )}
    </div>
  );
}

export function SystemEventCard({
  msg,
  sessionId,
  search = '',
  isActiveSearchMatch = false,
  cardRef,
}: {
  msg: CanvasRecord;
  sessionId?: string;
  search?: string;
  isActiveSearchMatch?: boolean;
  cardRef?: (el: HTMLElement | null) => void;
}) {
  const t = useT();
  const meta = msg.systemEvent;
  if (!meta) return null;

  const isPulse = meta.kind === 'progress_pulse';
  const [pulseExpanded, setPulseExpanded] = useState(false);

  const searchLower = search.trim().toLowerCase();
  const hasSearchMatch = Boolean(
    searchLower &&
      (meta.tasks.length > 0
        ? meta.tasks.some((task) => task.command.toLowerCase().includes(searchLower))
        : msg.parts.some(
            (part) =>
              part.kind === 'text' && part.text.toLowerCase().includes(searchLower),
          )),
  );

  useEffect(() => {
    if (isPulse && hasSearchMatch) {
      setPulseExpanded(true);
    }
  }, [isPulse, hasSearchMatch]);

  const tone = resolveCardTone(meta);
  const titleText = t(headerKeyForKind(meta.kind));
  const cardLabel = t('systemEvent.header.notification');
  const rawBodyText = stripSystemEventWrapper(
    msg.parts
      .map((part) => (part.kind === 'text' ? part.text : ''))
      .join('\n'),
  );
  const singleTask = meta.tasks.length === 1 ? meta.tasks[0]! : null;
  const showKindDot =
    meta.kind === 'progress_pulse' ||
    meta.kind === 'task_update' ||
    meta.kind === 'hard_timeout_warning';

  if (singleTask) {
    return (
      <TaskCommandBar
        task={singleTask}
        sessionId={sessionId}
        search={search}
        showMetaPills
        tone={tone}
        statusIcon={<CardIcon kind={meta.kind} />}
        statusTitle={titleText}
        variant="card"
        rootId={msg.id}
        rootRef={cardRef}
        isActiveSearchMatch={isActiveSearchMatch}
        showKindDot={showKindDot}
      />
    );
  }

  return (
    <div
      ref={cardRef}
      id={msg.id}
      role="status"
      dir="auto"
      class={
        'system-event-card variant-' +
        tone +
        (isActiveSearchMatch ? ' is-active-search-match' : '')
      }
    >
      <div
        class={'system-event-header' + (isPulse ? ' is-collapsible' : '')}
        onClick={isPulse ? () => setPulseExpanded((prev) => !prev) : undefined}
      >
        <span class={'system-event-icon-pill tone-' + tone} aria-hidden="true" title={titleText}>
          <CardIcon kind={meta.kind} />
        </span>
        {meta.tasks.length > 0 ? (
          <span class="system-event-title">
            {t('systemEvent.header.notificationCount', { count: String(meta.tasks.length) })}
          </span>
        ) : (
          <span class="system-event-title">{rawBodyText ? highlightText(rawBodyText, search) : cardLabel}</span>
        )}
        {isPulse && meta.tasks.length > 0 && (
          <button
            type="button"
            class="system-event-pulse-toggle"
            aria-expanded={pulseExpanded}
            aria-label={pulseExpanded ? t('systemEvent.pulseCollapse') : titleText}
            onClick={(e) => {
              e.stopPropagation();
              setPulseExpanded((prev) => !prev);
            }}
          >
            <span
              class={'system-event-chevron' + (pulseExpanded ? ' is-open' : '')}
              aria-hidden="true"
            >
              <ChevronRight size={13} />
            </span>
          </button>
        )}
      </div>
      {meta.tasks.length > 0 && (!isPulse || pulseExpanded) && (
        <div class="system-event-body">
          <div class="system-event-tasks">
            {meta.tasks.map((task, idx) => (
              <div
                class={'system-event-task-row is-' + taskKindClass(task)}
                key={`${task.task_id}:${idx}`}
              >
                <TaskCommandBar
                  task={task}
                  sessionId={sessionId}
                  search={search}
                  showMetaPills
                  tone={tone}
                  showKindDot={showKindDot}
                />
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
