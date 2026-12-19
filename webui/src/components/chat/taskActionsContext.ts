import { createContext } from 'preact';
import { useContext } from 'preact/hooks';
import type { TaskKind } from '../../api';

export interface OpenTaskLogPayload {
  taskId: string;
  sessionId?: string;
  command?: string;
  kind?: TaskKind;
  logPath?: string;
  owner?: string;
  reasonCode?: string;
  reasonDetail?: string;
  pty?: boolean;
  inputOwner?: 'agent' | 'user';
}

export interface TaskActionsContextValue {
  openTaskLog: (payload: OpenTaskLogPayload) => void;
  locateTaskInDock: (taskId: string) => void;
}

/**
 * 深层组件无钻透动作上下文：供时间线工具卡、关键细节巡检行、系统事件卡直接触发底部任务高亮或打开日志抽屉。
 */
export const TaskActionsContext = createContext<TaskActionsContextValue | null>(null);

export function useTaskActions(): TaskActionsContextValue | null {
  return useContext(TaskActionsContext);
}
