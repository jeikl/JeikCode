import { useEffect, useRef, useState } from 'preact/hooks';
import { ScrollText, Square } from 'lucide-react';
import type { TaskView } from '../../api';
import { serverNowMs } from '../../lib/serverClock';
import { formatTurnElapsed } from '../../lib/turnTimer';
import { useT } from '../../settings';

/**
 * 底部运行中任务看板（与 SessionTodoPanel 在同一停靠带内 50% / 50% 水平并排）。
 * - 蓝卡：20s 超时后由系统托管的前台任务，实时显示 `已用时 / 上限分钟` 读秒进度。
 * - 紫卡：模型主动拉起的常驻后台服务，持续显示单调运行时间，供手工停止或查看日志。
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
  const fallbackLimitSecs = configuredMaxTimeoutSecs > 0 ? configuredMaxTimeoutSecs : 1800;
  const fgHardLimitSecs = promotedTasks[0]?.hard_limit_secs || fallbackLimitSecs;
  const fgHardLimitMins = Math.max(1, Math.round(fgHardLimitSecs / 60));

  const renderTaskRow = (task: TaskView) => {
    const isDetached = task.kind === 'detached_service';
    const elapsedMs =
      task.started_at_ms > 0
        ? Math.max(task.uptime_secs * 1000, nowMs - task.started_at_ms)
        : task.uptime_secs * 1000;
    const elapsedLabel = formatTurnElapsed(elapsedMs);
    const limitSecs = task.hard_limit_secs || fallbackLimitSecs;
    const limitMins = Math.max(1, Math.round(limitSecs / 60));
    const ratio = !isDetached && limitSecs > 0 ? Math.min(1, elapsedMs / 1000 / limitSecs) : 0;
    const killing = killingIds.has(task.task_id);
    const highlighted = highlightedTaskId === task.task_id;

    return (
      <div
        key={task.task_id}
        ref={(el) => {
          if (el) rowRefs.current.set(task.task_id, el);
          else rowRefs.current.delete(task.task_id);
        }}
        class={
          'running-task-row kind-' +
          (isDetached ? 'detached' : 'promoted') +
          (highlighted ? ' is-task-highlighted' : '')
        }
      >
        <div class="running-task-main">
          <div class="running-task-meta">
            <span
              class={'task-kind-dot kind-' + (isDetached ? 'detached' : 'promoted')}
              aria-hidden="true"
            />
            <span class="running-task-id notranslate" translate={false}>
              {task.task_id}
            </span>
            {task.pid > 0 && (
              <span class="running-task-pid notranslate" translate={false}>
                PID {task.pid}
              </span>
            )}
            <span class="running-task-clock notranslate" translate={false}>
              {isDetached
                ? elapsedLabel
                : t('tasks.elapsedLimit', {
                    elapsed: elapsedLabel,
                    mins: String(limitMins),
                  })}
            </span>
          </div>
          <div
            class="running-task-cmd notranslate"
            translate={false}
            dir="auto"
            title={task.command}
          >
            {task.command}
          </div>
          {!isDetached && (
            <div class="running-task-progress-track" aria-hidden="true">
              <div
                class="running-task-progress-fill"
                style={{ width: `${Math.round(ratio * 100)}%` }}
              />
            </div>
          )}
        </div>
        <div class="running-task-actions">
          <button
            type="button"
            class="running-task-btn"
            onClick={(e) => {
              e.stopPropagation();
              onOpenLog(task);
            }}
            title={t('tasks.viewLog')}
          >
            <ScrollText size={12} />
            <span>{t('tasks.viewLog')}</span>
          </button>
          <button
            type="button"
            class="running-task-btn is-danger"
            disabled={killing}
            onClick={(e) => {
              e.stopPropagation();
              onKill(task.task_id);
            }}
            title={t('tasks.kill')}
          >
            <Square size={11} />
            <span>{killing ? t('tasks.killing') : t('tasks.kill')}</span>
          </button>
        </div>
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
        onClick={() => setCollapsed((prev) => !prev)}
        title={t(collapsed ? 'panel.expand' : 'panel.collapse')}
      >
        <span class="running-tasks-collapse-icon" aria-hidden="true">
          {collapsed ? '▸' : '▾'}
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
        <span class="running-tasks-summary">
          {t('tasks.activeCountBadge', { count: String(tasks.length) })}
        </span>
      </div>
      {!collapsed && (
        <div class="running-tasks-list">
          {promotedTasks.length > 0 && (
            <div class="running-tasks-group">
              <div class="running-tasks-group-label kind-promoted">
                {t('tasks.foregroundGroup', { mins: String(fgHardLimitMins) })}
              </div>
              {promotedTasks.map(renderTaskRow)}
            </div>
          )}
          {detachedTasks.length > 0 && (
            <div class="running-tasks-group">
              <div class="running-tasks-group-label kind-detached">
                {t('tasks.detachedGroup')}
              </div>
              {detachedTasks.map(renderTaskRow)}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
