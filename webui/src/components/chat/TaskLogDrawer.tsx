import { useEffect, useRef, useState } from 'preact/hooks';
import { Check, Copy, ScrollText, X } from 'lucide-react';
import { getSessionTaskLog } from '../../api';
import { copyTextToClipboard } from '../../lib/clipboard';
import { useT } from '../../settings';
import { showToast } from '../Toast';
import type { OpenTaskLogPayload } from './taskActionsContext';

/**
 * 零模型 Token 消耗的任务日志抽屉：
 * 通过 `GET /tasks/:id/log?after_line=...` 增量分页轮询，运行期自动追尾，结束后停止轮询。
 */
export function TaskLogDrawer({
  task,
  onClose,
}: {
  task: OpenTaskLogPayload | null;
  onClose: () => void;
}) {
  const t = useT();
  const [lines, setLines] = useState<string[]>([]);
  const [totalLines, setTotalLines] = useState(0);
  const [logPath, setLogPath] = useState('');
  const [running, setRunning] = useState(false);
  const [loading, setLoading] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [autoFollow, setAutoFollow] = useState(true);
  const [copied, setCopied] = useState(false);

  const nextLineRef = useRef(0);
  const runningRef = useRef(false);
  const scrollerRef = useRef<HTMLPreElement | null>(null);
  const autoFollowRef = useRef(true);
  autoFollowRef.current = autoFollow;

  useEffect(() => {
    if (!task) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [task, onClose]);

  useEffect(() => {
    if (!task) return;
    let cancelled = false;
    let pollTimer: number | null = null;
    const abort = new AbortController();

    setLines([]);
    setTotalLines(0);
    setLogPath(task.logPath ?? '');
    setRunning(false);
    setLoading(true);
    setErrorMsg(null);
    setAutoFollow(true);
    nextLineRef.current = 0;
    runningRef.current = false;

    const fetchChunk = async (isInitial: boolean) => {
      try {
        const res = await getSessionTaskLog(task.taskId, {
          afterLine: nextLineRef.current,
          limit: 400,
          sessionId: task.sessionId,
          signal: abort.signal,
        });
        if (cancelled) return;
        setLoading(false);
        setErrorMsg(null);
        if (res.log_path) setLogPath(res.log_path);
        setTotalLines(res.total_lines);
        setRunning(res.running);
        runningRef.current = res.running;
        if (res.lines.length > 0) {
          setLines((prev) => (isInitial ? res.lines : [...prev, ...res.lines]));
        }
        nextLineRef.current = Math.max(nextLineRef.current, res.next_after_line);
        if (res.running) {
          pollTimer = window.setTimeout(() => {
            if (!cancelled) void fetchChunk(false);
          }, 1500);
        }
      } catch (err) {
        if (cancelled || (err instanceof DOMException && err.name === 'AbortError')) return;
        setLoading(false);
        setErrorMsg(err instanceof Error && err.message ? err.message : t('tasks.drawerError'));
      }
    };

    void fetchChunk(true);

    return () => {
      cancelled = true;
      abort.abort();
      if (pollTimer != null) window.clearTimeout(pollTimer);
    };
  }, [task?.taskId, task?.sessionId]);

  useEffect(() => {
    if (!autoFollowRef.current) return;
    const el = scrollerRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [lines]);

  if (!task) return null;

  const isDetached = task.kind === 'detached_service';
  const fullText = lines.join('\n');

  return (
    <div
      class="task-log-drawer-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={t('tasks.drawerTitle')}
      onClick={onClose}
    >
      <div class="task-log-drawer" onClick={(e) => e.stopPropagation()} dir="auto">
        <div class="task-log-drawer-header">
          <div class="task-log-drawer-title-row">
            <span class="task-log-drawer-icon" aria-hidden="true">
              <ScrollText size={16} />
            </span>
            <span class="task-log-drawer-title">{t('tasks.drawerTitle')}</span>
            <span
              class={'task-log-drawer-badge kind-' + (isDetached ? 'detached' : 'promoted')}
            >
              <span
                class={'task-kind-dot kind-' + (isDetached ? 'detached' : 'promoted')}
                aria-hidden="true"
              />
              <span class="notranslate" translate={false}>{task.taskId}</span>
            </span>
            <span class={'task-log-drawer-state' + (running ? ' is-live' : ' is-exited')}>
              {running ? t('tasks.drawerLive') : t('tasks.drawerExited')}
            </span>
            <span class="task-log-drawer-lines-count">
              {t('tasks.drawerLinesCount', { count: String(totalLines || lines.length) })}
            </span>
          </div>
          <div class="task-log-drawer-actions">
            <label class="task-log-drawer-follow">
              <input
                type="checkbox"
                checked={autoFollow}
                onChange={(e) => setAutoFollow((e.target as HTMLInputElement).checked)}
              />
              <span>{t('tasks.drawerAutoFollow')}</span>
            </label>
            <button
              type="button"
              class="task-log-drawer-btn"
              disabled={lines.length === 0}
              onClick={() => {
                void copyTextToClipboard(fullText).then((ok) => {
                  if (!ok) {
                    showToast(t('copy.failed'), 'error');
                    return;
                  }
                  setCopied(true);
                  window.setTimeout(() => setCopied(false), 1200);
                });
              }}
            >
              {copied ? <Check size={13} /> : <Copy size={13} />}
              <span>{copied ? t('tasks.drawerCopied') : t('tasks.drawerCopy')}</span>
            </button>
            <button
              type="button"
              class="task-log-drawer-close"
              onClick={onClose}
              aria-label={t('tasks.drawerClose')}
              title={t('tasks.drawerClose')}
            >
              <X size={16} />
            </button>
          </div>
        </div>
        {(task.command || logPath) && (
          <div class="task-log-drawer-meta notranslate" translate={false} dir="auto">
            {task.command && <div class="task-log-drawer-cmd">{task.command}</div>}
            {logPath && <div class="task-log-drawer-path">{logPath}</div>}
          </div>
        )}
        <pre
          ref={scrollerRef}
          class="task-log-drawer-body notranslate"
          translate={false}
          dir="auto"
          onScroll={(e) => {
            const el = e.currentTarget;
            const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 28;
            if (!atBottom && autoFollow) setAutoFollow(false);
            else if (atBottom && !autoFollow) setAutoFollow(true);
          }}
        >
          {loading ? (
            <span class="task-log-drawer-placeholder">{t('tasks.drawerLoading')}</span>
          ) : errorMsg ? (
            <span class="task-log-drawer-error">{errorMsg}</span>
          ) : lines.length === 0 ? (
            <span class="task-log-drawer-placeholder">{t('tasks.drawerEmpty')}</span>
          ) : (
            fullText
          )}
        </pre>
      </div>
    </div>
  );
}
