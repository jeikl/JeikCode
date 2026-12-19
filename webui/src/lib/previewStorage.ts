/**
 * 右侧预览面板轻量级元数据与延迟打开队列。
 *
 * 独立拆出（不导入 `PreviewPanel` 及 `CodeEditorTab` / 代码编辑器依赖），
 * 使主入口只读取标签计数并在面板懒加载前缓冲打开文件请求。
 */

export interface PendingPreviewOpenDetail {
  filePath: string;
  fileName?: string;
  fileStatus?: string;
  startLine?: number;
  endLine?: number;
  /** 打开后直接进入右侧 diff 模式（用于聊天修改文件默认动作）。 */
  viewMode?: 'preview' | 'edit' | 'diff';
  /** 由 Chat 的 Git 改动查询带回，避免面板重复探测。 */
  changed?: unknown;
}

export interface PendingPreviewTaskLogDetail {
  taskId: string;
  sessionId?: string;
  command?: string;
  kind?: 'promoted_foreground' | 'detached_service' | 'user_handoff';
  logPath?: string;
  owner?: string;
  reasonCode?: string;
  reasonDetail?: string;
  pty?: boolean;
  inputOwner?: 'agent' | 'user';
}

export function getSavedPreviewCount(projectCwd?: string): number {
  if (typeof window === 'undefined' || !window.localStorage) return 0;
  try {
    const normCwd = (projectCwd || 'default').replace(/\\/g, '/').toLowerCase();
    const storageKeyTabs = `jeikcode:right_preview_tabs:${normCwd}`;
    const saved = localStorage.getItem(storageKeyTabs);
    if (saved) {
      const parsed = JSON.parse(saved);
      if (Array.isArray(parsed)) return parsed.length;
    }
  } catch {}
  return 0;
}

type PreviewOpenHandler = (detail: PendingPreviewOpenDetail) => void;
type PreviewTaskLogHandler = (detail: PendingPreviewTaskLogDetail) => void;

let activePreviewHandler: PreviewOpenHandler | null = null;
let activeTaskLogHandler: PreviewTaskLogHandler | null = null;
const pendingPreviewOpens: PendingPreviewOpenDetail[] = [];
const pendingTaskLogOpens: PendingPreviewTaskLogDetail[] = [];
let previewQueueInstalled = false;

/**
 * 安装全局 `jeikcode:preview:open_file` 与 `jeikcode:preview:open_task_log` 监听：
 * 面板尚未懒加载挂载时暂存请求，挂载后一次性排空执行。
 */
export function ensurePreviewOpenQueue(): void {
  if (previewQueueInstalled || typeof window === 'undefined') return;
  previewQueueInstalled = true;
  window.addEventListener('jeikcode:preview:open_file', ((e: CustomEvent<PendingPreviewOpenDetail>) => {
    const detail = e?.detail;
    if (!detail?.filePath) return;
    if (activePreviewHandler) {
      activePreviewHandler(detail);
    } else {
      pendingPreviewOpens.push(detail);
    }
  }) as EventListener);
  window.addEventListener('jeikcode:preview:open_task_log', ((e: CustomEvent<PendingPreviewTaskLogDetail>) => {
    const detail = e?.detail;
    if (!detail?.taskId) return;
    if (activeTaskLogHandler) {
      activeTaskLogHandler(detail);
    } else {
      pendingTaskLogOpens.push(detail);
    }
  }) as EventListener);
}

/** 触发右侧预览区（眼睛图标面板）打开或复用对应任务的日志标签页。 */
export function dispatchOpenTaskLogInPreview(detail: PendingPreviewTaskLogDetail): void {
  if (typeof window === 'undefined' || !detail?.taskId) return;
  ensurePreviewOpenQueue();
  window.dispatchEvent(new CustomEvent('jeikcode:switch_right_tab', { detail: 'preview' }));
  window.dispatchEvent(new CustomEvent('jeikcode:preview:open_task_log', { detail }));
}

/** 由 `PreviewPanel` 在挂载时注册实时处理器并消费此前暂存的打开请求。 */
export function registerPreviewOpenHandler(handler: PreviewOpenHandler): () => void {
  ensurePreviewOpenQueue();
  activePreviewHandler = handler;
  if (pendingPreviewOpens.length > 0) {
    const queued = pendingPreviewOpens.splice(0, pendingPreviewOpens.length);
    for (const item of queued) {
      handler(item);
    }
  }
  return () => {
    if (activePreviewHandler === handler) {
      activePreviewHandler = null;
    }
  };
}

/** 由 `PreviewPanel` 注册任务日志标签页打开处理器并消费挂载前暂存请求。 */
export function registerPreviewTaskLogHandler(handler: PreviewTaskLogHandler): () => void {
  ensurePreviewOpenQueue();
  activeTaskLogHandler = handler;
  if (pendingTaskLogOpens.length > 0) {
    const queued = pendingTaskLogOpens.splice(0, pendingTaskLogOpens.length);
    for (const item of queued) {
      handler(item);
    }
  }
  return () => {
    if (activeTaskLogHandler === handler) {
      activeTaskLogHandler = null;
    }
  };
}
