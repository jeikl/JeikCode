import { createPortal } from 'preact/compat';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import {
  forkSession,
  type ForkSessionResult,
  type ProjectInfo,
  type SessionMetaWithProject,
} from '../../api';
import { deleteSessionCache } from '../../lib/sessionCache';
import { stripExtendedPathPrefix } from '../../lib/displayPath';
import { getPageZoom } from '../../lib/pageZoom';
import { useT } from '../../settings';
import { showToast } from '../Toast';
import { WorkspaceSelector } from '../WorkspaceSelector';

export type ForkActionMode = 'copy' | 'move';
export type ForkExpandDirection = 'left' | 'right';

export interface ForkSessionPopoverProps {
  anchorEl: HTMLElement | null;
  direction?: ForkExpandDirection;
  projects: ProjectInfo[];
  currentCwd: string;
  defaultTitle: string;
  submitting?: boolean;
  onClose: () => void;
  onSubmit: (opts: { mode: ForkActionMode; workingDir: string; title: string }) => void;
}

/** 生成“会话标题-随机3位uuid”格式的预填标题。 */
export function makeForkTitleWithSuffix(baseTitle: string, rand?: () => number): string {
  const clean = (baseTitle || 'Session').trim() || 'Session';
  const chars = '0123456789abcdefghijklmnopqrstuvwxyz';
  const r = rand ?? (() => Math.random());
  let suffix = '';
  for (let i = 0; i < 3; i++) {
    suffix += chars[Math.floor(r() * chars.length) % chars.length];
  }
  return `${clean}-${suffix}`;
}

/** 复用同一个分叉提交/提示/切换逻辑，避免 Chat 画板与左侧会话面板重复实现。 */
export async function executeForkSession(opts: {
  sourceProjectHash: string;
  sourceSessionId: string;
  mode: ForkActionMode;
  workingDir: string;
  title: string;
  targetIndex?: number;
  targetMessageId?: string;
  expectedText?: string;
  expectedRole?: 'user' | 'assistant';
  inclusive?: boolean;
  excludeActiveReply?: boolean;
  t: (key: any, vars?: Record<string, string | number>) => string;
  onSourceDeleted?: (sourceSessionId: string, sourceProjectHash: string) => void;
  onAfterFork?: (res: ForkSessionResult) => void;
  onSelectSession?: (session: SessionMetaWithProject) => void;
}): Promise<ForkSessionResult | null> {
  try {
    const res = await forkSession(opts.sourceProjectHash, opts.sourceSessionId, {
      ...(opts.targetIndex !== undefined ? { target_index: opts.targetIndex } : {}),
      ...(opts.targetMessageId ? { target_message_id: opts.targetMessageId } : {}),
      ...(opts.expectedText ? { expected_text: opts.expectedText } : {}),
      ...(opts.expectedRole ? { expected_role: opts.expectedRole } : {}),
      ...(opts.inclusive !== undefined ? { inclusive: opts.inclusive } : {}),
      ...(opts.excludeActiveReply ? { exclude_active_reply: true } : {}),
      mode: opts.mode,
      title: opts.title,
      working_dir: opts.workingDir,
    });
    if (opts.mode === 'move' || res.source_deleted) {
      void deleteSessionCache(opts.sourceProjectHash, opts.sourceSessionId);
      opts.onSourceDeleted?.(opts.sourceSessionId, opts.sourceProjectHash);
    }
    if (typeof window !== 'undefined') {
      window.dispatchEvent(
        new CustomEvent('jeikcode:session_forked', {
          detail: {
            sourceSessionId: opts.sourceSessionId,
            sourceProjectHash: opts.sourceProjectHash,
            destProjectHash: res.project_hash,
            destSessionId: res.id,
            sourceDeleted: Boolean(opts.mode === 'move' || res.source_deleted),
          },
        }),
      );
    }
    opts.onAfterFork?.(res);
    if (opts.mode === 'move') {
      showToast(opts.t('chat.forkMovedToast', { name: res.name }), 'success');
      opts.onSelectSession?.({
        id: res.id,
        name: res.name,
        working_dir: res.working_dir,
        project_hash: res.project_hash,
        created_at: res.created_at,
        updated_at: res.created_at,
        message_count: res.message_count,
        origin: 'manual',
        is_scheduled: false,
      });
    } else {
      showToast(opts.t('chat.forkCopiedToast', { name: res.name }), 'success');
    }
    return res;
  } catch (err: any) {
    showToast(err?.message || opts.t('chat.forkFailed'), 'error');
    return null;
  }
}

export function ForkSessionPopover({
  anchorEl,
  direction = 'right',
  projects,
  currentCwd,
  defaultTitle,
  submitting = false,
  onClose,
  onSubmit,
}: ForkSessionPopoverProps) {
  const t = useT();
  const [mode, setMode] = useState<ForkActionMode>('copy');
  const [workingDir, setWorkingDir] = useState<string>(() =>
    stripExtendedPathPrefix(currentCwd || projects[0]?.working_dir || ''),
  );
  const [title, setTitle] = useState<string>(() => makeForkTitleWithSuffix(defaultTitle));
  const [isMobile, setIsMobile] = useState<boolean>(() =>
    typeof window !== 'undefined' ? window.innerWidth <= 720 : false,
  );
  const [coords, setCoords] = useState<{ top: number; left: number } | null>(null);
  const popoverRef = useRef<HTMLDivElement>(null);
  const titleInputRef = useRef<HTMLInputElement>(null);
  const pickerOpenRef = useRef(false);
  const titleDirtyRef = useRef(false);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onResize = () => setIsMobile(window.innerWidth <= 720);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  const focusTitleEnd = () => {
    requestAnimationFrame(() => {
      const el = titleInputRef.current;
      if (!el) return;
      el.focus();
      const len = el.value.length;
      try {
        el.setSelectionRange(len, len);
      } catch {
        /* ignore */
      }
      // WebView2 / Chromium 下程序化 setSelectionRange 不保证横向滚动至末尾，显式滚到最右侧。
      el.scrollLeft = el.scrollWidth;
    });
  };

  useEffect(() => {
    focusTitleEnd();
  }, []);

  useLayoutEffect(() => {
    if (isMobile || typeof window === 'undefined') {
      setCoords(null);
      return;
    }
    const updatePos = () => {
      // 页面使用 :root CSS zoom：getBoundingClientRect / window 尺寸都是缩放后的视觉坐标，
      // fixed 弹层的 top/left 会被 zoom 再次放大，需统一除以缩放比例换算回布局像素。
      const zoom = getPageZoom() || 1.0;
      const vv = window.visualViewport;
      const vpLeft = (vv?.offsetLeft ?? 0) / zoom;
      const vpTop = (vv?.offsetTop ?? 0) / zoom;
      const popRect = popoverRef.current?.getBoundingClientRect();
      const popW = popRect ? popRect.width / zoom : 560;
      const popH = popRect ? popRect.height / zoom : 96;
      const pad = 12;
      const vw = (vv?.width ?? window.innerWidth) / zoom;
      const vh = (vv?.height ?? window.innerHeight) / zoom;
      if (!anchorEl) {
        setCoords({
          top: Math.max(vpTop + pad, Math.round(vpTop + (vh - popH) / 2)),
          left: Math.max(vpLeft + pad, Math.round(vpLeft + (vw - popW) / 2)),
        });
        return;
      }
      const rect = anchorEl.getBoundingClientRect();
      const anchorLeft = rect.left / zoom;
      const anchorRight = rect.right / zoom;
      const anchorTop = rect.top / zoom;
      const anchorBottom = rect.bottom / zoom;
      // 方向贴合：用户气泡向左展开（菜单栏靠右紧邻按钮）；模型回答与侧栏菜单向右展开（菜单栏靠左紧邻按钮）。
      let left: number;
      if (direction === 'left') {
        const candidate = anchorLeft - popW - 8;
        left = candidate >= vpLeft + pad ? candidate : Math.min(vpLeft + vw - popW - pad, anchorRight - popW);
      } else {
        const candidate = anchorRight + 8;
        left = candidate + popW + pad <= vpLeft + vw
          ? candidate
          : Math.max(vpLeft + pad, vpLeft + vw - popW - pad);
      }
      left = Math.max(vpLeft + pad, Math.min(vpLeft + vw - popW - pad, left));

      // 为内置的 WorkspaceSelector 下拉留出适当下方余量（同时不越出视口）
      const preferredTop = anchorTop + ((anchorBottom - anchorTop) - popH) / 2;
      const top = Math.max(
        vpTop + pad,
        Math.min(vpTop + vh - popH - pad, preferredTop),
      );
      setCoords((prev) =>
        prev && prev.top === top && prev.left === left ? prev : { top, left },
      );
    };
    let scrollRaf: number | null = null;
    const onScroll = (e: Event) => {
      // 忽略弹层内部滚动（输入框横向滚动、工作区下拉滚动），避免打断输入与无效重渲染。
      if (e.target instanceof Node && popoverRef.current?.contains(e.target)) return;
      if (scrollRaf !== null) return;
      scrollRaf = requestAnimationFrame(() => {
        scrollRaf = null;
        updatePos();
      });
    };
    updatePos();
    const vv = window.visualViewport;
    window.addEventListener('resize', updatePos);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('jeikcode:zoom_change', updatePos);
    vv?.addEventListener('resize', updatePos);
    vv?.addEventListener('scroll', updatePos);
    return () => {
      if (scrollRaf !== null) cancelAnimationFrame(scrollRaf);
      window.removeEventListener('resize', updatePos);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('jeikcode:zoom_change', updatePos);
      vv?.removeEventListener('resize', updatePos);
      vv?.removeEventListener('scroll', updatePos);
    };
  }, [anchorEl, direction, isMobile]);

  useEffect(() => {
    const onMouseDown = (e: MouseEvent) => {
      if (pickerOpenRef.current) return;
      const target = e.target as HTMLElement | null;
      if (!target) return;
      if (popoverRef.current?.contains(target)) return;
      if (anchorEl?.contains(target)) return;
      if (target.closest('.cwd-picker-modal, .modal-overlay')) return;
      onClose();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !pickerOpenRef.current) {
        e.stopPropagation();
        onClose();
      }
    };
    document.addEventListener('mousedown', onMouseDown);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onMouseDown);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, [anchorEl, onClose]);

  const handleWorkspaceChange = (nextCwd: string) => {
    setWorkingDir(stripExtendedPathPrefix(nextCwd));
    // 用户尚未手动修改标题时才随工作区刷新随机后缀，避免覆盖用户输入。
    if (!titleDirtyRef.current) {
      setTitle(makeForkTitleWithSuffix(defaultTitle));
    }
    focusTitleEnd();
  };

  const handleConfirm = () => {
    if (submitting) return;
    const resolvedDir = stripExtendedPathPrefix((workingDir || currentCwd || '').trim()).trim();
    const resolvedTitle = title.trim() || makeForkTitleWithSuffix(defaultTitle);
    onSubmit({
      mode,
      workingDir: resolvedDir,
      title: resolvedTitle,
    });
  };

  const popoverNode = (
    <div
      ref={popoverRef}
      class={
        'fork-popover ' +
        (isMobile ? 'is-mobile' : direction === 'left' ? 'dir-left' : 'dir-right')
      }
      role="dialog"
      aria-label={t('chat.forkTitle')}
      style={
        isMobile
          ? undefined
          : coords
            ? { top: `${coords.top}px`, left: `${coords.left}px`, visibility: 'visible' }
            : { top: '-9999px', left: '-9999px', visibility: 'hidden' }
      }
      onClick={(e) => e.stopPropagation()}
    >
      <div class="fork-popover-body">
        <div class="fork-popover-menu" role="tablist" aria-label={t('chat.forkTitle')}>
          <button
            type="button"
            role="tab"
            aria-selected={mode === 'copy'}
            class={'fork-popover-menu-item' + (mode === 'copy' ? ' active' : '')}
            onClick={() => {
              setMode('copy');
              focusTitleEnd();
            }}
          >
            {t('chat.forkCopyTo')}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={mode === 'move'}
            class={'fork-popover-menu-item' + (mode === 'move' ? ' active' : '')}
            onClick={() => {
              setMode('move');
              focusTitleEnd();
            }}
          >
            {t('chat.forkMoveTo')}
          </button>
        </div>

        <div class="fork-popover-controls">
          <div class="fork-popover-workspace">
            <WorkspaceSelector
              projects={projects}
              value={workingDir}
              defaultFallback={currentCwd}
              onChange={handleWorkspaceChange}
              isFormButton={true}
              disabled={submitting}
              onPickerOpenChange={(open) => {
                pickerOpenRef.current = open;
              }}
            />
          </div>

          <input
            ref={titleInputRef}
            type="text"
            class="fork-popover-title-input"
            value={title}
            disabled={submitting}
            placeholder={t('chat.forkTitlePlaceholder')}
            aria-label={t('chat.forkTitlePlaceholder')}
            onInput={(e) => {
              titleDirtyRef.current = true;
              setTitle((e.target as HTMLInputElement).value);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !(e as unknown as { isComposing?: boolean }).isComposing) {
                e.preventDefault();
                handleConfirm();
              }
            }}
          />
          <button
            type="button"
            class="fork-popover-confirm-btn"
            disabled={submitting}
            title={t('chat.forkConfirm')}
            aria-label={t('chat.forkConfirm')}
            onClick={handleConfirm}
          >
            {submitting ? '…' : '✓'}
          </button>
        </div>
      </div>
    </div>
  );

  const wrapped = isMobile ? (
    <div
      class="fork-popover-backdrop"
      onClick={() => {
        if (!submitting && !pickerOpenRef.current) onClose();
      }}
    >
      {popoverNode}
    </div>
  ) : popoverNode;

  return typeof document !== 'undefined' ? createPortal(wrapped, document.body) : wrapped;
}
