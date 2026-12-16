import { useEffect, useRef, useState } from 'preact/hooks';
import { ChevronRight, Square } from 'lucide-react';
import type { TaskView } from '../../api';
import { serverNowMs } from '../../lib/serverClock';
import { formatTurnElapsed } from '../../lib/turnTimer';
import { useT } from '../../settings';

/**
 * 底部运行中任务看板（与 SessionTodoPanel 在同一停靠带内 50% / 50% 水平并排）。
 * - 蓝点：20s 超时后由系统托管的前台任务，单行展示命令与 `已用时 / 上限分钟` 读秒进度。
 * - 青绿点：模型主动拉起的常驻后台服务，单行展示命令与单调运行时间。
 * - 点击整行即可在右侧预览区打开实时日志，无需额外日志按钮。
 */
export function RunningTasksPanel({
  tasks,
  configuredMaxTimeoutSecs,
  killingIds,
  highlightedTaskId,
  locateVersion,
  onOpenLog,
  onKill,
}: {
  tasks: TaskView[];
  configuredMaxTimeoutSecs: number;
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
  const fallbackLimitSecs = configuredMaxTimeoutSecs > 0 ? configuredMaxTimeoutSecs : 3600;

  const renderTaskRow = (task: TaskView) => {
    const isDetached = task.kind === 'detached_service';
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
          (isDetached ? 'detached' : 'promoted') +
          (highlighted ? ' is-task-highlighted' : '')
        }
        onClick={() => onOpenLog(task)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            onOpenLog(task);
          }
        }}
        title={`${task.command} · ${t('tasks.viewLog')}`}
        aria-label={`${task.command} · ${t('tasks.viewLog')}`}
      >
        <span
          class={'task-kind-dot kind-' + (isDetached ? 'detached' : 'promoted')}
          aria-hidden="true"
        />
        <code class="running-task-cmd notranslate" translate={false} dir="auto">
          {task.command}
        </code>
        <span class="running-task-clock notranslate" translate={false}>
          {isDetached
            ? elapsedLabel
            : t('tasks.elapsedLimit', {
                elapsed: elapsedLabel,
                mins: String(limitMins),
              })}
        </span>
        <button
          type="button"
          class="running-task-btn is-icon is-danger"
          disabled={killing}
          onClick={(e) => {
            e.stopPropagation();
            onKill(task.task_id);
          }}
          onKeyDown={(e) => {
            e.stopPropagation();
          }}
          title={killing ? t('tasks.killing') : t('tasks.kill')}
          aria-label={killing ? t('tasks.killing') : t('tasks.kill')}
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
        </span>
      </div>
      {!collapsed && (
        <div class="running-tasks-list">
          {promotedTasks.map(renderTaskRow)}
          {detachedTasks.map(renderTaskRow)}
        </div>
      )}
    </div>
  );
}
