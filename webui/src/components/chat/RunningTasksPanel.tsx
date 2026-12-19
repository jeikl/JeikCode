import { useEffect, useRef, useState } from 'preact/hooks';
import { ChevronRight, Square } from 'lucide-react';
import type { TaskView } from '../../api';
import { serverNowMs } from '../../lib/serverClock';
import { formatTurnElapsed } from '../../lib/turnTimer';
import { useT } from '../../settings';
import { modalConfirm } from '../ConfirmDialog';

/**
 * 底部运行中任务看板（与 SessionTodoPanel 在同一停靠带内 50% / 50% 水平并排）。
 * - 蓝点：20s 超时后由系统托管的前台任务，单行展示命令与 `已用时 / 上限分钟` 读秒进度。
 * - 青绿点：模型主动拉起的常驻后台服务，单行展示命令与单调运行时间。
 * - 琥珀点：用户接管（handoff）任务，单行展示命令与运行时间。
 * - 点击整行即可在右侧预览区打开实时日志，无需额外日志按钮。
 */
export function RunningTasksPanel({
  tasks,
  configuredMaxTimeoutSecs,
  nextPulseAtMs,
  pulseIntervalSecs,
  killingIds,
  highlightedTaskId,
  locateVersion,
  onOpenLog,
  onKill,
}: {
  tasks: TaskView[];
  configuredMaxTimeoutSecs: number;
  nextPulseAtMs?: number | null;
  pulseIntervalSecs?: number | null;
  killingIds: ReadonlySet<string>;
  highlightedTaskId?: string | null;
  locateVersion?: number;
  onOpenLog: (task: TaskView) => void;
  onKill: (taskId: string) => void;
}) {
  const t = useT();
  const [collapsed, setCollapsed] = useState(false);
  const [nowMs, setNowMs] = useState(() => serverNowMs());
  const rowRefs = useRef<Map<string, HTMLDivElement>>(new Map());

  useEffect(() => {
    if (tasks.length === 0) return;
    setNowMs(serverNowMs());
    const timer = window.setInterval(() => {
      setNowMs(serverNowMs());
    }, 1000);
    return () => window.clearInterval(timer);
  }, [tasks.length]);

  useEffect(() => {
    if (!highlightedTaskId || !locateVersion) return;
    setCollapsed(false);
    const id = window.requestAnimationFrame(() => {
      const el = rowRefs.current.get(highlightedTaskId);
      if (el) {
        el.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
      }
    });
    return () => window.cancelAnimationFrame(id);
  }, [highlightedTaskId, locateVersion]);

  if (tasks.length === 0) return null;

  const promotedTasks = tasks.filter((task) => task.kind === 'promoted_foreground');
  const detachedTasks = tasks.filter((task) => task.kind === 'detached_service');
  const handoffTasks = tasks.filter((task) => task.kind === 'user_handoff');
  const fallbackLimitSecs = configuredMaxTimeoutSecs > 0 ? configuredMaxTimeoutSecs : 3600;
  const nextPulseRemainingMs =
    nextPulseAtMs != null ? Math.max(0, nextPulseAtMs - nowMs) : null;
  const nextPulseRatio =
    nextPulseRemainingMs != null && pulseIntervalSecs && pulseIntervalSecs > 0
      ? Math.max(0, Math.min(1, nextPulseRemainingMs / (pulseIntervalSecs * 1000)))
      : 0;
  const nextPulseLabel =
    nextPulseRemainingMs != null
      ? t('tasks.nextPulse', { time: formatTurnElapsed(nextPulseRemainingMs) })
      : '';

  const renderTaskRow = (task: TaskView) => {
    const kindClass =
      task.kind === 'detached_service'
        ? task.pty === true
          ? 'agent-pty'
          : 'detached'
        : task.kind === 'user_handoff'
          ? 'handoff'
          : 'promoted';
    const kindLabel = t(
      kindClass === 'agent-pty'
        ? 'systemEvent.kind.agentPty'
        : kindClass === 'detached'
          ? 'systemEvent.kind.detachedService'
          : kindClass === 'handoff'
            ? 'systemEvent.kind.userHandoff'
            : 'systemEvent.kind.promotedForeground',
    );
    const isPromoted = task.kind === 'promoted_foreground';
    const isHandoff = task.kind === 'user_handoff';
    const isPulseMonitored = isPromoted || (task.pty === true && !isHandoff);
    const showPulseHourglass = isPulseMonitored && nextPulseAtMs != null;
    const elapsedMs =
      task.started_at_ms > 0
        ? Math.max(task.uptime_secs * 1000, nowMs - task.started_at_ms)
        : task.uptime_secs * 1000;
    const elapsedLabel = formatTurnElapsed(elapsedMs);
    const limitSecs = configuredMaxTimeoutSecs > 0 ? configuredMaxTimeoutSecs : (task.hard_limit_secs || fallbackLimitSecs);
    const limitMins = Math.max(1, Math.round(limitSecs / 60));
    const killing = killingIds.has(task.task_id);
    const highlighted = highlightedTaskId === task.task_id;

    return (
      <div
        key={task.task_id}
        ref={(el) => {
          if (el) rowRefs.current.set(task.task_id, el);
          else rowRefs.current.delete(task.task_id);
        }}
        role="button"
        tabIndex={0}
        class={
          'running-task-row is-clickable kind-' +
          kindClass +
          (highlighted ? ' is-task-highlighted' : '')
        }
        onClick={() => onOpenLog(task)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            onOpenLog(task);
          }
        }}
        title={`${task.command} · ${kindLabel} · ${t('tasks.viewLog')}`}
        aria-label={`${task.command} · ${kindLabel} · ${t('tasks.viewLog')}`}
      >
        <span
          class={'task-kind-dot kind-' + kindClass}
          aria-hidden="true"
        />
        <code class="running-task-cmd notranslate" translate={false} dir="auto">
          {task.command}
        </code>
        <span class="running-task-timing">
          {showPulseHourglass && (
            <span
              class="running-task-hourglass"
              title={nextPulseLabel}
              aria-label={nextPulseLabel}
            >
              <PulseHourglass ratio={nextPulseRatio} />
            </span>
          )}
          <span class="running-task-clock notranslate" translate={false}>
            {isPromoted
              ? t('tasks.elapsedLimit', {
                  elapsed: elapsedLabel,
                  mins: String(limitMins),
                })
              : elapsedLabel}
          </span>
        </span>
        <button
          type="button"
          class="running-task-btn is-icon is-danger"
          disabled={killing}
          onClick={(e) => {
            e.stopPropagation();
            if (isHandoff) {
              void modalConfirm({
                title: t('tasks.killHandoffTitle'),
                body: t('tasks.killHandoffBody'),
                confirmLabel: t('tasks.killHandoffConfirm'),
                cancelLabel: t('tasks.killHandoffCancel'),
                danger: true,
              }).then((ok) => {
                if (ok) onKill(task.task_id);
              });
              return;
            }
            onKill(task.task_id);
          }}
          onKeyDown={(e) => {
            e.stopPropagation();
          }}
          title={
            killing
              ? t('tasks.killing')
              : isHandoff
                ? t('tasks.killHandoff')
                : t('tasks.kill')
          }
          aria-label={
            killing
              ? t('tasks.killing')
              : isHandoff
                ? t('tasks.killHandoff')
                : t('tasks.kill')
          }
        >
          <Square size={11} />
        </button>
        <span class="running-task-chevron" aria-hidden="true">
          <ChevronRight size={13} />
        </span>
      </div>
    );
  };

  return (
    <div
      class={'running-tasks-panel' + (collapsed ? ' is-collapsed' : '')}
      role="region"
      aria-label={t('tasks.panelTitle')}
    >
      <div
        class="running-tasks-header"
        role="button"
        tabIndex={0}
        aria-expanded={!collapsed}
        onClick={() => setCollapsed((prev) => !prev)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            setCollapsed((prev) => !prev);
          }
        }}
        title={t(collapsed ? 'panel.expand' : 'panel.collapse')}
      >
        <span
          class={'running-tasks-collapse-icon' + (!collapsed ? ' is-open' : '')}
          aria-hidden="true"
        >
          <ChevronRight size={13} />
        </span>
        <span class="running-tasks-title">{t('tasks.panelTitle')}</span>
        <span class="running-tasks-counts">
          {promotedTasks.length > 0 && (
            <span class="running-tasks-count-pill kind-promoted">
              <span class="task-kind-dot kind-promoted" aria-hidden="true" />
              {promotedTasks.length}
            </span>
          )}
          {detachedTasks.length > 0 && (
            <span class="running-tasks-count-pill kind-detached">
              <span class="task-kind-dot kind-detached" aria-hidden="true" />
              {detachedTasks.length}
            </span>
          )}
          {handoffTasks.length > 0 && (
            <span
              class="running-tasks-count-pill kind-handoff"
              title={t('systemEvent.kind.userHandoff')}
              aria-label={t('systemEvent.kind.userHandoff')}
            >
              <span class="task-kind-dot kind-handoff" aria-hidden="true" />
              {handoffTasks.length}
            </span>
          )}
        </span>
      </div>
      {!collapsed && (
        <div class="running-tasks-list">
          {promotedTasks.map(renderTaskRow)}
          {detachedTasks.map(renderTaskRow)}
          {handoffTasks.map(renderTaskRow)}
        </div>
      )}
    </div>
  );
}

/** 梯度脉冲沙漏：按“剩余时间 / 当前脉冲步长”排空上半、灌注下半。 */
function PulseHourglass({ ratio }: { ratio: number }) {
  const r = Math.max(0, Math.min(1, ratio));
  const topSurface = 2 + 4 * (1 - r);
  const topHalf = 3 * r;
  const bottomSurface = 6 + 4 * r;
  const bottomHalf = 3 * r;
  return (
    <svg viewBox="0 0 12 12" width="11" height="11" fill="none" aria-hidden="true">
      <path
        d="M3 2H9M3 10H9M3 2L6 6L3 10M9 2L6 6L9 10"
        stroke="currentColor"
        stroke-width="1"
        stroke-linecap="round"
        stroke-linejoin="round"
        opacity="0.72"
      />
      {r > 0.01 && (
        <path
          d={`M${6 - topHalf} ${topSurface} L${6 + topHalf} ${topSurface} L6 6 Z`}
          fill="currentColor"
          opacity="0.9"
        />
      )}
      {r < 0.99 && (
        <path
          d={`M${6 - bottomHalf} ${bottomSurface} L${6 + bottomHalf} ${bottomSurface} L9 10 L3 10 Z`}
          fill="currentColor"
          opacity="0.9"
        />
      )}
    </svg>
  );
}
