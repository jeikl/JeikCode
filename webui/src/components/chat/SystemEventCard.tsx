import { useEffect, useState } from 'preact/hooks';
import {
  Activity,
  AlertTriangle,
  Check,
  CheckCircle2,
  ChevronRight,
  Copy,
  ScrollText,
  XCircle,
} from 'lucide-react';
import type { SystemEventKind, SystemEventMeta, SystemEventTaskRef } from '../../api';
import type { MsgKey } from '../../i18n';
import type { CanvasRecord } from '../../lib/canvas/records';
import { copyTextToClipboard } from '../../lib/clipboard';
import { formatMsgTime, formatMsgTimeFull } from '../../lib/messageTime';
import { formatTurnElapsed } from '../../lib/turnTimer';
import { useT } from '../../settings';
import { showToast } from '../Toast';
import { highlightText } from './highlight';
import { useTaskActions } from './taskActionsContext';

type CardTone = 'green' | 'rose' | 'amber' | 'sky' | 'purple' | 'fuchsia';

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
  }
}

/** 根据强类型 `SystemEventMeta` 决定五色视觉变体，严禁依赖文本正则猜测。 */
function resolveCardTone(meta: SystemEventMeta): CardTone {
  switch (meta.kind) {
    case 'task_completed':
      return 'green';
    case 'task_failed':
    case 'hard_timeout':
      return 'rose';
    case 'user_terminated':
    case 'hard_timeout_warning':
      return 'amber';
    case 'external_killed':
    case 'daemon_restarted':
      return 'fuchsia';
    case 'progress_pulse':
      if (meta.tasks.length > 0 && meta.tasks.every((task) => task.kind === 'detached_service')) {
        return 'purple';
      }
      return 'sky';
  }
}

function CardIcon({ tone }: { tone: CardTone }) {
  switch (tone) {
    case 'green':
      return <CheckCircle2 size={15} strokeWidth={2} />;
    case 'rose':
      return <XCircle size={15} strokeWidth={2} />;
    case 'amber':
    case 'fuchsia':
      return <AlertTriangle size={15} strokeWidth={2} />;
    case 'sky':
    case 'purple':
      return <Activity size={15} strokeWidth={2} />;
  }
}

/** 剥离落盘提示文本外层的 `<system-event ...>` XML 标签壳，仅作兜底摘要展示。 */
function stripSystemEventWrapper(raw: string): string {
  return raw
    .replace(/^\s*<system-event\b[^>]*>\s*/i, '')
    .replace(/\s*<\/system-event>\s*$/i, '')
    .trim();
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
  const taskActions = useTaskActions();
  const meta = msg.systemEvent;
  if (!meta) return null;

  const isPulse = meta.kind === 'progress_pulse';
  const [pulseExpanded, setPulseExpanded] = useState(false);
  const [copiedId, setCopiedId] = useState<string | null>(null);

  const searchLower = search.trim().toLowerCase();
  const hasSearchMatch = Boolean(
    searchLower &&
      (meta.tasks.some(
        (task) =>
          task.command.toLowerCase().includes(searchLower) ||
          task.task_id.toLowerCase().includes(searchLower) ||
          (task.error_snippet ?? '').toLowerCase().includes(searchLower) ||
          (task.progress_summary ?? '').toLowerCase().includes(searchLower),
      ) ||
        msg.parts.some(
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
  const rawBodyText = stripSystemEventWrapper(
    msg.parts
      .map((part) => (part.kind === 'text' ? part.text : ''))
      .join('\n'),
  );
  const timeLabel = formatMsgTime(msg.ts, t);
  const timeFull = formatMsgTimeFull(msg.ts);

  const renderTaskRow = (task: SystemEventTaskRef, idx: number) => {
    const isDetached = task.kind === 'detached_service';
    const kindLabel = t(
      isDetached ? 'systemEvent.kind.detachedService' : 'systemEvent.kind.promotedForeground',
    );
    const durStr = formatTurnElapsed(task.duration_secs * 1000);
    const copied = copiedId === `${task.task_id}:${idx}`;
    return (
      <div class={'system-event-task-row is-' + (isDetached ? 'detached' : 'promoted')} key={`${task.task_id}:${idx}`}>
        <div class="system-event-task-head">
          <button
            type="button"
            class={'system-event-task-id kind-' + (isDetached ? 'detached' : 'promoted')}
            onClick={() => taskActions?.locateTaskInDock(task.task_id)}
            title={t('tool.locateTask')}
          >
            <span class={'task-kind-dot kind-' + (isDetached ? 'detached' : 'promoted')} aria-hidden="true" />
            <span class="notranslate" translate={false}>{task.task_id}</span>
          </button>
          <span class={'system-event-kind-pill kind-' + (isDetached ? 'detached' : 'promoted')}>
            {kindLabel}
          </span>
          {task.exit_code != null && (
            <span class={'system-event-exit-pill' + (task.exit_code === 0 ? ' is-ok' : ' is-err')}>
              {t('systemEvent.exitCode', { code: String(task.exit_code) })}
            </span>
          )}
          <span class="system-event-duration-pill">
            {t('systemEvent.duration', { duration: durStr })}
          </span>
          <div class="system-event-task-actions">
            {task.command && (
              <button
                type="button"
                class="system-event-btn"
                title={t('systemEvent.copyCommand')}
                onClick={() => {
                  void copyTextToClipboard(task.command).then((ok) => {
                    if (!ok) {
                      showToast(t('copy.failed'), 'error');
                      return;
                    }
                    setCopiedId(`${task.task_id}:${idx}`);
                    window.setTimeout(() => setCopiedId((prev) => (prev === `${task.task_id}:${idx}` ? null : prev)), 1200);
                  });
                }}
              >
                {copied ? <Check size={12} /> : <Copy size={12} />}
                <span>{copied ? t('copy.copied') : t('systemEvent.copyCommand')}</span>
              </button>
            )}
            {(task.log_path || task.task_id) && taskActions && (
              <button
                type="button"
                class="system-event-btn is-primary"
                onClick={() =>
                  taskActions.openTaskLog({
                    taskId: task.task_id,
                    sessionId,
                    command: task.command,
                    kind: task.kind,
                    logPath: task.log_path,
                  })
                }
              >
                <ScrollText size={12} />
                <span>{t('systemEvent.viewFullLog')}</span>
              </button>
            )}
          </div>
        </div>
        {task.command && (
          <div class="system-event-command notranslate" translate={false} dir="auto">
            <code>{highlightText(task.command, search)}</code>
          </div>
        )}
        {task.progress_summary && (
          <div class="system-event-snippet is-progress" dir="auto">
            {highlightText(task.progress_summary, search)}
          </div>
        )}
        {task.error_snippet && (
          <pre class="system-event-snippet is-error notranslate" translate={false} dir="auto">
            {highlightText(task.error_snippet, search)}
          </pre>
        )}
      </div>
    );
  };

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
        <span class="system-event-icon" aria-hidden="true">
          <CardIcon tone={tone} />
        </span>
        <span class="system-event-title">{titleText}</span>
        {meta.tasks.length > 0 && (
          <span class="system-event-count">{meta.tasks.length}</span>
        )}
        {isPulse && (
          <button
            type="button"
            class="system-event-pulse-toggle"
            aria-expanded={pulseExpanded}
            onClick={(e) => {
              e.stopPropagation();
              setPulseExpanded((prev) => !prev);
            }}
          >
            <span>
              {pulseExpanded
                ? t('systemEvent.pulseCollapse')
                : t('systemEvent.pulseExpand', { count: String(Math.max(1, meta.tasks.length)) })}
            </span>
            <ChevronRight
              size={13}
              class={'system-event-chevron' + (pulseExpanded ? ' is-open' : '')}
            />
          </button>
        )}
        {timeLabel && (
          <span class="system-event-time" title={timeFull}>
            {timeLabel}
          </span>
        )}
      </div>
      {(!isPulse || pulseExpanded) && (
        <div class="system-event-body">
          {meta.tasks.length > 0 ? (
            <div class="system-event-tasks">
              {meta.tasks.map((task, idx) => renderTaskRow(task, idx))}
            </div>
          ) : (
            rawBodyText && (
              <div class="system-event-fallback-text" dir="auto">
                {highlightText(rawBodyText, search)}
              </div>
            )
          )}
        </div>
      )}
    </div>
  );
}
