import { useState, useEffect, useLayoutEffect, useRef, useMemo } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import {
  getBootstrap,
  getDesktopSettings,
  getModels,
  ModelInfo,
  peekBootstrapCache,
  postDesktopSettings,
  postLiveReasoningEffort,
  probeUpstreamModel,
  type DesktopSettings,
  type SessionRequestParams,
  type SessionRequestParamsPatch,
} from '../api';
import { useT } from '../settings';
import { MsgKey } from '../i18n';
import { modelAliasLabel, modelSelectionLabel } from '../lib/modelLabel';
import { resolveModelSelection } from '../lib/modelSelection';
import { sortModelsForDisplay, sortProviderGroups } from '../lib/modelSort';
import { sortReasoningLevels, STANDARD_REASONING_LEVELS } from '../lib/reasoningLevels';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { getPageZoom } from '../lib/pageZoom';
import { showToast } from './Toast';
import { ContextWindowControl } from './ContextWindowControl';
import { ReasoningHistoryControl } from './ReasoningHistoryControl';

let lastKnownModels: ModelInfo[] = [];

function initialModelCatalog(): ModelInfo[] {
  if (lastKnownModels.length > 0) return lastKnownModels;
  const bootModels = peekBootstrapCache()?.models;
  if (Array.isArray(bootModels) && bootModels.length > 0) {
    lastKnownModels = bootModels;
    return bootModels;
  }
  return [];
}

function areModelsEqual(a: ModelInfo[], b: ModelInfo[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const ma = a[i];
    const mb = b[i];
    if (
      ma.provider !== mb.provider ||
      ma.display_name !== mb.display_name ||
      ma.model !== mb.model ||
      ma.account !== mb.account ||
      ma.is_default !== mb.is_default ||
      ma.effort_applicable !== mb.effort_applicable ||
      ma.reasoning_effort !== mb.reasoning_effort ||
      ma.thinking_budget !== mb.thinking_budget ||
      ma.reasoning_model !== mb.reasoning_model ||
      ma.reasoning_history !== mb.reasoning_history ||
      ma.last_used_at !== mb.last_used_at ||
      ma.created_at !== mb.created_at ||
      ma.use_count !== mb.use_count ||
      JSON.stringify(ma.reasoning_levels) !== JSON.stringify(mb.reasoning_levels)
    ) {
      return false;
    }
  }
  return true;
}

/** 提取模型归属的提供商分组名（优先 account，其次 prefix 或 provider_type）。 */
export function getProviderGroup(m: ModelInfo): string {
  if (m.account && m.account.trim()) return m.account.trim();
  if (m.provider.includes('/')) {
    const parts = m.provider.split('/');
    if (parts[0] && parts[0].trim()) return parts[0].trim();
  }
  if (m.provider_type && m.provider_type.trim()) return m.provider_type.trim();
  return 'default';
}

/** 搜索关键词高亮组件。 */
function HighlightText({ text, query }: { text: string; query: string }) {
  if (!query || !query.trim()) return <span>{text}</span>;
  const q = query.trim().toLowerCase();
  const lower = text.toLowerCase();
  const idx = lower.indexOf(q);
  if (idx === -1) return <span>{text}</span>;
  const before = text.slice(0, idx);
  const match = text.slice(idx, idx + q.length);
  const after = text.slice(idx + q.length);
  return (
    <span>
      {before}
      <mark class="search-kw-highlight">{match}</mark>
      <HighlightText text={after} query={query} />
    </span>
  );
}

/** 各思考等级的默认预算数值（单位 Tokens）。 */
const DEFAULT_EFFORT_BUDGETS: Record<string, number> = {
  minimal: 1024,
  low: 2048,
  medium: 8192,
  high: 16384,
  xhigh: 32768,
  max: 65536,
};

function useNarrowScreen() {
  const [narrow, setNarrow] = useState(
    () => typeof window !== 'undefined' && window.matchMedia('(max-width: 768px)').matches,
  );
  useEffect(() => {
    const mq = window.matchMedia('(max-width: 768px)');
    const apply = () => setNarrow(mq.matches);
    apply();
    mq.addEventListener('change', apply);
    return () => mq.removeEventListener('change', apply);
  }, []);
  return narrow;
}

export function ModelSelector({
  value,
  onChange,
  onDefaultChange,
  sessionId,
  sessionEffort,
  sessionBudget,
  localDraftEffort = false,
  onEffortChange,
  sessionRequestParams,
  onSessionRequestParamsChange,
  direction = 'down',
  variant = 'dialog',
  openSignal,
  onCloseReturnFocus,
  onOpenModelConfig,
}: {
  value: string | null;
  onChange: (p: string) => void;
  onDefaultChange?: (p: string) => void;
  sessionId?: string | null;
  /** This session's own reasoning effort; `undefined` inherits the provider default. */
  sessionEffort?: string | null;
  /** This session's own thinking budget; `undefined` inherits the provider default. */
  sessionBudget?: number | null;
  /** 落地页草稿会话尚无 session id：仅本地暂存强度/预算，随首条消息提交并写入新会话 meta，不修改 provider 全局默认。 */
  localDraftEffort?: boolean;
  /** Mirror a local effort choice into the per-session cache (survives view switches). */
  onEffortChange?: (effort: string | null, budget: number | null) => void;
  /** Complete effective request params for this session, keyed by provider selection. */
  sessionRequestParams?: Record<string, SessionRequestParams>;
  /** Persist one session-local request parameter without changing model config. */
  onSessionRequestParamsChange?: (
    provider: string,
    patch: SessionRequestParamsPatch,
  ) => Promise<boolean>;
  direction?: 'up' | 'down';
  /** `composer` 在桌面端贴近输入框向上展开轻量浮层、关闭后交还焦点；`dialog` 维持旧弹窗行为。 */
  variant?: 'dialog' | 'composer';
  /** 递增信号：用于 `/model` 等外部命令直接打开模型选择器。 */
  openSignal?: number;
  /** 关闭浮层后的焦点恢复回调（仅输入框内联模式在交互关闭时触发）。 */
  onCloseReturnFocus?: () => void;
  onOpenModelConfig?: () => void;
}) {
  const t = useT();
  const narrow = useNarrowScreen();
  const isComposer = variant === 'composer';
  const [models, setModels] = useState<ModelInfo[]>(() => initialModelCatalog());
  const [modelsLoaded, setModelsLoaded] = useState(() => initialModelCatalog().length > 0);
  const [open, setOpen] = useState(false);
  const [effortOpen, setEffortOpen] = useState(false);

  // 搜索关键字与键盘导航索引
  const [searchQuery, setSearchQuery] = useState('');
  const [kbIndex, setKbIndex] = useState(0);
  // 当前悬停/选中的提供商
  const [hoveredProvider, setHoveredProvider] = useState<string | null>(null);

  // 本地暂存的 effort 与 budget override
  const [effortOverride, setEffortOverride] = useState<string | null | undefined>(undefined);
  const [budgetOverride, setBudgetOverride] = useState<number | null | undefined>(undefined);

  // 思考强度每一项是否展开了“自定义预算”输入框
  const [budgetChecked, setBudgetChecked] = useState<Record<string, boolean>>({});
  // 思考强度每一项输入的自定义预算数值
  const [budgetInputs, setBudgetInputs] = useState<Record<string, number>>({});
  // 防止切换勾选触发 number 输入框失焦提交竞态，并按序号忽略过期请求回滚
  const suppressBudgetBlurRef = useRef(false);
  const effortRequestSeqRef = useRef(0);
  const [pendingRequestParams, setPendingRequestParams] = useState<Set<string>>(new Set());
  const [contextEditorProvider, setContextEditorProvider] = useState<string | null>(null);

  // 单模型与批量并发探活状态及结果缓存
  const [probingProviders, setProbingProviders] = useState<Set<string>>(new Set());
  const [probingModels, setProbingModels] = useState<Set<string>>(new Set());
  const probingCountsRef = useRef<Map<string, number>>(new Map());
  const [probeResults, setProbeResults] = useState<
    Map<string, { ok: boolean; latencyMs: number; error?: string }>
  >(new Map());
  // 允许运行中切换模型（与系统设置共享并全局持久化/广播）
  const [runtimeModelSwitch, setRuntimeModelSwitch] = useState(false);
  const [showProviderInModelLabel, setShowProviderInModelLabel] = useState(false);
  const [savingRuntimeSwitch, setSavingRuntimeSwitch] = useState(false);

  // 执行单个模型探活，供单行点击测活与提供商一键批量测试共用，并用计数避免并发释放状态冲突
  const probeModel = async (m: ModelInfo) => {
    const key = m.provider;
    probingCountsRef.current.set(key, (probingCountsRef.current.get(key) ?? 0) + 1);
    setProbingModels((prev) => new Set(prev).add(key));
    try {
      const res = await probeUpstreamModel({
        account: m.account,
        provider_name: m.provider,
        model: m.model,
      });
      setProbeResults((prev) => {
        const next = new Map(prev);
        next.set(key, { ok: res.ok, latencyMs: res.latency_ms, error: res.error });
        return next;
      });
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      setProbeResults((prev) => {
        const next = new Map(prev);
        next.set(key, { ok: false, latencyMs: 0, error: msg });
        return next;
      });
    } finally {
      const remaining = (probingCountsRef.current.get(key) ?? 1) - 1;
      if (remaining <= 0) {
        probingCountsRef.current.delete(key);
        setProbingModels((prev) => {
          const next = new Set(prev);
          next.delete(key);
          return next;
        });
      } else {
        probingCountsRef.current.set(key, remaining);
      }
    }
  };

  const runSingleProbe = async (m: ModelInfo) => {
    if (probingModels.has(m.provider)) return;
    await probeModel(m);
  };

  const runBatchProbe = async (providerGroup: string, targetModels: ModelInfo[]) => {
    if (probingProviders.has(providerGroup) || targetModels.length === 0) return;
    setProbingProviders((prev) => new Set(prev).add(providerGroup));

    // 并发工作池（最大 5 个并发请求异步多线程测试）
    const concurrency = 5;
    const queue = [...targetModels];
    const workers = Array.from({ length: Math.min(concurrency, queue.length) }, async () => {
      while (queue.length > 0) {
        const m = queue.shift();
        if (!m) break;
        await probeModel(m);
      }
    });

    await Promise.allSettled(workers);
    setProbingProviders((prev) => {
      const next = new Set(prev);
      next.delete(providerGroup);
      return next;
    });
  };

  const ref = useRef<HTMLDivElement>(null);
  const effortRef = useRef<HTMLDivElement>(null);
  const modelsListRef = useRef<HTMLDivElement>(null);

  const closeModelPicker = (restoreFocus = false) => {
    setOpen(false);
    if (restoreFocus && isComposer) onCloseReturnFocus?.();
  };
  const closeEffortPicker = (restoreFocus = false) => {
    setEffortOpen(false);
    if (restoreFocus && isComposer) onCloseReturnFocus?.();
  };

  // 遮罩空白处点击关闭：仅在「按下」与「松开」都落在遮罩本身时生效，避免拖拽划词误关。
  // stopPropagation 保留原行为：点击弹窗内部时不惊扰其它 document 级 mousedown 监听。
  const effortBackdropDismiss = useBackdropDismiss(() => closeEffortPicker(true), { stopPropagation: true });
  const modalBackdropDismiss = useBackdropDismiss(() => closeModelPicker(true), { stopPropagation: true });

  const prevOpenSignalRef = useRef(openSignal ?? 0);
  useEffect(() => {
    const next = openSignal ?? 0;
    if (next > prevOpenSignalRef.current) {
      prevOpenSignalRef.current = next;
      setEffortOpen(false);
      setOpen(true);
    }
  }, [openSignal]);

  const [modelPopoverPos, setModelPopoverPos] = useState<{
    left: string;
    bottom: string;
    width: string;
    maxHeight: string;
  } | null>(null);
  const [effortPopoverPos, setEffortPopoverPos] = useState<{
    left: string;
    bottom: string;
    maxWidth: string;
    maxHeight: string;
  } | null>(null);

  useLayoutEffect(() => {
    if (!isComposer || narrow || !open) {
      setModelPopoverPos(null);
      return;
    }
    const updatePos = () => {
      const el = ref.current;
      if (!el) return;
      // :root CSS zoom 下 getBoundingClientRect / visualViewport 为缩放后的视觉坐标，
      // fixed popover 的 left/bottom/宽高需按缩放比例归一化，避免整体偏移。
      const zoom = getPageZoom() || 1.0;
      const vv = window.visualViewport;
      const vpLeft = (vv?.offsetLeft ?? 0) / zoom;
      const vpTop = (vv?.offsetTop ?? 0) / zoom;
      const vw = (vv?.width ?? window.innerWidth) / zoom;
      const layoutVh = window.innerHeight / zoom;
      const rect = el.getBoundingClientRect();
      const margin = 10;
      const width = Math.min(500, vw - margin * 2);
      const left = Math.max(vpLeft + margin, Math.min(rect.left / zoom, vpLeft + vw - margin - width));
      const spaceAbove = Math.max(200, rect.top / zoom - vpTop - margin - 8);
      const maxHeight = Math.min(400, spaceAbove);
      const bottom = layoutVh - rect.top / zoom + 8;
      setModelPopoverPos({
        left: `${Math.round(left)}px`,
        bottom: `${Math.round(bottom)}px`,
        width: `${Math.round(width)}px`,
        maxHeight: `${Math.round(maxHeight)}px`,
      });
    };
    updatePos();
    const vv = window.visualViewport;
    const ro = typeof ResizeObserver !== 'undefined' && ref.current ? new ResizeObserver(updatePos) : null;
    if (ro && ref.current) ro.observe(ref.current);
    window.addEventListener('resize', updatePos);
    window.addEventListener('scroll', updatePos, true);
    window.addEventListener('jeikcode:zoom_change', updatePos);
    vv?.addEventListener('resize', updatePos);
    vv?.addEventListener('scroll', updatePos);
    return () => {
      ro?.disconnect();
      window.removeEventListener('resize', updatePos);
      window.removeEventListener('scroll', updatePos, true);
      window.removeEventListener('jeikcode:zoom_change', updatePos);
      vv?.removeEventListener('resize', updatePos);
      vv?.removeEventListener('scroll', updatePos);
    };
  }, [isComposer, narrow, open]);

  useLayoutEffect(() => {
    if (!isComposer || narrow || !effortOpen) {
      setEffortPopoverPos(null);
      return;
    }
    const updatePos = () => {
      const el = effortRef.current;
      if (!el) return;
      const zoom = getPageZoom() || 1.0;
      const vv = window.visualViewport;
      const vpLeft = (vv?.offsetLeft ?? 0) / zoom;
      const vpTop = (vv?.offsetTop ?? 0) / zoom;
      const vw = (vv?.width ?? window.innerWidth) / zoom;
      const layoutVh = window.innerHeight / zoom;
      const rect = el.getBoundingClientRect();
      const margin = 10;
      const maxWidth = Math.min(360, vw - margin * 2);
      const anchorWidth = Math.min(300, maxWidth);
      const left = Math.max(vpLeft + margin, Math.min(rect.left / zoom, vpLeft + vw - margin - anchorWidth));
      const spaceAbove = Math.max(180, rect.top / zoom - vpTop - margin - 8);
      const maxHeight = Math.min(420, spaceAbove);
      const bottom = layoutVh - rect.top / zoom + 8;
      setEffortPopoverPos({
        left: `${Math.round(left)}px`,
        bottom: `${Math.round(bottom)}px`,
        maxWidth: `${Math.round(maxWidth)}px`,
        maxHeight: `${Math.round(maxHeight)}px`,
      });
    };
    updatePos();
    const vv = window.visualViewport;
    const ro = typeof ResizeObserver !== 'undefined' && effortRef.current ? new ResizeObserver(updatePos) : null;
    if (ro && effortRef.current) ro.observe(effortRef.current);
    window.addEventListener('resize', updatePos);
    window.addEventListener('scroll', updatePos, true);
    window.addEventListener('jeikcode:zoom_change', updatePos);
    vv?.addEventListener('resize', updatePos);
    vv?.addEventListener('scroll', updatePos);
    return () => {
      ro?.disconnect();
      window.removeEventListener('resize', updatePos);
      window.removeEventListener('scroll', updatePos, true);
      window.removeEventListener('jeikcode:zoom_change', updatePos);
      vv?.removeEventListener('resize', updatePos);
      vv?.removeEventListener('scroll', updatePos);
    };
  }, [isComposer, narrow, effortOpen]);

  const modelsRef = useRef(models);
  modelsRef.current = models;
  const openRef = useRef(open);
  openRef.current = open;
  const effortOpenRef = useRef(effortOpen);
  effortOpenRef.current = effortOpen;

  useEffect(() => {
    if (!open && !effortOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (open) closeModelPicker(true);
      if (effortOpen) closeEffortPicker(true);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, effortOpen]);

  const [refreshing, setRefreshing] = useState(false);
  const handleManualRefresh = () => {
    setRefreshing(true);
    getModels()
      .then((next) => {
        setModelsLoaded(true);
        lastKnownModels = next;
        setModels(next);
        const defaultModel = next.find((model) => model.is_default) ?? next[0];
        if (defaultModel) onDefaultChange?.(defaultModel.provider);
      })
      .catch(() => {})
      .finally(() => {
        setTimeout(() => setRefreshing(false), 400);
      });
  };

  const onDefaultChangeRef = useRef(onDefaultChange);
  onDefaultChangeRef.current = onDefaultChange;

  useEffect(() => {
    let active = true;
    const applyModels = (next: ModelInfo[]) => {
      if (!active) return;
      setModelsLoaded(true);
      lastKnownModels = next;
      if (!areModelsEqual(modelsRef.current, next)) {
        setModels(next);
        const defaultModel = next.find((model) => model.is_default) ?? next[0];
        if (defaultModel) onDefaultChangeRef.current?.(defaultModel.provider);
      }
    };
    const fetchLatest = () => {
      getModels().then(applyModels).catch(() => {});
    };

    if (modelsRef.current.length > 0) {
      // Switching back to an already-loaded selector (e.g. chat-landing remount)
      // renders immediately from cache and refreshes cheaply via `/models` instead
      // of waiting on the full catalog scan in `/api/bootstrap`.
      fetchLatest();
    } else {
      // 冷启动优先复用共享的 `/api/bootstrap`，避免额外并发 `/models`
      getBootstrap()
        .then((boot) => {
          if (!active) return;
          if (Array.isArray(boot.models) && boot.models.length > 0) {
            applyModels(boot.models);
          } else {
            fetchLatest();
          }
        })
        .catch(() => fetchLatest());
    }

    // 联动：当 jeikcode_config (reload) 或外部触发重载时静默刷新一次，彻底杜绝无脑 2s 轮询！
    const onReload = () => fetchLatest();
    window.addEventListener('jeikcode:config-reloaded', onReload);
    window.addEventListener('jeikcode:reload-models', onReload);

    return () => {
      active = false;
      window.removeEventListener('jeikcode:config-reloaded', onReload);
      window.removeEventListener('jeikcode:reload-models', onReload);
    };
  }, []);

  // 当弹窗展开时，按需静默同步一次模型列表与运行时切换开关
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    getModels()
      .then((next) => {
        if (cancelled) return;
        setModelsLoaded(true);
        lastKnownModels = next;
        if (!areModelsEqual(modelsRef.current, next)) {
          setModels(next);
        }
      })
      .catch(() => {});
    getDesktopSettings()
      .then((settings) => {
        if (!cancelled && typeof settings.runtime_model_switch === 'boolean') {
          setRuntimeModelSwitch(settings.runtime_model_switch);
        }
        if (!cancelled && typeof settings.show_provider_in_model_label === 'boolean') {
          setShowProviderInModelLabel(settings.show_provider_in_model_label);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [open]);

  // 与全局系统设置双向联动（本标签页或跨标签页变更立即对齐）
  useEffect(() => {
    if (typeof window === 'undefined') return;
    let active = true;
    getDesktopSettings()
      .then((settings) => {
        if (active && typeof settings.runtime_model_switch === 'boolean') {
          setRuntimeModelSwitch(settings.runtime_model_switch);
        }
        if (active && typeof settings.show_provider_in_model_label === 'boolean') {
          setShowProviderInModelLabel(settings.show_provider_in_model_label);
        }
      })
      .catch(() => {});
    const onDesktopSettingsChanged = (event: Event) => {
      const settings = (event as CustomEvent<{ settings?: Partial<DesktopSettings> }>).detail?.settings;
      if (typeof settings?.runtime_model_switch === 'boolean') {
        setRuntimeModelSwitch(settings.runtime_model_switch);
      }
      if (typeof settings?.show_provider_in_model_label === 'boolean') {
        setShowProviderInModelLabel(settings.show_provider_in_model_label);
      }
    };
    window.addEventListener('jeikcode:desktop_settings_changed', onDesktopSettingsChanged);
    return () => {
      active = false;
      window.removeEventListener('jeikcode:desktop_settings_changed', onDesktopSettingsChanged);
    };
  }, []);

  const handleToggleRuntimeModelSwitch = async (next: boolean) => {
    if (savingRuntimeSwitch) return;
    const previous = runtimeModelSwitch;
    setRuntimeModelSwitch(next);
    setSavingRuntimeSwitch(true);
    try {
      const saved = await postDesktopSettings({ runtime_model_switch: next });
      if (typeof window !== 'undefined') {
        window.dispatchEvent(
          new CustomEvent('jeikcode:desktop_settings_changed', {
            detail: { settings: saved ?? { runtime_model_switch: next } },
          }),
        );
      }
    } catch {
      setRuntimeModelSwitch(previous);
      showToast(t('gitWebhook.saveFailed'), 'error');
    } finally {
      setSavingRuntimeSwitch(false);
    }
  };

  // 桌面端对话框模式下的思考强度仍是触发器下的下拉；输入区及窄屏改为 portal 浮层/底栏，由遮罩关闭。
  useEffect(() => {
    if (!effortOpen || narrow || isComposer) return;
    const h = (e: MouseEvent) => {
      if (effortRef.current && !effortRef.current.contains(e.target as Node)) {
        setEffortOpen(false);
      }
    };
    document.addEventListener('mousedown', h);
    return () => document.removeEventListener('mousedown', h);
  }, [effortOpen, narrow, isComposer]);

  const selection = resolveModelSelection(models, value, modelsLoaded);
  const current =
    selection.status === 'matched' || selection.status === 'default'
      ? selection.model
      : undefined;
  const missingModelName = selection.status === 'missing' ? selection.requested : null;
  const loadingModelName = selection.status === 'loading' ? selection.requested : null;

  useEffect(() => {
    setEffortOverride(undefined);
    setBudgetOverride(undefined);
    // 初始化当前会话/模型的 budget 状态：会话自带预算优先，否则继承 provider 默认。
    const effectiveBudget = sessionBudget !== undefined ? sessionBudget : current?.thinking_budget;
    if (effectiveBudget && effectiveBudget > 0) {
      const eff =
        (sessionEffort !== undefined ? sessionEffort : current?.reasoning_effort)?.toLowerCase() ||
        'medium';
      setBudgetChecked({ [eff]: true });
      setBudgetInputs({ [eff]: effectiveBudget });
    } else {
      setBudgetChecked({});
      setBudgetInputs({});
    }
  }, [
    current?.provider,
    current?.thinking_budget,
    current?.reasoning_effort,
    sessionEffort,
    sessionBudget,
  ]);

  const effort =
    effortOverride !== undefined
      ? effortOverride
      : (sessionEffort !== undefined
        ? sessionEffort
        : (current?.reasoning_effort ?? null));

  const activeBudget =
    budgetOverride !== undefined
      ? budgetOverride
      : (sessionBudget !== undefined
        ? sessionBudget
        : (current?.thinking_budget ?? null));

  const currentRequest = current ? sessionRequestParams?.[current.provider] : undefined;
  const currentHistory = currentRequest?.reasoning_history
    ?? current?.reasoning_history
    ?? 'exclude';
  const requestParamsBusy = Boolean(current && pendingRequestParams.has(current.provider));

  const saveSessionRequestParams = async (
    provider: string,
    patch: SessionRequestParamsPatch,
  ) => {
    if (!onSessionRequestParamsChange) return false;
    setPendingRequestParams((prev) => new Set(prev).add(provider));
    try {
      return await onSessionRequestParamsChange(provider, patch);
    } finally {
      setPendingRequestParams((prev) => {
        const next = new Set(prev);
        next.delete(provider);
        return next;
      });
    }
  };

  const handleHistoryChange = (history: 'include' | 'exclude') => {
    if (!current || requestParamsBusy) return;
    void saveSessionRequestParams(current.provider, { reasoning_history: history });
  };

  const activeSelectionKey =
    selection.status === 'matched'
      ? selection.model.provider
      : selection.status === 'default'
      ? current?.provider ?? null
      : null;

  // 提供商与模型按“当前选中模型所属提供商优先 → 最近活跃 → 最近添加 → 名称字典序”排序
  const providerGroups = useMemo(() => {
    const map = new Map<string, ModelInfo[]>();
    for (const m of models) {
      const p = getProviderGroup(m);
      const list = map.get(p) ?? [];
      list.push(m);
      map.set(p, list);
    }
    const grouped = sortProviderGroups(
      Array.from(map.entries()).map(([id, list]) => ({
        account: { id },
        models: sortModelsForDisplay(list, (m) => m.provider, modelAliasLabel, activeSelectionKey),
      })),
      (m) => m.provider,
      activeSelectionKey,
    );
    const ordered = new Map<string, ModelInfo[]>();
    for (const g of grouped) {
      ordered.set(g.account.id, g.models);
    }
    return ordered;
  }, [models, activeSelectionKey]);

  // 根据搜索词筛选提供商和模型
  const filteredGroups = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) {
      return providerGroups;
    }
    const result = new Map<string, ModelInfo[]>();
    for (const [provider, list] of providerGroups.entries()) {
      const providerMatches = provider.toLowerCase().includes(q);
      const matchedModels = list.filter((m) => {
        const alias = modelAliasLabel(m).toLowerCase();
        const selectionId = m.provider.toLowerCase();
        const wire = m.model.toLowerCase();
        return alias.includes(q) || selectionId.includes(q) || wire.includes(q);
      });
      if (providerMatches || matchedModels.length > 0) {
        // 如果提供商名字匹配，保留其所有模型（匹配的排前面），否则仅保留匹配的模型
        if (providerMatches) {
          result.set(provider, list);
        } else {
          result.set(provider, matchedModels);
        }
      }
    }
    return result;
  }, [providerGroups, searchQuery]);

  const ALL_PROVIDERS_TAB = '__all__';

  // 打开面板时，确定初始高亮/选中的提供商：窄屏默认展示全部分组，桌面端高亮当前选中提供商
  useEffect(() => {
    if (!open) return;
    if (narrow) {
      setHoveredProvider(ALL_PROVIDERS_TAB);
      return;
    }
    const currentProviderGroup = current ? getProviderGroup(current) : null;
    if (currentProviderGroup && filteredGroups.has(currentProviderGroup)) {
      setHoveredProvider(currentProviderGroup);
    } else {
      const first = filteredGroups.keys().next().value;
      setHoveredProvider(first ?? null);
    }
  }, [open, narrow]);

  // 搜索变化时若桌面端当前高亮分组不在筛选结果里，回退到首个匹配分组
  useEffect(() => {
    if (!open || narrow) return;
    if (hoveredProvider && filteredGroups.has(hoveredProvider)) return;
    const first = filteredGroups.keys().next().value;
    setHoveredProvider(first ?? null);
  }, [open, narrow, hoveredProvider, filteredGroups]);

  // 保证 hoveredProvider 有效；窄屏允许处于 `__all__` 统一浏览视图
  const showAllMobileGroups =
    narrow && (!hoveredProvider || hoveredProvider === ALL_PROVIDERS_TAB || !filteredGroups.has(hoveredProvider));

  const activeProvider = useMemo(() => {
    if (showAllMobileGroups) return null;
    if (hoveredProvider && filteredGroups.has(hoveredProvider)) {
      return hoveredProvider;
    }
    return filteredGroups.keys().next().value ?? null;
  }, [hoveredProvider, filteredGroups, showAllMobileGroups]);

  const activeModels = activeProvider ? filteredGroups.get(activeProvider) ?? [] : [];
  const totalFilteredCount = useMemo(() => {
    let count = 0;
    for (const list of filteredGroups.values()) count += list.length;
    return count;
  }, [filteredGroups]);

  // 打开面板或筛选词变化时同步键盘焦点索引到当前选中项（或第一项）
  useEffect(() => {
    if (!open || !isComposer || narrow) return;
    const selectedIdx = activeModels.findIndex(
      (m) => m.provider === (selection.status === 'matched' ? selection.model.provider : current?.provider),
    );
    setKbIndex(selectedIdx >= 0 ? selectedIdx : 0);
  }, [open, activeProvider, searchQuery, isComposer, narrow]);

  useEffect(() => {
    if (!open || !isComposer || narrow) return;
    const listEl = modelsListRef.current;
    if (!listEl) return;
    const focused = listEl.querySelector<HTMLElement>('.model-cascade-item.kb-focused');
    focused?.scrollIntoView({ block: 'nearest' });
  }, [kbIndex, open, isComposer, narrow]);

  // 优先使用模型配置中持久化的推荐档位；无持久化档位时回退到全量标准阶梯。
  const currentLevels = useMemo(() => {
    const configured = current?.reasoning_levels;
    if (Array.isArray(configured) && configured.length > 0) {
      const seen = new Set<string>();
      const levels: string[] = [];
      for (const lvl of configured) {
        const normalized = lvl?.trim().toLowerCase();
        if (normalized && !seen.has(normalized)) {
          seen.add(normalized);
          levels.push(normalized);
        }
      }
      if (levels.length > 0) return sortReasoningLevels(levels);
    }
    return STANDARD_REASONING_LEVELS;
  }, [current?.reasoning_levels]);

  const effortOptions = useMemo(() => {
    return [
      { val: null, label: t('effort.default'), hasBudget: false },
      ...currentLevels.map((lvl) => {
        const lower = lvl.toLowerCase();
        const hasBudget = lower !== 'off' && lower !== 'none';
        const key = `effort.${lower}` as MsgKey;
        let label = lvl;
        try {
          const translated = t(key);
          if (translated && translated !== key) {
            label = translated;
          }
        } catch {
          label = lvl;
        }
        return {
          val: lower,
          label,
          hasBudget,
          defaultBudget: DEFAULT_EFFORT_BUDGETS[lower] ?? 2048,
        };
      }),
    ];
  }, [currentLevels, t]);

  const effortLabel = (v: string | null): string => {
    if (!v) return t('effort.default');
    const lower = v.toLowerCase();
    const match = effortOptions.find((x) => x.val === lower);
    let name = match ? match.label : v;
    if (activeBudget && activeBudget > 0 && lower !== 'off' && lower !== 'none') {
      const k = activeBudget >= 1024 ? `${Math.round(activeBudget / 1024)}k` : `${activeBudget}`;
      return `${name} · ${k}`;
    }
    return name;
  };

  const handleSelectEffort = (
    lvl: string | null,
    budgetVal?: number | null,
    clearBudget?: boolean,
    keepOpen?: boolean,
  ) => {
    const prevEffort = effort;
    const prevBudget = activeBudget;
    const reqSeq = ++effortRequestSeqRef.current;
    // 「Default」= 清除会话级覆盖、跟随模型默认值：本地也不钉成 null，
    // 让显示回退到模型默认档位（与落地页一致），避免无覆盖会话停在 Default。
    setEffortOverride(lvl === null ? undefined : lvl);
    if (lvl === 'off' || lvl === 'none' || lvl === null || clearBudget) {
      setBudgetOverride(lvl === null ? undefined : null);
    } else if (budgetVal !== undefined) {
      setBudgetOverride(budgetVal);
    }
    if (!keepOpen) closeEffortPicker(true);
    // 先就地回写会话级缓存，切走再切回时不被其他会话的强度覆盖。
    onEffortChange?.(
      lvl,
      lvl === 'off' || lvl === null || clearBudget ? null : (budgetVal ?? activeBudget ?? null),
    );

    if (current && !localDraftEffort) {
      void postLiveReasoningEffort(
        lvl,
        current.provider,
        budgetVal ?? null,
        clearBudget,
        sessionId,
      ).then((res) => {
        if (reqSeq !== effortRequestSeqRef.current) return;
        if (res?.queued) {
          showToast(t('cmd.model.queued'), 'info');
        } else if (res?.deferred) {
          showToast(t('cmd.model.deferred'), 'warning');
        }
      }).catch((err) => {
        if (reqSeq !== effortRequestSeqRef.current) return;
        setEffortOverride(prevEffort);
        setBudgetOverride(prevBudget);
        onEffortChange?.(prevEffort, prevBudget);
        console.error('Failed to update reasoning effort', err);
      });
    }
  };

  // 由 <input type="checkbox"> 的 onChange 唯一触发，避免放在外层 <label> onClick 时因浏览器转发点击而二次反转状态。
  const handleToggleBudgetCheck = (lvl: string, nextChecked: boolean) => {
    suppressBudgetBlurRef.current = false;
    if (nextChecked) {
      // 勾选预算：独占勾选当前等级，并填入计算机二进制默认值，同时支持用户在弹出框中手动输入
      const defaultVal = DEFAULT_EFFORT_BUDGETS[lvl] || 16384;
      const budgetVal = budgetInputs[lvl] || defaultVal;
      setBudgetChecked({ [lvl]: true });
      setBudgetInputs((prev) => ({ ...prev, [lvl]: budgetVal }));
      handleSelectEffort(lvl, budgetVal, false, true);
    } else {
      // 取消勾选预算：清空预算，向后端显式传递 clearThinkingBudget，不填预算字段
      setBudgetChecked({});
      handleSelectEffort(lvl, null, true, true);
    }
  };

  const handleBudgetInputChange = (lvl: string, rawVal: string) => {
    const num = parseInt(rawVal, 10);
    // Anthropic rejects budget_tokens < 1024; keep the picker from persisting
    // a value the provider can only answer with HTTP 400.
    const val = isNaN(num) ? 1024 : Math.max(1024, num);
    setBudgetInputs((prev) => ({ ...prev, [lvl]: val }));
  };

  const handleBudgetInputCommit = (lvl: string, overrideVal?: number) => {
    if (!budgetChecked[lvl]) return;
    const defaultVal = DEFAULT_EFFORT_BUDGETS[lvl] || 16384;
    const budgetVal =
      overrideVal !== undefined
        ? overrideVal
        : (budgetInputs[lvl] !== undefined ? budgetInputs[lvl] : defaultVal);
    if (budgetVal === activeBudget && effort?.toLowerCase() === lvl.toLowerCase()) {
      return;
    }
    handleSelectEffort(lvl, budgetVal, false, true);
  };

  const effortMenuList = (
    <div class="effort-menu-list">
      {effortOptions.map((o) => {
        const isCurrent =
          (!o.val && !effort) ||
          (o.val && effort && o.val.toLowerCase() === effort.toLowerCase());
        const isChecked = Boolean(o.val && budgetChecked[o.val]);
        const currentInputVal =
          o.val && budgetInputs[o.val] !== undefined
            ? budgetInputs[o.val]
            : ('defaultBudget' in o ? o.defaultBudget : undefined);

        return (
          <div
            key={o.val ?? 'default'}
            class={'effort-menu-row' + (isCurrent ? ' active' : '')}
          >
            <button
              type="button"
              class="effort-row-main-btn"
              onClick={() => {
                if (o.val === 'off') {
                  setBudgetChecked({});
                  handleSelectEffort('off', 0, true);
                } else if (o.val === null) {
                  setBudgetChecked({});
                  handleSelectEffort(null, null, true);
                } else if (isChecked) {
                  // 如果已勾选预算，保留当前预算并选择
                  handleSelectEffort(o.val, currentInputVal, false);
                } else {
                  // 如果只选择了思考强度没勾选预算，清空预算，不填预算字段
                  setBudgetChecked({});
                  handleSelectEffort(o.val, null, true);
                }
              }}
            >
              <span class="effort-row-name">{o.label}</span>
              {isCurrent && <span class="effort-check-icon">✓</span>}
            </button>

            {o.hasBudget && o.val && (
              <div class="effort-budget-toggle-wrapper">
                <label
                  class={'effort-budget-checkbox-label' + (isChecked ? ' checked' : '')}
                  title={t('effort.budgetTooltip')}
                  onMouseDown={() => {
                    if (isChecked) {
                      suppressBudgetBlurRef.current = true;
                      setTimeout(() => {
                        suppressBudgetBlurRef.current = false;
                      }, 0);
                    }
                  }}
                  onClick={(e) => e.stopPropagation()}
                >
                  <input
                    type="checkbox"
                    class="effort-budget-checkbox"
                    checked={isChecked}
                    onChange={(e) =>
                      handleToggleBudgetCheck(o.val!, (e.target as HTMLInputElement).checked)
                    }
                  />
                  <span class="effort-budget-tag">{t('effort.budget')}</span>
                </label>

                {isChecked && (
                  <div class="effort-budget-input-popout" onClick={(e) => e.stopPropagation()}>
                    <input
                      type="number"
                      class="effort-budget-input"
                      min="1024"
                      step="1024"
                      value={currentInputVal}
                      onInput={(e) =>
                        handleBudgetInputChange(o.val!, (e.target as HTMLInputElement).value)
                      }
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          e.stopPropagation();
                          const raw = (e.target as HTMLInputElement).value;
                          const num = parseInt(raw, 10);
                          const val = isNaN(num) || num < 0 ? 0 : num;
                          setBudgetInputs((prev) => ({ ...prev, [o.val!]: val }));
                          handleBudgetInputCommit(o.val!, val);
                        }
                      }}
                      onBlur={(e) => {
                        if (suppressBudgetBlurRef.current) {
                          suppressBudgetBlurRef.current = false;
                          return;
                        }
                        const raw = (e.target as HTMLInputElement).value;
                        const num = parseInt(raw, 10);
                        const val = isNaN(num) || num < 0 ? 0 : num;
                        setBudgetInputs((prev) => ({ ...prev, [o.val!]: val }));
                        handleBudgetInputCommit(o.val!, val);
                      }}
                      onClick={(e) => e.stopPropagation()}
                    />
                  </div>
                )}
              </div>
            )}
          </div>
        );
      })}
      {current && onSessionRequestParamsChange && (current.reasoning_model || current.effort_applicable) && (
        <div class="effort-history-section" onClick={(event) => event.stopPropagation()}>
          <div class="effort-history-heading">
            <span>{t('settings.reasoningHistory')}</span>
            <span class="effort-history-scope">{t('settings.sessionScope')}</span>
          </div>
          <ReasoningHistoryControl
            value={currentHistory === 'include' ? 'include' : 'exclude'}
            onChange={handleHistoryChange}
            disabled={requestParamsBusy}
          />
          {currentRequest?.reasoning_history_source === 'session' && (
            <button
              type="button"
              class="effort-history-reset"
              disabled={requestParamsBusy}
              onClick={() => {
                if (!current || requestParamsBusy) return;
                void saveSessionRequestParams(current.provider, { clear_reasoning_history: true });
              }}
            >
              {t('settings.resetDefault')}
            </button>
          )}
        </div>
      )}
    </div>
  );

  const renderBatchProbeBtn = (providerName: string, list: ModelInfo[]) => (
    <button
      type="button"
      class={'model-batch-probe-btn' + (probingProviders.has(providerName) ? ' is-probing' : '')}
      disabled={probingProviders.has(providerName)}
      onClick={(e) => {
        e.stopPropagation();
        void runBatchProbe(providerName, list);
      }}
      title={t('settings.probeAllHint')}
      aria-label={t('settings.probeAll')}
    >
      {probingProviders.has(providerName) ? (
        <>
          <span class="model-probe-spinner" aria-hidden="true" />
          <span>{t('settings.probing')}</span>
        </>
      ) : (
        <span>{t('settings.probeAll')}</span>
      )}
    </button>
  );

  const runtimeSwitchControl = (
    <label
      class={'model-runtime-switch-toggle' + (runtimeModelSwitch ? ' is-active' : '') + (savingRuntimeSwitch ? ' is-saving' : '')}
      title={`${t('settings.runtimeModelSwitchLabel')} — ${t('settings.runtimeModelSwitchHint')}`}
    >
      <input
        type="checkbox"
        class="model-runtime-switch-checkbox"
        aria-label={t('settings.runtimeModelSwitchLabel')}
        checked={runtimeModelSwitch}
        disabled={savingRuntimeSwitch}
        onChange={(e) => {
          void handleToggleRuntimeModelSwitch((e.target as HTMLInputElement).checked);
        }}
      />
      <span class="model-runtime-switch-box" aria-hidden="true">
        {runtimeModelSwitch && (
          <svg width="9" height="9" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round">
            <path d="M3.2 8.4l3.1 3.1 6.5-6.9" />
          </svg>
        )}
      </span>
      <svg class="model-runtime-switch-icon" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2" />
      </svg>
    </label>
  );

  const effortTriggerBlock = current?.effort_applicable && (
    <div
      class={`model-selector effort-selector ${direction === 'down' ? 'model-selector-down' : 'model-selector-up'}`}
      ref={effortRef}
    >
      <button
        class={'model-selector-trigger effort-capsule-trigger' + (effortOpen ? ' is-active' : '')}
        onClick={() => {
          setEffortOpen((o) => !o);
          setOpen(false);
        }}
        type="button"
        title={t('effort.label')}
      >
        <span class="effort-prefix">{t('effort.label')}</span>
        <span class="model-selector-label effort-value-label">{effortLabel(effort)}</span>
        <span class={'model-selector-chevron' + (effortOpen ? ' rotated' : '')}>▾</span>
      </button>

      {effortOpen && !narrow && !isComposer && (
        <div class="model-dropdown effort-dropdown">
          {effortMenuList}
        </div>
      )}
    </div>
  );

  const qualifyModelLabel = isComposer && showProviderInModelLabel;
  const currentModelLabel = current ? modelSelectionLabel(current, qualifyModelLabel) : '';
  const modelTriggerBlock = (
    <div class={`model-selector ${direction === 'down' ? 'model-selector-down' : 'model-selector-up'}`} ref={ref}>
      <button
        class={
          'model-selector-trigger model-capsule-trigger' +
          (open ? ' is-active' : '') +
          (missingModelName ? ' is-missing' : '')
        }
        onClick={() => {
          setOpen((o) => !o);
          setEffortOpen(false);
        }}
        type="button"
        title={
          current
            ? (qualifyModelLabel ? currentModelLabel : `${currentModelLabel} (${getProviderGroup(current)})`)
            : missingModelName
            ? `${missingModelName} — ${t('model.unavailable')}`
            : loadingModelName || t('model.label')
        }
      >
        <span class="model-trigger-icon" aria-hidden="true">
          <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor">
            <path d="M8 1a1 1 0 0 1 1 1v1.07A6.002 6.002 0 0 1 13.93 8H15a1 1 0 1 1 0 2h-1.07A6.002 6.002 0 0 1 9 14.93V16a1 1 0 1 1-2 0v-1.07A6.002 6.002 0 0 1 2.07 10H1a1 1 0 1 1 0-2h1.07A6.002 6.002 0 0 1 7 3.07V2a1 1 0 0 1 1-1zm0 4a4 4 0 1 0 0 8 4 4 0 0 0 0-8z"/>
          </svg>
        </span>
        {current ? (
          <div class="model-capsule-content">
            <span class="model-capsule-name">{currentModelLabel}</span>
            <span class="model-capsule-provider-badge">{getProviderGroup(current)}</span>
          </div>
        ) : missingModelName ? (
          <div class="model-capsule-content">
            <span class="model-capsule-name model-capsule-name-missing">{missingModelName}</span>
            <span class="model-capsule-provider-badge is-missing">{t('model.unavailable')}</span>
          </div>
        ) : loadingModelName ? (
          <div class="model-capsule-content">
            <span class="model-capsule-name">{loadingModelName}</span>
          </div>
        ) : (
          <span class="model-selector-label">{t('model.label')}</span>
        )}
        <span class={'model-selector-chevron' + (open ? ' rotated' : '')}>▾</span>
      </button>
    </div>
  );

  return (
    <div class={'model-controls' + (isComposer ? ' composer-model-controls' : '')}>
      {isComposer ? (
        <>
          {modelTriggerBlock}
          {effortTriggerBlock}
        </>
      ) : (
        <>
          {effortTriggerBlock}
          {modelTriggerBlock}
        </>
      )}

      {/* 桌面端输入区思考强度：无全屏黑幕遮罩与多余标题栏，就近贴在触发器上方展开 */}
      {effortOpen && isComposer && !narrow && typeof document !== 'undefined' && createPortal(
        <div
          class="composer-popover-backdrop"
          {...effortBackdropDismiss}
        >
          <div
            class="composer-popover-card composer-effort-popover"
            style={effortPopoverPos ?? undefined}
            role="dialog"
            aria-label={t('effort.label')}
            onClick={(e) => e.stopPropagation()}
          >
            <div class="composer-effort-popover-body">
              {effortMenuList}
            </div>
          </div>
        </div>,
        document.body,
      )}

      {/* 移动端或二级弹窗思考强度：输入栏场景去掉顶栏标题与关闭条，直接呈现选项列表 */}
      {effortOpen && (narrow || (!isComposer && open)) && typeof document !== 'undefined' && createPortal(
        <div
          class="modal-overlay effort-selector-modal-overlay"
          {...effortBackdropDismiss}
          role="dialog"
          aria-modal="true"
          aria-label={t('effort.label')}
        >
          <div
            class={'modal-card effort-selector-modal-card' + (isComposer ? ' is-composer-effort-sheet' : '')}
            onClick={(e) => e.stopPropagation()}
          >
            {!isComposer && (
              <div class="modal-header">
                <h3>{t('effort.label')}</h3>
                <button
                  type="button"
                  class="ghost-btn modal-close"
                  onClick={() => closeEffortPicker(true)}
                  aria-label={t('settings.close')}
                >
                  ×
                </button>
              </div>
            )}
            <div class="modal-body effort-selector-modal-body">
              {effortMenuList}
            </div>
          </div>
        </div>,
        document.body,
      )}

      {/* 输入框桌面端改为贴近触发器向上的轻量 Popover；移动端及弹窗模式保留底部抽屉/居中弹窗 */}
      {open && typeof document !== 'undefined' && createPortal(
        <div
          class={isComposer && !narrow ? 'composer-popover-backdrop' : 'modal-overlay model-selector-modal-overlay'}
          {...modalBackdropDismiss}
          role={isComposer && !narrow ? undefined : 'dialog'}
          aria-modal={isComposer && !narrow ? undefined : 'true'}
          aria-label={isComposer && !narrow ? undefined : t('model.label')}
        >
          <div
            class={
              isComposer && !narrow
                ? 'composer-popover-card composer-model-popover'
                : 'modal-card model-selector-modal-card' + (isComposer ? ' is-composer-sheet' : '')
            }
            style={isComposer && !narrow ? (modelPopoverPos ?? undefined) : undefined}
            role={isComposer && !narrow ? 'dialog' : undefined}
            aria-label={isComposer && !narrow ? t('model.label') : undefined}
            onClick={(e) => e.stopPropagation()}
          >
            {/* 多级筛选级联区域：主列表贴顶展开，高频工具栏下沉到底部更贴手 */}

            <div class="model-cascade-body">
              {/* 左栏（桌面端）/ 顶部筛选条（移动端）：提供商列表 */}
              <div class="model-cascade-providers-column">
                <div class="model-column-title">
                  <span>{t('settings.providers')}</span>
                  <span class="model-count-tag">{filteredGroups.size}</span>
                </div>
                <div class="model-provider-list">
                  {narrow && filteredGroups.size > 0 && (
                    <button
                      key={ALL_PROVIDERS_TAB}
                      type="button"
                      class={
                        'model-provider-pill model-provider-all-pill' +
                        (showAllMobileGroups ? ' hovered contains-active' : '')
                      }
                      onClick={() => setHoveredProvider(ALL_PROVIDERS_TAB)}
                    >
                      <span class="model-provider-pill-left">
                        <span class="model-provider-pill-name">{t('model.allProviders')}</span>
                      </span>
                      <span class="model-provider-pill-count">{totalFilteredCount}</span>
                    </button>
                  )}
                  {Array.from(filteredGroups.keys()).map((pGroup) => {
                    const groupModels = filteredGroups.get(pGroup) ?? [];
                    const isHovered = !showAllMobileGroups && activeProvider === pGroup;
                    const hasSelectedModel = groupModels.some(
                      (m) => m.provider === (value ?? current?.provider),
                    );

                    return (
                      <button
                        key={pGroup}
                        type="button"
                        class={
                          'model-provider-pill' +
                          (isHovered ? ' hovered' : '') +
                          (hasSelectedModel ? ' contains-active' : '')
                        }
                        onMouseEnter={() => {
                          if (!narrow) setHoveredProvider(pGroup);
                        }}
                        onClick={() =>
                          setHoveredProvider((prev) =>
                            narrow && prev === pGroup ? ALL_PROVIDERS_TAB : pGroup,
                          )
                        }
                      >
                        <span class="model-provider-pill-left">
                          {hasSelectedModel && <span class="model-active-indicator" />}
                          <span class="model-provider-pill-name">
                            <HighlightText text={pGroup} query={searchQuery} />
                          </span>
                        </span>
                        <span class="model-provider-pill-count">{groupModels.length}</span>
                      </button>
                    );
                  })}
                  {filteredGroups.size === 0 && (
                    <div class="model-empty-hint">{t('settings.noSearchResults')}</div>
                  )}
                </div>

              </div>

              {/* 右栏（桌面端）/ 主滚动列表（移动端） */}
              <div class="model-cascade-models-column">
                {!narrow && (
                  <div class="model-column-title">
                    <div class="model-column-title-left">
                      <span class="model-column-provider-name">{activeProvider || t('model.label')}</span>
                    </div>
                    <div class="model-column-title-right">
                      {activeProvider && activeModels.length > 0 && renderBatchProbeBtn(activeProvider, activeModels)}
                      <span class="model-count-tag">{activeModels.length}</span>
                    </div>
                  </div>
                )}

                <div class="model-models-list" ref={modelsListRef}>
                  {(() => {
                    const renderModelRow = (m: ModelInfo, isKbFocused: boolean) => {
                      const isSelected =
                        selection.status === 'matched'
                          ? m.provider === selection.model.provider
                          : selection.status === 'default'
                          ? m.provider === current?.provider
                          : false;
                      const alias = modelAliasLabel(m);
                      const wireModel = m.model;
                      const probe = probeResults.get(m.provider);
                      const isProbing = probingModels.has(m.provider);

                      return (
                        <div
                          key={m.provider}
                          class={
                            'model-cascade-item' +
                            (isSelected ? ' selected' : '') +
                            (isKbFocused ? ' kb-focused' : '')
                          }
                        >
                          <button
                            type="button"
                            class="model-item-main-btn"
                            onClick={() => {
                              onChange(m.provider);
                              closeModelPicker(true);
                            }}
                          >
                            <div class="model-item-content">
                              <div class="model-item-main-line">
                                <span class="model-item-title">
                                  <HighlightText text={alias} query={searchQuery} />
                                </span>
                                {m.is_default && <span class="model-badge-default">{t('settings.default')}</span>}
                                {probe && (
                                  <span
                                    class={'model-probe-tag ' + (probe.ok ? 'ok' : 'failed')}
                                    title={
                                      probe.ok
                                        ? t('settings.probeSuccess', { ms: probe.latencyMs })
                                        : t('settings.probeFailed', { error: probe.error || '' })
                                    }
                                  >
                                    {probe.ok ? `${probe.latencyMs} ms` : t('settings.probeFailedShort')}
                                  </span>
                                )}
                              </div>
                              {wireModel && wireModel !== alias && (
                                <div class="model-item-sub-line">
                                  <HighlightText text={wireModel} query={searchQuery} />
                                </div>
                              )}
                            </div>
                            {isSelected && (
                              <span class="model-item-selected-check" aria-hidden="true">
                                ✓
                              </span>
                            )}
                          </button>

                          <button
                            type="button"
                            class={'model-item-probe-btn' + (isProbing ? ' is-probing' : '')}
                            disabled={isProbing}
                            onClick={(e) => {
                              e.stopPropagation();
                              void runSingleProbe(m);
                            }}
                            title={
                              probe
                                ? probe.ok
                                  ? t('settings.probeSuccess', { ms: probe.latencyMs })
                                  : t('settings.probeFailed', { error: probe.error || '' })
                                : t('settings.probeHint')
                            }
                            aria-label={`${t('settings.probe')} ${alias}`}
                          >
                            {isProbing ? (
                              <span class="model-probe-spinner" aria-hidden="true" />
                            ) : (
                              <span>{t('settings.probe')}</span>
                            )}
                          </button>

                          {onSessionRequestParamsChange && m.context_window && (
                            <ContextWindowControl
                              compact
                              value={sessionRequestParams?.[m.provider]?.context_window ?? m.context_window}
                              disabled={pendingRequestParams.has(m.provider)}
                              onChange={() => {}}
                              onCommit={(value) =>
                                saveSessionRequestParams(m.provider, { context_window: value })
                              }
                            />
                          )}
                        </div>
                      );
                    };

                    if (narrow) {
                      const mobileGroups: [string, ModelInfo[]][] = showAllMobileGroups
                        ? Array.from(filteredGroups.entries())
                        : activeProvider
                        ? [[activeProvider, activeModels]]
                        : [];

                      if (mobileGroups.length === 0) {
                        return <div class="model-empty-hint">{t('settings.noSearchResults')}</div>;
                      }

                      return mobileGroups.map(([pGroup, list]) => (
                        <div key={pGroup} class="model-mobile-group">
                          <div class="model-mobile-group-header">
                            <span class="model-mobile-group-name">
                              <HighlightText text={pGroup} query={searchQuery} />
                            </span>
                            <div class="model-mobile-group-actions">
                              {list.length > 0 && renderBatchProbeBtn(pGroup, list)}
                              <span class="model-count-tag">{list.length}</span>
                            </div>
                          </div>
                          {list.length > 0 ? (
                            list.map((m) => renderModelRow(m, false))
                          ) : (
                            <div class="model-empty-hint">{t('settings.noModels')}</div>
                          )}
                        </div>
                      ));
                    }

                    return (
                      <>
                        {activeModels.map((m, idx) => renderModelRow(m, isComposer && !narrow && idx === kbIndex))}
                        {activeModels.length === 0 && (
                          <div class="model-empty-hint">{t('settings.noModels')}</div>
                        )}
                      </>
                    );
                  })()}
                </div>
              </div>

            </div>

            {/* 底部紧凑图标工具栏：刷新 / 设置 / 运行中切换 / 搜索框，贴近底部触发器更跟手 */}
            <div class="model-bottom-toolbar">
              <button
                type="button"
                class={'model-header-refresh-btn' + (refreshing ? ' is-spinning' : '')}
                onClick={handleManualRefresh}
                title={t('settings.upstreamRefresh')}
                aria-label={t('settings.upstreamRefresh')}
              >
                <svg width="13.5" height="13.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <path d="M23 4v6h-6" />
                  <path d="M1 20v-6h6" />
                  <path d="M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15" />
                </svg>
              </button>

              {onOpenModelConfig && (
                <button
                  type="button"
                  class="model-header-config-btn is-icon-only"
                  onMouseDown={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    setOpen(false);
                    onOpenModelConfig?.();
                  }}
                  title={t('settings.menuModel')}
                  aria-label={t('settings.menuModel')}
                >
                  <svg width="13.5" height="13.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <circle cx="12" cy="12" r="3" />
                    <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l-.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
                  </svg>
                </button>
              )}

              {runtimeSwitchControl}

              <div class="model-header-search-wrap">
                <span class="model-search-icon" aria-hidden="true">
                  <svg viewBox="0 0 16 16" width="13" height="13" fill="currentColor">
                    <path d="M11.742 10.344a6.5 6.5 0 1 0-1.397 1.398h-.001c.03.04.062.078.098.115l3.85 3.85a1 1 0 0 0 1.415-1.414l-3.85-3.85a1.007 1.007 0 0 0-.115-.1zM12 6.5a5.5 5.5 0 1 1-11 0 5.5 5.5 0 0 1 11 0z"/>
                  </svg>
                </span>
                <input
                  type="text"
                  class="model-search-input"
                  placeholder={t('model.searchPlaceholder')}
                  value={searchQuery}
                  onInput={(e) => setSearchQuery((e.target as HTMLInputElement).value)}
                  onKeyDown={(e) => {
                    if (!isComposer || narrow || (e as KeyboardEvent).isComposing) return;
                    if (e.key === 'ArrowDown') {
                      e.preventDefault();
                      if (activeModels.length > 0) {
                        setKbIndex((i) => (i + 1) % activeModels.length);
                      }
                    } else if (e.key === 'ArrowUp') {
                      e.preventDefault();
                      if (activeModels.length > 0) {
                        setKbIndex((i) => (i - 1 + activeModels.length) % activeModels.length);
                      }
                    } else if (e.key === 'Enter') {
                      e.preventDefault();
                      const picked = activeModels[kbIndex] ?? activeModels[0];
                      if (picked) {
                        onChange(picked.provider);
                        closeModelPicker(true);
                      }
                    }
                  }}
                  autoFocus={!narrow}
                />
                {searchQuery && (
                  <button
                    type="button"
                    class="model-search-clear"
                    onClick={() => setSearchQuery('')}
                    title={t('common.clear')}
                  >
                    ✕
                  </button>
                )}
              </div>

              {!isComposer && current?.effort_applicable && (
                <button
                  type="button"
                  class={'model-header-effort-btn' + (effortOpen ? ' is-active' : '')}
                  onMouseDown={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    setEffortOpen((o) => !o);
                  }}
                  title={t('effort.label')}
                  aria-label={t('effort.label')}
                >
                  <span class="model-header-effort-label">{effortLabel(effort)}</span>
                  <span class={'model-header-effort-chevron' + (effortOpen ? ' rotated' : '')}>▾</span>
                </button>
              )}

              {(narrow || !isComposer) && (
                <button
                  type="button"
                  class="modal-close-btn"
                  onClick={() => closeModelPicker(true)}
                  aria-label={t('settings.close')}
                  title={t('settings.close')}
                >
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <line x1="18" y1="6" x2="6" y2="18" />
                    <line x1="6" y1="6" x2="18" y2="18" />
                  </svg>
                </button>
              )}
            </div>
          </div>
        </div>,
        document.body,
      )}
    </div>
  );
}
