import { useState, useEffect, useRef, useCallback, useMemo } from 'preact/hooks';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import { Unicode11Addon } from '@xterm/addon-unicode11';
import { WebLinksAddon } from '@xterm/addon-web-links';
import '@xterm/xterm/css/xterm.css';
import {
  createTerminalSession,
  fetchTerminalList,
  closeTerminalSession,
  sendTerminalInput,
} from '../api';
import { showToast } from './Toast';
import { useT, useSettings } from '../settings';
import { getPageZoom } from '../lib/pageZoom';
import {
  SHELL_CONFIGS,
  resolveHostPlatform,
  getPlatformShells,
  getDefaultShellForPlatform,
  getMainstreamShell,
  inferShellFromTab,
  getSavedSessions,
  saveSessions,
  getSavedActiveTab,
  saveActiveTab,
  areAllTerminalsClosed,
  markAllTerminalsClosed,
  getSavedTerminalCount,
  registerTerminalRunHandler,
  type TerminalTab,
  type ShellOption,
  type HostPlatform,
} from '../lib/terminalStorage';
import {
  buildTerminalWsUrl,
  createAttemptState,
  createTerminalSyncCursor,
  processTerminalFrame,
  type TerminalSyncCursor,
} from '../lib/terminalReconnect';

export {
  SHELL_CONFIGS,
  resolveHostPlatform,
  getPlatformShells,
  getDefaultShellForPlatform,
  getMainstreamShell,
  inferShellFromTab,
  getSavedTerminalCount,
  type TerminalTab,
  type ShellOption,
  type HostPlatform,
};

function measureTerminalGrid(term: Terminal, container: HTMLElement): { cols: number; rows: number } | null {
  const core = (term as unknown as {
    _core?: {
      _renderService?: {
        dimensions?: { css?: { cell?: { width?: number; height?: number } } };
      };
    };
  })._core;
  let cellW = core?._renderService?.dimensions?.css?.cell?.width || 0;
  let cellH = core?._renderService?.dimensions?.css?.cell?.height || 0;

  // 兜底与动态校准：若 renderService 尚未刷出 dimensions（或由于隐藏处于 paused），
  // 按照等宽字体比例基于当前 fontSize 精准推算，确保网格始终铺满且计算可用
  if (cellW <= 0 || cellH <= 0) {
    const fs = term.options.fontSize || 12;
    // Cascadia Mono / Consolas 等宽字体的长宽比通常为 0.605 : 1
    cellW = Math.round(fs * 0.605 * 100) / 100;
    cellH = Math.round(fs * (term.options.lineHeight || 1) * 1.25 * 100) / 100;
  }
  if (cellW <= 0 || cellH <= 0) return null;

  const style = window.getComputedStyle(container);
  const padX = (parseFloat(style.paddingLeft) || 0) + (parseFloat(style.paddingRight) || 0);
  const padY = (parseFloat(style.paddingTop) || 0) + (parseFloat(style.paddingBottom) || 0);
  // 与 @xterm/addon-fit 一样预留 14px 滚动条，避免最后一列被挡住后提前换行。
  const scrollbar = term.options.scrollback === 0 ? 0 : 14;
  const availW = Math.max(0, container.clientWidth - padX - scrollbar);
  const availH = Math.max(0, container.clientHeight - padY);
  if (availW < cellW || availH < cellH) return null;
  return {
    cols: Math.max(2, Math.min(500, Math.floor(availW / cellW))),
    rows: Math.max(1, Math.min(200, Math.floor(availH / cellH))),
  };
}

export interface TerminalPanelProps {
  cwd?: string;
  active?: boolean;
  onTabsCountChange?: (count: number) => void;
}

const DARK_TERMINAL_THEME = {
  background: '#0d1117',
  foreground: '#c9d1d9',
  cursor: '#58a6ff',
  cursorAccent: '#0d1117',
  selectionBackground: 'rgba(56, 139, 253, 0.4)',
  black: '#282c34',
  red: '#f85149',
  green: '#3fb950',
  yellow: '#d29922',
  blue: '#58a6ff',
  magenta: '#bc8cff',
  cyan: '#39c5cf',
  white: '#b1bac4',
  brightBlack: '#6e7681',
  brightRed: '#ff7b72',
  brightGreen: '#56d364',
  brightYellow: '#e3b341',
  brightBlue: '#79c0ff',
  brightMagenta: '#d2a8ff',
  brightCyan: '#56d4dd',
  brightWhite: '#f0f6fc',
};

const LIGHT_TERMINAL_THEME = {
  background: '#ffffff',
  foreground: '#1e293b',
  cursor: '#0f172a',
  cursorAccent: '#ffffff',
  selectionBackground: 'rgba(37, 99, 235, 0.25)',
  black: '#0f172a',
  red: '#cf222e',
  green: '#116329',
  yellow: '#4d2d00',
  blue: '#0969da',
  magenta: '#8250df',
  cyan: '#1b7c83',
  white: '#6e7781',
  brightBlack: '#57606a',
  brightRed: '#a40e26',
  brightGreen: '#1a7f37',
  brightYellow: '#633c01',
  brightBlue: '#218bff',
  brightMagenta: '#a475f9',
  brightCyan: '#3192aa',
  brightWhite: '#8c959f',
};

export function TerminalPanel({ cwd, active, onTabsCountChange }: TerminalPanelProps) {
  const t = useT();
  const { theme, effectiveTheme } = useSettings();
  const isDark = effectiveTheme ? effectiveTheme === 'dark' : (theme === 'dark');

  const sessionScopeKey = cwd || 'default';

  const [tabs, setTabs] = useState<TerminalTab[]>(() => {
    if (areAllTerminalsClosed(cwd)) return [];
    const saved = getSavedSessions(cwd);
    return saved ?? [];
  });

  const [activeTabId, setActiveTabIdState] = useState<string>(() => {
    const saved = getSavedActiveTab(cwd);
    if (saved && tabs.some((t) => t.id === saved)) return saved;
    return tabs[0]?.id || '';
  });

  // 仅真正激活看过的标签页才实例化 xterm 与建立 WebSocket，其余后台标签页延后到首次点击时再建连
  const [activatedTabIds, setActivatedTabIds] = useState<Record<string, boolean>>(() => {
    const initialId = getSavedActiveTab(cwd) || tabs[0]?.id || '';
    return initialId ? { [initialId]: true } : {};
  });

  useEffect(() => {
    if (!activeTabId) return;
    setActivatedTabIds((prev) => (prev[activeTabId] ? prev : { ...prev, [activeTabId]: true }));
  }, [activeTabId]);

  const setActiveTabId = useCallback(
    (idOrFn: string | ((prev: string) => string)) => {
      setActiveTabIdState((prev) => {
        const next = typeof idOrFn === 'function' ? idOrFn(prev) : idOrFn;
        saveActiveTab(next, cwd);
        return next;
      });
    },
    [cwd]
  );

  const [hostPlatform, setHostPlatform] = useState<HostPlatform>(() => resolveHostPlatform(cwd));
  const isHostWin = hostPlatform === 'windows';
  const currentPlatformShells = getPlatformShells(hostPlatform);

  useEffect(() => {
    const detected = resolveHostPlatform(cwd);
    if (detected !== hostPlatform) {
      setHostPlatform(detected);
    }
  }, [cwd, hostPlatform]);

  useEffect(() => {
    onTabsCountChange?.(tabs.length);
  }, [tabs.length, onTabsCountChange]);
  const [shellDropdownOpen, setShellDropdownOpen] = useState(false);
  const shellDropdownRef = useRef<HTMLDivElement>(null);

  const [preferredShell, setPreferredShell] = useState<string>(() => {
    const initPlat = resolveHostPlatform(cwd);
    const validIds = getPlatformShells(initPlat).map((s) => s.id);
    try {
      const stored = localStorage.getItem('jeikcode:terminal_preferred_shell');
      if (stored && validIds.includes(stored)) return stored;
    } catch {}
    return getDefaultShellForPlatform(initPlat);
  });

  // 保证 preferredShell 与宿主机平台匹配 (例如手机访问 Windows 宿主时，自动纠正客户端历史存留的 'bash' 为 'powershell' 或 'gitbash')
  useEffect(() => {
    const validIds = currentPlatformShells.map((s) => s.id);
    if (!validIds.includes(preferredShell)) {
      const next = preferredShell === 'bash' && hostPlatform === 'windows' ? 'gitbash' : getDefaultShellForPlatform(hostPlatform);
      setPreferredShell(next);
      try {
        localStorage.setItem('jeikcode:terminal_preferred_shell', next);
      } catch {}
    }
  }, [hostPlatform, currentPlatformShells, preferredShell]);

  // 终端独立基础字号 (Ctrl+滚轮在终端内部独立缩放)
  const [termFontSize, setTermFontSize] = useState<number>(() => {
    try {
      return Number(localStorage.getItem('jeikcode:terminal_fontsize')) || 12;
    } catch {
      return 12;
    }
  });
  const termFontSizeRef = useRef(termFontSize);
  termFontSizeRef.current = termFontSize;

  const panelRootRef = useRef<HTMLDivElement>(null);

  // 原生代输命令编辑框（打开终端时默认展开）
  const [scratchpadOpen, setScratchpadOpen] = useState<boolean>(() => {
    try {
      const saved = localStorage.getItem('jeikcode:terminal:scratchpad_open');
      return saved !== null ? saved === 'true' : true;
    } catch {
      return true;
    }
  });

  const toggleScratchpad = () => {
    setScratchpadOpen((prev) => {
      const next = !prev;
      try {
        localStorage.setItem('jeikcode:terminal:scratchpad_open', String(next));
      } catch {}
      return next;
    });
  };
  const [scratchpadText, setScratchpadText] = useState(() => {
    try {
      return window.sessionStorage?.getItem(`jeikcode:terminal:scratchpad:${sessionScopeKey}`) || '';
    } catch {
      return '';
    }
  });

  // 每个 Tab 对应一个真实的 xterm 终端仿真器与 WebSocket 实例
  const pendingCommandsRef = useRef<Map<string, string>>(new Map());
  const termMap = useRef<
    Map<
      string,
      {
        term: Terminal;
        fitAddon: FitAddon;
        container: HTMLElement | null;
        ws: WebSocket | null;
        ro?: ResizeObserver;
        layoutSync?: (immediate: boolean, force?: boolean) => void;
        lastSentCols?: number;
        lastSentRows?: number;
        syncCursor?: TerminalSyncCursor;
        tuiActive?: boolean;
        innerWheelArmed?: boolean;
        wheelAbort?: AbortController;
      }
    >
  >(new Map());
  // 终端只在「用户主动打开/切换终端」时抢焦点。页面刷新时右侧终端可能仍是
  // 上次保存的 active tab，但焦点必须留给对话输入框，绝不能由挂载阶段抢走。
  const focusOnNextLayoutRef = useRef(false);
  const panelActiveRef = useRef(active !== false);

  // 画面失效标记：面板隐藏或页面挂起时置位，回来后必须整体重绘一次。
  // 只在真的可能失效时才重绘，避免无谓的 DOM 重绘（重绘会重建行节点、清掉终端里的文本选区）。
  const stalePaintRef = useRef(false);

  // 面板恢复可见时，把所有终端（含挂机后台标签）整屏重绘一次。
  // xterm v6 在容器不可见时会暂停渲染（RenderService._isPaused），期间所有渲染请求被丢弃，
  // 恢复可见只有命中“自愈标记”才会补画；挂机期间没有任何写入时标记不会置位，
  // 于是所有终端（不只是当前可见的那个）都会停在空白（黑屏）。
  //
  // 安全性：term.refresh() 只走渲染器重绘（CoreBrowserTerminal.refresh → RenderService.refreshRows），
  // 不经过 onData、不发送任何字节到 PTY、不做 resize，因此绝不会让已运行的终端掉线。
  // 这里只做重绘、不做尺寸同步：遍历后台终端触发 ConPTY resize 会打乱后台命令行对齐。
  const repaintAllTerminals = useCallback((force = false) => {
    if (!force && !stalePaintRef.current) return;
    stalePaintRef.current = false;
    for (const record of termMap.current.values()) {
      try {
        record.term.refresh(0, Math.max(0, record.term.rows - 1));
      } catch {}
    }
  }, []);

  // 1. 终端内部 Ctrl + 鼠标滚轮独立调整字号（在捕获阶段拦截，阻止触发全局缩放）
  useEffect(() => {
    const el = panelRootRef.current;
    if (!el) return;
    const handleCaptureWheel = (e: WheelEvent) => {
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation();
        const delta = e.deltaY < 0 ? 1 : -1;
        setTermFontSize((prev) => {
          const next = Math.max(9, Math.min(28, prev + delta));
          try {
            localStorage.setItem('jeikcode:terminal_fontsize', String(next));
          } catch {}
          return next;
        });
      }
    };
    el.addEventListener('wheel', handleCaptureWheel, { capture: true, passive: false });
    return () => {
      el.removeEventListener('wheel', handleCaptureWheel, { capture: true } as any);
    };
  }, []);

  // 1.5 捕获阶段拦截 Ctrl+Shift+C / Ctrl+Shift+V：
  // 彻底阻止 Chromium/Edge 默认触发开发者工具 Inspect Element，同时对齐终端与代发框的复制粘贴
  useEffect(() => {
    const el = panelRootRef.current;
    if (!el) return;
    const handleCaptureKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey) {
        const key = e.key.toLowerCase();
        if (key === 'c' || key === 'v') {
          e.preventDefault();
          e.stopPropagation();
          e.stopImmediatePropagation();

          const isScratchpad = Boolean(
            document.activeElement &&
            document.activeElement.classList.contains('scratchpad-textarea')
          );

          if (key === 'c') {
            // 复制操作：严格区分代发框与终端内部
            if (isScratchpad) {
              const ta = document.activeElement as HTMLTextAreaElement;
              const start = ta.selectionStart;
              const end = ta.selectionEnd;
              const textToCopy = start !== end ? ta.value.slice(start, end) : ta.value;
              if (textToCopy) {
                void navigator.clipboard?.writeText(textToCopy);
                showToast(t('terminal.copied'), 'info');
              }
            } else {
              // 焦点在终端（xterm-helper-textarea 或终端视口内部）
              const activeRecord = termMap.current.get(activeTabId);
              const sel = activeRecord?.term.getSelection();
              if (sel) {
                void navigator.clipboard?.writeText(sel);
                showToast(t('terminal.copied'), 'info');
              }
            }
          } else if (key === 'v') {
            // 粘贴操作：严格区分代发框与终端内部
            if (isScratchpad) {
              const ta = document.activeElement as HTMLTextAreaElement;
              void navigator.clipboard?.readText().then((pasteText) => {
                if (pasteText) {
                  const start = ta.selectionStart ?? 0;
                  const end = ta.selectionEnd ?? 0;
                  const val = ta.value;
                  const next = val.slice(0, start) + pasteText + val.slice(end);
                  setScratchpadText(next);
                  requestAnimationFrame(() => {
                    ta.selectionStart = ta.selectionEnd = start + pasteText.length;
                    ta.focus();
                  });
                }
              });
            } else {
              // 焦点在终端内部：读取系统剪贴板并立即发送到后台 PTY 终端进行粘贴
              const activeRecord = termMap.current.get(activeTabId);
              if (activeRecord?.ws && activeRecord.ws.readyState === WebSocket.OPEN) {
                void navigator.clipboard?.readText().then((txt) => {
                  if (txt && activeRecord.ws && activeRecord.ws.readyState === WebSocket.OPEN) {
                    activeRecord.ws.send(txt.replace(/\r\n/g, '\r').replace(/\n/g, '\r'));
                  }
                });
              }
            }
          }
        }
      }
    };
    el.addEventListener('keydown', handleCaptureKeyDown, { capture: true });
    return () => {
      el.removeEventListener('keydown', handleCaptureKeyDown, { capture: true } as any);
    };
  }, [activeTabId, t]);

  // 字号变化先改格子，PTY 尺寸防抖后再通知。滚轮连缩放时如果每一步都 resize ConPTY，
  // 控制台会反复重绘并插入空行，提示符和命令就对不齐。
  useEffect(() => {
    for (const record of termMap.current.values()) {
      try {
        record.term.options.fontSize = termFontSize;
      } catch {}
    }
    const frame = requestAnimationFrame(() => {
      if (active === false) return;
      termMap.current.get(activeTabId)?.layoutSync?.(false);
    });
    return () => cancelAnimationFrame(frame);
  }, [termFontSize, active, activeTabId]);

  // 页面缩放或窗口变化时，按同一套格子重新对齐当前终端。
  useEffect(() => {
    const onZoomOrResize = () => {
      if (active === false) return;
      requestAnimationFrame(() => {
        termMap.current.get(activeTabId)?.layoutSync?.(false);
      });
    };
    window.addEventListener('jeikcode:zoom_change', onZoomOrResize);
    window.addEventListener('resize', onZoomOrResize);
    return () => {
      window.removeEventListener('jeikcode:zoom_change', onZoomOrResize);
      window.removeEventListener('resize', onZoomOrResize);
    };
  }, [active, activeTabId]);

  // 终端主题跟随全局亮/暗：亮色模式用高对比浅色终端，暗色用经典深色终端。
  useEffect(() => {
    for (const { term } of termMap.current.values()) {
      term.options.theme = isDark ? DARK_TERMINAL_THEME : LIGHT_TERMINAL_THEME;
    }
  }, [isDark]);

  // 建立或重新连接指定 Tab 的 WebSocket PTY 串流（支持休眠唤醒与意外断线增量续传）
  const connectTabSocket = useCallback(
    (
      tab: TerminalTab,
      record: {
        term: Terminal;
        fitAddon: FitAddon;
        ws: WebSocket | null;
        layoutSync?: (immediate: boolean, force?: boolean) => void;
        lastSentCols?: number;
        lastSentRows?: number;
        syncCursor?: TerminalSyncCursor;
      },
      isInitial = false
    ) => {
      if (
        record.ws &&
        (record.ws.readyState === WebSocket.OPEN || record.ws.readyState === WebSocket.CONNECTING)
      ) {
        return;
      }
      if (record.ws) {
        record.ws.onopen = null;
        record.ws.onmessage = null;
        record.ws.onclose = null;
        record.ws.onerror = null;
      }
      try {
        const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
        const tabShell = inferShellFromTab(tab, hostPlatform);
        const cols = Math.min(500, Math.max(2, record.term.cols || 80));
        const rows = Math.min(200, Math.max(1, record.term.rows || 24));
        let token = '';
        try {
          token =
            sessionStorage.getItem('jeikcode_webui_token') ||
            localStorage.getItem('jeikcode_webui_token') ||
            '';
        } catch {}
        if (!token) {
          try {
            const m = document.cookie.match(/jeikcode_webui(?:_\d+)?=([^;]+)/);
            if (m && m[1]) token = m[1].trim();
          } catch {}
        }
        if (!token) {
          try {
            const search = new URLSearchParams(window.location.search);
            token = search.get('token') || '';
          } catch {}
        }
        const syncCursor = (record.syncCursor ??= createTerminalSyncCursor());
        const baseWsUrl = `${protocol}//${window.location.host}/terminal/ws?id=${encodeURIComponent(tab.id)}&cwd=${encodeURIComponent(cwd || '')}&shell=${encodeURIComponent(tabShell)}&cols=${cols}&rows=${rows}${token ? `&token=${encodeURIComponent(token)}` : ''}`;
        const wsUrl = buildTerminalWsUrl(baseWsUrl, syncCursor);
        const ws = new WebSocket(wsUrl);
        record.lastSentCols = 0;
        record.lastSentRows = 0;
        record.ws = ws;

        const attempt = createAttemptState(syncCursor, isInitial);

        ws.onopen = () => {
          if (record.ws !== ws) return;
          record.layoutSync?.(true, true);
          if (isInitial) {
            const initialCmd = pendingCommandsRef.current.get(tab.id);
            if (initialCmd) {
              pendingCommandsRef.current.delete(tab.id);
              setTimeout(() => {
                if (record.ws && record.ws.readyState === WebSocket.OPEN) {
                  const trimmed = initialCmd.trimEnd();
                  const normalized = trimmed.replace(/\r?\n/g, '\r') + '\r';
                  record.ws.send(normalized);
                  setTimeout(() => {
                    try {
                      record.term.focus();
                    } catch {}
                  }, 50);
                }
              }, 400);
            }
          }
        };

        ws.onmessage = (event) => {
          if (record.ws !== ws) return;
          const { shouldReset, output } = processTerminalFrame(event.data, syncCursor, attempt);
          if (shouldReset) {
            try {
              record.term.reset();
            } catch {}
          }
          if (output) {
            record.term.write(output);
          }
        };

        ws.onclose = () => {
          // 保留当前连接对象与 syncCursor 状态，等待唤醒增量重连
        };

        ws.onerror = () => {
          // 仅在从未收到过真实数据时显示兜底就绪提示符，避免断线重连失败时污染已有终端画面
          setTimeout(() => {
            if (
              record.ws === ws &&
              !syncCursor.hasReceivedData &&
              !attempt.receivedDataOnAttempt &&
              ws.readyState !== WebSocket.OPEN
            ) {
              const promptChar = tabShell.includes('powershell') ? 'PS ' : tabShell.includes('cmd') ? '' : '$ ';
              const cwdDisplay = (cwd || '.').replace(/\\/g, '/');
              record.term.write(`\r\n\x1b[32m[JeikCode Terminal - ${tabShell}]\x1b[0m\r\n${promptChar}${cwdDisplay}> `);
            }
          }, 800);
        };
      } catch {}
    },
    [cwd, hostPlatform]
  );

  // 绑定或挂载 Terminal 实例到对应 DOM 容器，装配全套官方 Addons 并连接 WebSocket PTY 串流
  const bindTerminalContainer = useCallback(
    (tab: TerminalTab, el: HTMLElement | null) => {
      if (!el) return;
      const tabId = tab.id;
      let record = termMap.current.get(tabId);
      if (!record) {
        const term = new Terminal({
          cursorBlink: true,
          cursorStyle: 'block',
          fontSize: termFontSizeRef.current,
          fontFamily: '"Cascadia Mono", Consolas, "Courier New", monospace',
          lineHeight: 1,
          letterSpacing: 0,
          theme: isDark ? DARK_TERMINAL_THEME : LIGHT_TERMINAL_THEME,
          allowProposedApi: true,
          scrollback: 10000,
          windowsPty: isHostWin ? { backend: 'conpty' } : undefined,
        });

        // 1. 装载官方自适应尺寸插件（度量失败时的兜底）
        const fitAddon = new FitAddon();
        term.loadAddon(fitAddon);

        // 2. 装载官方 Unicode11 字符宽度对齐插件（解决中文/Emoji错位）
        try {
          const unicode11Addon = new Unicode11Addon();
          term.loadAddon(unicode11Addon);
          term.unicode.activeVersion = '11';
        } catch {}

        // 3. 装载官方 Web 链接插件
        try {
          const webLinksAddon = new WebLinksAddon((_e, uri) => {
            window.open(uri, '_blank');
          });
          term.loadAddon(webLinksAddon);
        } catch {}

        term.open(el);

        // System ConPTY consumes DECSET 1002/1006, so xterm.js never enters
        // mouse tracking for a Windows TUI. The TUI encodes ownership in an
        // invisible zero-width suffix on its OSC title (U+2063); watch it
        // here. Clicking inside the terminal arms inner-panel wheel routing;
        // clicking elsewhere returns wheel to xterm's native scrollback.
        term.onTitleChange((title: string) => {
          const cur = termMap.current.get(tabId);
          if (cur) cur.tuiActive = title.includes('\u2063');
        });

        const wheelAbort = new AbortController();
        el.addEventListener(
          'pointerdown',
          (ev) => {
            const target = ev.target;
            const cur = termMap.current.get(tabId);
            if (
              cur?.tuiActive &&
              target instanceof Node &&
              term.element?.contains(target)
            ) {
              cur.innerWheelArmed = true;
            }
          },
          { capture: true, signal: wheelAbort.signal },
        );
        document.addEventListener(
          'pointerdown',
          (ev) => {
            const cur = termMap.current.get(tabId);
            if (!cur) return;
            const target = ev.target;
            if (!(target instanceof Node) || !term.element?.contains(target)) {
              cur.innerWheelArmed = false;
            }
          },
          { capture: true, signal: wheelAbort.signal },
        );

        const forwardSgrWheel = (ev: WheelEvent) => {
          if (ev.ctrlKey || ev.metaKey || ev.shiftKey) return;
          if (Math.abs(ev.deltaY) < 0.5) return;
          const current = termMap.current.get(tabId);
          const tuiActive = Boolean(current?.tuiActive);
          const xtermMouseActive = term.modes.mouseTrackingMode !== 'none';
          if (!tuiActive && !xtermMouseActive) return;
          if (!current?.innerWheelArmed) {
            if (!xtermMouseActive) return;
            // Keep outer terminal/xterm scrollback usable even if xterm saw
            // an old mouse mode or ConPTY passed one through.
            ev.preventDefault();
            ev.stopImmediatePropagation();
            const steps = Math.max(1, Math.min(10, Math.round(Math.abs(ev.deltaY) / 40) || 1));
            try {
              term.scrollLines(ev.deltaY < 0 ? -steps : steps);
            } catch {}
            return;
          }
          ev.preventDefault();
          ev.stopImmediatePropagation();
          const screenEl = term.element?.querySelector('.xterm-screen') as HTMLElement | null;
          const rect = (screenEl || term.element)?.getBoundingClientRect();
          let col = 1;
          let row = 1;
          if (rect && rect.width > 0 && rect.height > 0) {
            col = Math.max(
              1,
              Math.min(term.cols, Math.floor(((ev.clientX - rect.left) / rect.width) * term.cols) + 1),
            );
            row = Math.max(
              1,
              Math.min(term.rows, Math.floor(((ev.clientY - rect.top) / rect.height) * term.rows) + 1),
            );
          }
          const button = ev.deltaY < 0 ? 64 : 65;
          const seq = `\x1b[<${button};${col};${row}M`;
          const cur = termMap.current.get(tabId);
          if (cur?.ws && cur.ws.readyState === WebSocket.OPEN) {
            cur.ws.send(seq);
            return;
          }
          try {
            term.input(seq, true);
          } catch {}
        };
        term.element?.addEventListener('wheel', forwardSgrWheel, {
          capture: true,
          passive: false,
        });

        let resizeTimer: ReturnType<typeof setTimeout> | null = null;
        let fitting = false;

        const measureAndFit = () => {
          const targetEl = termMap.current.get(tabId)?.container || el;
          if (!targetEl || targetEl.clientWidth < 40 || targetEl.clientHeight < 24) return;
          const grid = measureTerminalGrid(term, targetEl);
          if (!grid) {
            try {
              fitAddon.fit();
            } catch {}
            return;
          }
          if (grid.cols === term.cols && grid.rows === term.rows) return;
          fitting = true;
          try {
            term.resize(grid.cols, grid.rows);
          } catch {
          } finally {
            fitting = false;
          }
        };

        const sendPtySize = (force = false) => {
          const cur = termMap.current.get(tabId);
          if (!cur?.ws || cur.ws.readyState !== WebSocket.OPEN) return;
          const cols = term.cols;
          const rows = term.rows;
          if (cols < 2 || rows < 1) return;
          if (!force && cols === cur.lastSentCols && rows === cur.lastSentRows) return;
          cur.lastSentCols = cols;
          cur.lastSentRows = rows;
          cur.ws.send(JSON.stringify({ resize: { cols, rows } }));
        };

        // immediate：立刻把格子同步给 PTY（打开、切标签）。
        // 否则防抖，避免字号滚轮每一步都让 ConPTY 重绘并打乱命令对齐。
        const layoutSync = (immediate: boolean, force = false) => {
          measureAndFit();
          // xterm v6 内部用 IntersectionObserver 在容器不可见时暂停渲染（display:none 会命中），
          // 恢复可见时只有“隐藏期间发生过写入/尺寸变化”才会自愈重绘，否则视口会一直停在空白（黑屏）。
          // 这里无条件整屏重绘一次：可见时立刻出画；仍处于暂停态时 xterm 只记录待刷新标记，
          // 等真正恢复可见时由它自身补画，两条路径都能保证画面回来。
          try {
            term.refresh(0, Math.max(0, term.rows - 1));
          } catch {}
          if (immediate) {
            if (resizeTimer) clearTimeout(resizeTimer);
            resizeTimer = null;
            sendPtySize(force);
            return;
          }
          if (resizeTimer) clearTimeout(resizeTimer);
          resizeTimer = setTimeout(() => {
            resizeTimer = null;
            sendPtySize(force);
          }, 160);
        };

        const ro = new ResizeObserver(() => {
          layoutSync(false);
        });
        ro.observe(el);

        record = {
          term,
          fitAddon,
          container: el,
          ws: null,
          ro,
          layoutSync,
          lastSentCols: 0,
          lastSentRows: 0,
          tuiActive: false,
          innerWheelArmed: false,
          wheelAbort,
        };
        termMap.current.set(tabId, record);

        measureAndFit();
        connectTabSocket(tab, record, true);
        term.onData((data) => {
          const cur = termMap.current.get(tabId);
          if (cur?.ws && cur.ws.readyState === WebSocket.OPEN) {
            cur.ws.send(data);
          }
        });

        term.onResize(() => {
          if (fitting) return;
          layoutSync(false);
        });

        // 快捷键增强 (复制、粘贴)，坚决阻止浏览器拦截打开开发者工具
        term.attachCustomKeyEventHandler((e: KeyboardEvent) => {
          if ((e.ctrlKey || e.metaKey) && e.shiftKey) {
            const key = e.key.toLowerCase();
            if (key === 'c' || key === 'v') {
              e.preventDefault();
              e.stopPropagation();
              e.stopImmediatePropagation();
              return false;
            }
          }
          return true;
        });

        // 不在挂载阶段 focus：刷新时终端会被重建，focus 会把键盘从对话输入框抢走。
        // 用户点击终端视口时 xterm 自己会获取焦点；主动打开终端面板由下方 effect 处理。
      } else if (record.container !== el) {
        // 容器 DOM 节点发生变更（如切换 session 重新挂载、tabs 重排等）：
        // 1. 断开旧容器的 ResizeObserver 监听，并在新容器上重新建立监听
        try {
          record.ro?.disconnect();
        } catch {}
        record.container = el;

        // 2. 将终端 DOM 挂载到新容器
        if (record.term.element && record.term.element.parentElement !== el) {
          el.appendChild(record.term.element);
        } else if (!record.term.element) {
          record.term.open(el);
        }

        // 3. 重新建立 ResizeObserver 监听新的容器 el
        const ro = new ResizeObserver(() => {
          record?.layoutSync?.(false);
        });
        ro.observe(el);
        record.ro = ro;

        // 4. 强制执行自适应排版和刷新；焦点留待用户真正切到终端页签时再给。
        record.layoutSync?.(true, true);
      }
    },
    [isDark, t, cwd, preferredShell, connectTabSocket]
  );

  // 激活 Tab 切换 / 终端面板重新可见时：检查连接自愈、平滑重测；
  // 只有用户主动打开终端（或点击终端页签）才把焦点交给 xterm。
  useEffect(() => {
    const activeNow = active !== false;
    const becameActive = activeNow && !panelActiveRef.current;
    panelActiveRef.current = activeNow;
    const record = termMap.current.get(activeTabId);
    const activeTab = tabs.find((t) => t.id === activeTabId);
    if (record && activeTab) {
      const broken =
        !record.ws ||
        record.ws.readyState === WebSocket.CLOSED ||
        record.ws.readyState === WebSocket.CLOSING;
      if (broken) {
        // 面板从隐藏恢复时 active 会翻转，此处必须重做一次断线检查：
        // 切换右侧面板不会触发 visibilitychange / focus，若 WebSocket 已在隐藏期间断开，
        // 漏掉这次重连，终端就会永远停在空视口（黑屏）且无法再接收输出。
        connectTabSocket(activeTab, record, false);
      }
      if (!activeNow) return;
      const shouldFocus = becameActive || focusOnNextLayoutRef.current;
      focusOnNextLayoutRef.current = false;
      requestAnimationFrame(() => {
        try {
          record.layoutSync?.(true);
          record.term.refresh(0, Math.max(0, record.term.rows - 1));
          if (shouldFocus) record.term.focus();
        } catch {}
      });
    }
  }, [activeTabId, tabs, connectTabSocket, active]);

  // 当终端切回前台可见状态时 (active 变化或从隐藏恢复)，执行多阶段自愈重绘拟合，杜绝切后台尺寸坍缩与停在黑屏
  useEffect(() => {
    if (active === false) {
      // 面板进入隐藏：xterm 渲染被暂停，回来时必须整体重绘一次
      stalePaintRef.current = true;
      return;
    }
    // 先把全部终端（含挂机后台标签）强制重绘出来，再做当前可见终端的尺寸自愈。
    repaintAllTerminals(true);
    const activeRec = termMap.current.get(activeTabId);
    activeRec?.layoutSync?.(true);
    try {
      activeRec?.term.refresh(0, Math.max(0, (activeRec.term.rows || 1) - 1));
    } catch {}

    const timer1 = setTimeout(() => {
      termMap.current.get(activeTabId)?.layoutSync?.(false);
      repaintAllTerminals(true);
    }, 80);
    const timer2 = setTimeout(() => {
      termMap.current.get(activeTabId)?.layoutSync?.(true);
      repaintAllTerminals(true);
    }, 250);
    return () => {
      clearTimeout(timer1);
      clearTimeout(timer2);
    };
  }, [active, activeTabId, repaintAllTerminals]);

  // 页面离开切回（visibilitychange）、窗口恢复焦点（focus）时，自动健康检查并对断开的终端自愈重连
  useEffect(() => {
    const handleWakeup = () => {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') {
        // 页面挂起：浏览器会冻结渲染，回来时画面可能已失效
        stalePaintRef.current = true;
        return;
      }
      for (const tab of tabs) {
        const record = termMap.current.get(tab.id);
        if (record) {
          if (!record.ws || record.ws.readyState === WebSocket.CLOSED || record.ws.readyState === WebSocket.CLOSING) {
            connectTabSocket(tab, record, false);
          }
        }
      }
      if (active !== false) {
        setTimeout(() => {
          termMap.current.get(activeTabId)?.layoutSync?.(true);
          repaintAllTerminals();
        }, 120);
      } else {
        // 页面从后台恢复时同样要重绘全部终端，避免挂机标签停在空白黑屏
        repaintAllTerminals();
      }
    };
    document.addEventListener('visibilitychange', handleWakeup);
    window.addEventListener('focus', handleWakeup);
    return () => {
      document.removeEventListener('visibilitychange', handleWakeup);
      window.removeEventListener('focus', handleWakeup);
    };
  }, [tabs, active, activeTabId, connectTabSocket, repaintAllTerminals]);

  // 同步并拉取后端项目常驻终端会话（跨页面刷新、多标签、异地访问保持强一致广播同步，彻底消除死尸缓存污染）
  const syncWithBackend = useCallback(async () => {
    try {
      const res = await fetchTerminalList(cwd);
      if (res.success) {
        if (res.platform && res.platform !== hostPlatform) {
          setHostPlatform(res.platform);
          try {
            localStorage.setItem('jeikcode:host_platform', res.platform);
          } catch {}
        }
        const activePlat = res.platform || hostPlatform;
        const enriched = (res.terminals || []).map((t: TerminalTab) => {
          const inferred = inferShellFromTab(t, activePlat);
          let name = t.name;
          // 关键修复：如果宿主机是 Linux/macOS，但之前标签名被错误赋为 powershell 1 等，自动更正标签名称
          if (activePlat !== 'windows' && name && name.toLowerCase().includes('powershell')) {
            name = name.replace(/powershell/gi, inferred);
          } else if (activePlat === 'windows' && name && name.toLowerCase().startsWith('bash') && !name.toLowerCase().includes('git')) {
            name = name.replace(/^bash/gi, 'gitbash');
          }
          return {
            ...t,
            name,
            shell: inferred,
          };
        });

        if (enriched.length > 0) {
          markAllTerminalsClosed(cwd, false);
          // 清理本地已经不在后端运行的无效记录
          const validIds = new Set(enriched.map((t: TerminalTab) => t.id));
          for (const [id, rec] of termMap.current.entries()) {
            if (!validIds.has(id)) {
              try { rec.wheelAbort?.abort(); } catch {}
              try { rec.ro?.disconnect(); } catch {}
              try { rec.ws?.close(); } catch {}
              try { rec.term.dispose(); } catch {}
              termMap.current.delete(id);
            }
          }

          // 以后端真实运行的列表为唯一真值，绝不将本地残留的死尸 merge 回去！
          setTabs(enriched);
          saveSessions(enriched, cwd);
          setActiveTabId((cur) => {
            const saved = getSavedActiveTab(cwd);
            if (saved && enriched.some((t: any) => t.id === saved)) return saved;
            const has = enriched.some((t: any) => t.id === cur);
            return has ? cur : enriched[0]!.id;
          });
        } else {
          // 后端当前没有终端时保持空列表，不再自动新建并触发 30 条 PTY 复活
          for (const [id, record] of termMap.current.entries()) {
            try { record.wheelAbort?.abort(); } catch {}
            try { record.ro?.disconnect(); } catch {}
            try { record.ws?.close(); } catch {}
            try { record.term.dispose(); } catch {}
          }
          termMap.current.clear();
          setTabs([]);
          saveSessions([], cwd);
          setActiveTabIdState('');
          saveActiveTab('', cwd);
        }
      }
    } catch {}
  }, [cwd, preferredShell]);

  useEffect(() => {
    void syncWithBackend();
  }, [syncWithBackend]);

  // 监听后端全局 SSE 广播（terminal_updated 事件）以及本地跨标签同步：实现全设备毫秒级强一致同步
  useEffect(() => {
    const handleRemoteUpdate = (e: Event) => {
      const customEvent = e as CustomEvent<{ cwd?: string }>;
      const eventCwd = customEvent.detail?.cwd;
      const normCur = (cwd || '').replace(/\\/g, '/').toLowerCase();
      const normEvt = (eventCwd || '').replace(/\\/g, '/').toLowerCase();
      if (!normEvt || !normCur || normCur === normEvt || normCur.includes(normEvt) || normEvt.includes(normCur)) {
        void syncWithBackend();
      }
    };
    window.addEventListener('jeikcode:terminal:remote_updated', handleRemoteUpdate);
    return () => {
      window.removeEventListener('jeikcode:terminal:remote_updated', handleRemoteUpdate);
    };
  }, [cwd, syncWithBackend]);

  // 建立同一浏览器各标签页之间的即时广播通道 (0ms 无网络延迟本地同步)
  useEffect(() => {
    if (typeof BroadcastChannel === 'undefined') return;
    const channel = new BroadcastChannel('jeikcode:terminal:sync');
    channel.onmessage = (e) => {
      const msgCwd = e.data?.cwd;
      const normCur = (cwd || '').replace(/\\/g, '/').toLowerCase();
      const normEvt = (msgCwd || '').replace(/\\/g, '/').toLowerCase();
      if (!normEvt || !normCur || normCur === normEvt || normCur.includes(normEvt) || normEvt.includes(normCur)) {
        void syncWithBackend();
      }
    };
    return () => {
      try { channel.close(); } catch {}
    };
  }, [cwd, syncWithBackend]);

  // 每次 tabs 状态变动时持久化同步，保障 background 级别的常驻生命周期
  useEffect(() => {
    saveSessions(tabs, cwd);
  }, [tabs, cwd]);

  // 同步代输命令框内容
  useEffect(() => {
    try {
      window.sessionStorage?.setItem(`jeikcode:terminal:scratchpad:${sessionScopeKey}`, scratchpadText);
    } catch {}
  }, [scratchpadText, sessionScopeKey]);

  // 创建新终端标签
  const createNewTab = useCallback(
    async (shellName = preferredShell, initialCommand?: string) => {
      markAllTerminalsClosed(cwd, false);
      // 用户主动新建终端：允许下一次布局把焦点交给新终端。
      focusOnNextLayoutRef.current = true;
      try {
        const res = await createTerminalSession({ shell: shellName, cwd });
        const newTab: TerminalTab = {
          id: res.terminal_id,
          name: `${res.name}`,
          cwd: res.cwd,
          shell: shellName,
          timestamp: Date.now(),
        };
        if (initialCommand) {
          pendingCommandsRef.current.set(newTab.id, initialCommand);
        }
        setTabs((prev) => [...prev, newTab]);
        setActiveTabId(newTab.id);
      } catch {
        const mockId = `term_${Date.now().toString(36)}`;
        const fallbackTab: TerminalTab = {
          id: mockId,
          name: `${shellName} ${tabs.length + 1}`,
          cwd: cwd || '.',
          shell: shellName,
          timestamp: Date.now(),
        };
        if (initialCommand) {
          pendingCommandsRef.current.set(fallbackTab.id, initialCommand);
        }
        setTabs((prev) => [...prev, fallbackTab]);
        setActiveTabId(mockId);
      }
    },
    [cwd, tabs.length, preferredShell]
  );

  // 监听全局终端执行命令事件（含懒挂载前暂存队列消费，如 /init 自动拉起并执行）
  useEffect(() => {
    const unregisterHandler = registerTerminalRunHandler((command, shell) => {
      const targetShell = shell || getMainstreamShell(hostPlatform);
      void createNewTab(targetShell, command);
    });
    const handleRunCommand = (e: Event) => {
      const customEvent = e as CustomEvent<{ command: string; shell?: string }>;
      const { command, shell } = customEvent.detail || {};
      if (!command) return;
      const targetShell = shell || getMainstreamShell(hostPlatform);
      void createNewTab(targetShell, command);
    };
    window.addEventListener('jeikcode:terminal:run_command', handleRunCommand);
    return () => {
      unregisterHandler();
      window.removeEventListener('jeikcode:terminal:run_command', handleRunCommand);
    };
  }, [createNewTab, hostPlatform]);

  const activeTab = tabs.find((t) => t.id === activeTabId) || tabs[0];

  // 代输命令框发送
  const executeCommand = async (cmdText: string) => {
    if (!cmdText.trim() || !activeTab) return;
    const record = termMap.current.get(activeTab.id);
    const trimmed = cmdText.trimEnd();
    const normalized = trimmed.replace(/\r?\n/g, '\r') + '\r';
    if (record && record.ws && record.ws.readyState === WebSocket.OPEN) {
      record.ws.send(normalized);
      setTimeout(() => {
        try {
          record.term?.focus();
        } catch {}
      }, 50);
    } else {
      // 降级支持：通过 /terminal/input REST 接口直接向常驻会话投递
      try {
        if (record?.term) {
          record.term.write(`\r\n${cmdText.trim()}\r\n`);
        }
        const res = await sendTerminalInput(activeTab.id, cmdText);
        if (res.success && res.output && record?.term) {
          record.term.write(res.output.replace(/\r?\n/g, '\r\n'));
        }
      } catch {}
    }
  };

  const selectAndCreateShell = (shellId: string) => {
    setPreferredShell(shellId);
    try {
      localStorage.setItem('jeikcode:terminal_preferred_shell', shellId);
    } catch {}
    setShellDropdownOpen(false);
    void createNewTab(shellId);
  };

  // 关闭单个终端 Tab（允许全部关闭至 0 个，不再强制保留）
  const closeTab = (tabId: string, e: MouseEvent) => {
    e.stopPropagation();
    const record = termMap.current.get(tabId);
    if (record) {
      try {
        record.wheelAbort?.abort();
      } catch {}
      try {
        record.ro?.disconnect();
      } catch {}
      try {
        record.ws?.close();
      } catch {}
      try {
        record.term.dispose();
      } catch {}
      termMap.current.delete(tabId);
    }
    const remaining = tabs.filter((t) => t.id !== tabId);
    setTabs(remaining);
    saveSessions(remaining, cwd);
    if (remaining.length === 0) {
      markAllTerminalsClosed(cwd, true);
      setActiveTabIdState('');
      saveActiveTab('', cwd);
    } else if (activeTabId === tabId) {
      focusOnNextLayoutRef.current = true;
      setActiveTabId(remaining[remaining.length - 1]!.id);
    }
    void closeTerminalSession(tabId);
    try {
      if (typeof BroadcastChannel !== 'undefined') {
        const bc = new BroadcastChannel('jeikcode:terminal:sync');
        bc.postMessage({ type: 'sync', cwd });
        bc.close();
      }
    } catch {}
  };

  // 关闭所有终端标签（真正清理并保持空列表，绝不复活幽灵终端）
  const closeAllTabs = () => {
    tabs.forEach((tab) => {
      const record = termMap.current.get(tab.id);
      if (record) {
        try { record.wheelAbort?.abort(); } catch {}
        try { record.ro?.disconnect(); } catch {}
        try { record.ws?.close(); } catch {}
        try { record.term.dispose(); } catch {}
        termMap.current.delete(tab.id);
      }
      void closeTerminalSession(tab.id);
    });
    markAllTerminalsClosed(cwd, true);
    setTabs([]);
    setActivatedTabIds({});
    setActiveTabIdState('');
    saveActiveTab('', cwd);
    saveSessions([], cwd);
    try {
      if (typeof BroadcastChannel !== 'undefined') {
        const bc = new BroadcastChannel('jeikcode:terminal:sync');
        bc.postMessage({ type: 'sync', cwd });
        bc.close();
      }
    } catch {}
    showToast(t('terminal.allClosed') || '已关闭所有终端标签并终止任务', 'info');
  };

  return (
    <div
      class="terminal-panel-root"
      ref={panelRootRef}
      onDragOver={(e) => {
        e.preventDefault();
        if (e.dataTransfer) {
          e.dataTransfer.dropEffect = 'copy';
        }
      }}
      onDrop={(e) => {
        e.preventDefault();
        try {
          const raw = e.dataTransfer?.getData('application/jeikcode-tab');
          const data = raw ? JSON.parse(raw) : (window as any).__jeikcode_dragged_tab;
          const targetPath = data?.filePath || e.dataTransfer?.getData('text/plain');
          if (targetPath && typeof targetPath === 'string') {
            const formatted = targetPath.includes(' ') ? `"${targetPath}"` : targetPath;
            const activeRecord = termMap.current.get(activeTabId);
            if (activeRecord?.ws && activeRecord.ws.readyState === WebSocket.OPEN) {
              activeRecord.ws.send(formatted);
            } else if (scratchpadOpen) {
              setScratchpadText((prev) => (prev ? `${prev} ${formatted}` : formatted));
            }
          }
        } catch {}
      }}
    >
      {/* 顶部多终端标签栏 */}
      <div class="terminal-tabs-bar">
        <div
          class="terminal-tabs-scroll"
          onWheel={(e) => {
            if (e.deltaY !== 0) {
              e.currentTarget.scrollLeft += e.deltaY;
            }
          }}
        >
          {tabs.map((tab) => {
            const isActive = tab.id === activeTabId;
            return (
              <div
                key={tab.id}
                class={'terminal-tab-item' + (isActive ? ' active' : '')}
                onClick={() => {
                  focusOnNextLayoutRef.current = true;
                  setActiveTabId(tab.id);
                }}
                onDblClick={(e) => {
                  e.stopPropagation();
                  closeTab(tab.id, e as unknown as MouseEvent);
                }}
                title={tab.name + ' (双击关闭标签)'}
              >
                <span class="terminal-tab-icon" aria-hidden="true">›</span>
                <span class="terminal-tab-name">{tab.name}</span>
                <button
                  type="button"
                  class="terminal-tab-close"
                  onClick={(e) => closeTab(tab.id, e as unknown as MouseEvent)}
                  title="Close terminal"
                >
                  ×
                </button>
              </div>
            );
          })}
        </div>

        <div class="terminal-bar-actions">
          {/* +号默认一键创建主流终端，独立▾下拉三角展开细分Shell选择 */}
          <div class="terminal-create-group" ref={shellDropdownRef}>
            <button
              type="button"
              class="terminal-create-btn"
              onClick={() => void createNewTab(preferredShell)}
              title={`${t('terminal.newPowerShell')} (${preferredShell})`}
            >
              +
            </button>
            <button
              type="button"
              class="terminal-create-chevron"
              onClick={() => setShellDropdownOpen((o) => !o)}
              title="Select Shell Type"
            >
              ▾
            </button>
            {shellDropdownOpen && (
              <div class="terminal-shell-menu" role="menu">
                {currentPlatformShells.map((sh) => (
                  <button
                    key={sh.id}
                    type="button"
                    class={'terminal-shell-menu-item' + (preferredShell === sh.id ? ' active' : '')}
                    onClick={() => selectAndCreateShell(sh.id)}
                  >
                    <span>{`${sh.icon} ${sh.name}`}</span>
                    {preferredShell === sh.id && <span class="shell-active-check">✓</span>}
                  </button>
                ))}
                <div style={{ height: '1px', background: 'rgba(255, 255, 255, 0.1)', margin: '4px 0' }} />
                <button
                  type="button"
                  class="terminal-shell-menu-item terminal-close-all-danger"
                  style={{ color: '#ef4444', display: 'flex', alignItems: 'center', gap: '6px' }}
                  onClick={() => {
                    setShellDropdownOpen(false);
                    closeAllTabs();
                  }}
                  title={t('terminal.closeAll') || '关闭所有标签 (终止全部任务)'}
                >
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="#ef4444" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <polyline points="3 6 5 6 21 6" />
                    <path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
                    <line x1="10" y1="11" x2="10" y2="17" />
                    <line x1="14" y1="11" x2="14" y2="17" />
                  </svg>
                  <span>{t('terminal.closeAll') || '关闭所有终端 (终止全部任务)'}</span>
                </button>
              </div>
            )}
          </div>

          <button
            type="button"
            class={'terminal-action-btn' + (scratchpadOpen ? ' active' : '')}
            onClick={toggleScratchpad}
            title={t('terminal.scratchpad')}
          >
            ✎
          </button>
        </div>
      </div>

      {/* 原生代输命令编辑框 (FinalShell / Xshell 风格，支持大块长命令与多行编辑粘贴) */}
      {scratchpadOpen && (
        <div class="terminal-scratchpad-box">
          <div class="scratchpad-header">
            <span>{t('terminal.scratchpadTitle')}</span>
            <button
              type="button"
              class="scratchpad-send-btn"
              onClick={() => {
                void executeCommand(scratchpadText);
                setScratchpadText('');
              }}
            >
              {t('terminal.send')}
            </button>
          </div>
          <textarea
            class="scratchpad-textarea"
            placeholder={t('terminal.scratchpadPlaceholder')}
            value={scratchpadText}
            onInput={(e) => setScratchpadText((e.target as HTMLTextAreaElement).value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                void executeCommand(scratchpadText);
                setScratchpadText('');
              }
            }}
            rows={3}
          />
        </div>
      )}

      {/* 现代 xterm 真实终端视口区：仅激活过的标签页实例化 xterm 与建立 WebSocket */}
      <div class="terminal-xterm-stage">
        {tabs.length === 0 ? (
          <div class="git-empty-state" style={{ height: '100%', display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center', gap: '12px' }}>
            <button
              type="button"
              class="btn btn-primary"
              onClick={() => void createNewTab(preferredShell)}
            >
              + {t('terminal.newPowerShell')}
            </button>
          </div>
        ) : (
          tabs.map((tab) => {
            const isMounted = tab.id === activeTabId || Boolean(activatedTabIds[tab.id]);
            if (!isMounted) return null;
            return (
              <div
                key={tab.id}
                ref={(el) => bindTerminalContainer(tab, el)}
                class={'terminal-xterm-viewport' + (tab.id === activeTabId ? ' active' : '')}
              />
            );
          })
        )}
      </div>
    </div>
  );
}
