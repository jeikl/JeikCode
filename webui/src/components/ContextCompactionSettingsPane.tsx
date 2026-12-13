import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Info, RotateCcw } from 'lucide-react';
import {
  DEFAULT_CONTEXT_COMPACTION_SETTINGS,
  getContextCompactionSettings,
  postContextCompactionSettings,
  type CompactionStrategyMode,
  type ContextCompactionSettings,
} from '../api';
import {
  DEFAULT_PRECOMPACT_CUSTOM_LEAD_K,
  MAX_PRECOMPACT_LEAD_K,
  MIN_PRECOMPACT_LEAD_K,
  effectivePrecompactLeadTokens,
  inputWatermarkBudget,
  minPrecompactRunwayTokens,
} from '../lib/contextCompaction.ts';
import { useSettings } from '../settings';
import { onGlobalEvent } from '../lib/globalEvents';

export interface ContextCompactionSettingsPaneProps {
  onRegisterDirtyCheck?: (fn: () => boolean) => void;
}

const STANDARD_THRESHOLD_PRESETS = [0.80, 0.88, 0.92] as const;
const MIN_STANDARD_PCT = 50;
const MAX_STANDARD_PCT = 95;
const MAX_PRECOMPACT_LIMIT_PCT = 99;
const MIN_PRECOMPACT_MAX_WAIT_SECS = 0;
const MAX_PRECOMPACT_MAX_WAIT_SECS = 180;
const MIN_FRESH_KEEP_PCT = 0;
const MAX_FRESH_KEEP_PCT = 50;

const PREVIEW_WINDOW_PRESETS = [1_000_000, 512_000, 256_000] as const;
type PreviewWindowPreset = (typeof PREVIEW_WINDOW_PRESETS)[number];
const MIN_PREVIEW_WINDOW_K = 8;
const MAX_PREVIEW_WINDOW_K = 2_000;
const DEFAULT_PREVIEW_CUSTOM_K = 128;

const PREVIEW_WINDOW_LABEL_KEY = {
  1_000_000: 'settings.contextPreviewWindow1m',
  512_000: 'settings.contextPreviewWindow512k',
  256_000: 'settings.contextPreviewWindow256k',
} as const satisfies Record<PreviewWindowPreset, string>;

function isStandardPreset(value: number): boolean {
  return STANDARD_THRESHOLD_PRESETS.some((p) => Math.abs(p - value) < 0.005);
}

function formatTokenCount(tokens: number): string {
  if (tokens >= 1_000_000 && tokens % 1_000_000 === 0) {
    return `${tokens / 1_000_000}M`;
  }
  const k = tokens / 1_000;
  if (Number.isInteger(k)) return `${k}K`;
  const rounded = Math.round(k * 10) / 10;
  return `${Number.isInteger(rounded) ? rounded.toFixed(0) : rounded.toFixed(1)}K`;
}

function settingsEqual(a: ContextCompactionSettings, b: ContextCompactionSettings): boolean {
  return (
    a.compaction_strategy === b.compaction_strategy &&
    Math.abs(a.compact_threshold - b.compact_threshold) < 0.001 &&
    a.precompact_lead_tokens === b.precompact_lead_tokens &&
    Math.abs(a.precompact_max_threshold - b.precompact_max_threshold) < 0.001 &&
    a.precompact_max_wait_secs === b.precompact_max_wait_secs &&
    Math.abs(a.fresh_keep_ratio - b.fresh_keep_ratio) < 0.001
  );
}

export function ContextCompactionSettingsPane({
  onRegisterDirtyCheck,
}: ContextCompactionSettingsPaneProps) {
  const { t } = useSettings();
  const [draft, setDraft] = useState<ContextCompactionSettings>(() => ({
    ...DEFAULT_CONTEXT_COMPACTION_SETTINGS,
  }));
  const [savedSnapshot, setSavedSnapshot] = useState<ContextCompactionSettings>(() => ({
    ...DEFAULT_CONTEXT_COMPACTION_SETTINGS,
  }));

  // 标准压缩水位行内自定义编辑状态
  const [editingStandardCustom, setEditingStandardCustom] = useState(false);
  const [standardCustomText, setStandardCustomText] = useState('');
  const standardCustomInputRef = useRef<HTMLInputElement>(null);

  // 预压缩提前量行内自定义编辑状态（0 = 自动按窗口动态调整，非 0 = 自定义 5～200K）
  const [editingLeadCustom, setEditingLeadCustom] = useState(false);
  const [leadCustomText, setLeadCustomText] = useState('');
  const leadCustomInputRef = useRef<HTMLInputElement>(null);

  // 预压缩期间的最大压缩水位行内下划线编辑状态
  const [maxThresholdText, setMaxThresholdText] = useState(
    String(Math.round(DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_max_threshold * 100)),
  );

  // 预压缩最大水位超限后等待预压缩结果的最大超时时间行内编辑状态（秒）
  const [precompactMaxWaitText, setPrecompactMaxWaitText] = useState(
    String(DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_max_wait_secs),
  );

  // 新鲜会话保底比例行内下划线编辑状态
  const [freshKeepText, setFreshKeepText] = useState(
    String(Math.round(DEFAULT_CONTEXT_COMPACTION_SETTINGS.fresh_keep_ratio * 100)),
  );

  const [previewWindow, setPreviewWindow] = useState<number>(1_000_000);
  const [editingPreviewCustom, setEditingPreviewCustom] = useState(false);
  const [previewCustomText, setPreviewCustomText] = useState('');
  const previewCustomInputRef = useRef<HTMLInputElement>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const [savedSuccess, setSavedSuccess] = useState(false);
  const saveActionRef = useRef<() => void>(() => {});
  const isDirtyRef = useRef(false);
  const syncCountRef = useRef(0);

  const isDirty = useMemo(() => !settingsEqual(draft, savedSnapshot), [draft, savedSnapshot]);
  const isAtDefaults = useMemo(
    () => settingsEqual(draft, DEFAULT_CONTEXT_COMPACTION_SETTINGS),
    [draft],
  );
  isDirtyRef.current = isDirty;

  // 注册未保存改动检查，切换页签或关闭弹窗时沿用系统设置统一确认流程
  useEffect(() => {
    onRegisterDirtyCheck?.(() => isDirtyRef.current);
    return () => {
      onRegisterDirtyCheck?.(() => false);
    };
  }, [onRegisterDirtyCheck]);

  const syncUiFromSettings = (res: ContextCompactionSettings) => {
    setDraft(res);
    setSavedSnapshot(res);
    setEditingStandardCustom(false);
    setEditingLeadCustom(false);
    setLeadCustomText('');
    setMaxThresholdText(String(Math.round(res.precompact_max_threshold * 100)));
    setPrecompactMaxWaitText(String(res.precompact_max_wait_secs));
    setFreshKeepText(String(Math.round(res.fresh_keep_ratio * 100)));
  };

  // 初次进入页签时拉取设置（Mock 与正式后端共用同一路径）
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    getContextCompactionSettings()
      .then((res) => {
        if (cancelled) return;
        syncUiFromSettings(res);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // 跨标签页同步保存后的设置，并在重连 sync 时防覆盖本地未保存编辑
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onSettings = (event: Event) => {
      if (isDirtyRef.current || savingRef.current) return;
      const next = (event as CustomEvent<{ settings?: ContextCompactionSettings }>).detail?.settings;
      if (!next) return;
      syncUiFromSettings(next);
    };
    window.addEventListener('jeikcode:context_settings_changed', onSettings);
    const unsubscribeGlobal = onGlobalEvent((ev) => {
      if (ev.type !== 'sync') return;
      if (++syncCountRef.current <= 1) return;
      if (isDirtyRef.current || savingRef.current) return;
      void getContextCompactionSettings()
        .then((next) => {
          if (isDirtyRef.current || savingRef.current) return;
          syncUiFromSettings(next);
        })
        .catch(() => {});
    });
    return () => {
      window.removeEventListener('jeikcode:context_settings_changed', onSettings);
      unsubscribeGlobal();
    };
  }, []);

  const isPrecompute = draft.compaction_strategy === 'precompute';
  const standardPct = Math.round(draft.compact_threshold * 100);
  const maxThresholdPct = Math.round(draft.precompact_max_threshold * 100);
  const freshKeepPct = Math.round(draft.fresh_keep_ratio * 100);
  const maxAllowedFreshPct = Math.min(MAX_FRESH_KEEP_PCT, Math.max(10, standardPct - 10));
  const isStandardCustom = !isStandardPreset(draft.compact_threshold);
  const isCustomLead = draft.precompact_lead_tokens > 0;
  const customLeadK = Math.round(draft.precompact_lead_tokens / 1_000);
  const isPreviewCustom = !PREVIEW_WINDOW_PRESETS.some((p) => p === previewWindow);

  const startEditingPreviewCustom = () => {
    const initialK = isPreviewCustom
      ? Math.round(previewWindow / 1_000)
      : DEFAULT_PREVIEW_CUSTOM_K;
    setPreviewCustomText(String(initialK));
    setEditingPreviewCustom(true);
    window.requestAnimationFrame(() => {
      previewCustomInputRef.current?.focus();
      previewCustomInputRef.current?.select();
    });
  };

  const commitPreviewCustom = () => {
    const parsed = Number.parseInt(previewCustomText.trim(), 10);
    setEditingPreviewCustom(false);
    if (!Number.isFinite(parsed)) return;
    const clamped = Math.min(MAX_PREVIEW_WINDOW_K, Math.max(MIN_PREVIEW_WINDOW_K, parsed));
    setPreviewWindow(clamped * 1_000);
  };

  const cancelPreviewCustom = () => {
    setEditingPreviewCustom(false);
  };

  // 确保最大压缩水位始终 >= 标准压缩水位，且新鲜保底比例不超过安全上限
  const applyStandardThreshold = (nextThreshold: number) => {
    const clampedStandard = Math.min(
      MAX_STANDARD_PCT / 100,
      Math.max(MIN_STANDARD_PCT / 100, Number(nextThreshold.toFixed(2))),
    );
    const nextMaxFresh = Math.min(
      MAX_FRESH_KEEP_PCT / 100,
      Math.max(0.1, Number((clampedStandard - 0.1).toFixed(2))),
    );
    setSavedSuccess(false);
    setDraft((prev) => {
      const nextMax = Math.max(clampedStandard, prev.precompact_max_threshold);
      const nextFresh = Math.min(nextMaxFresh, prev.fresh_keep_ratio);
      if (nextMax !== prev.precompact_max_threshold) {
        setMaxThresholdText(String(Math.round(nextMax * 100)));
      }
      if (nextFresh !== prev.fresh_keep_ratio) {
        setFreshKeepText(String(Math.round(nextFresh * 100)));
      }
      return {
        ...prev,
        compact_threshold: clampedStandard,
        precompact_max_threshold: nextMax,
        fresh_keep_ratio: nextFresh,
      };
    });
  };

  async function handleSave() {
    if (saving || loading) return;
    savingRef.current = true;
    setSaving(true);
    setSavedSuccess(false);
    try {
      let resolvedThreshold = draft.compact_threshold;
      if (editingStandardCustom) {
        const parsedStandard = Number.parseInt(standardCustomText.trim(), 10);
        setEditingStandardCustom(false);
        if (Number.isFinite(parsedStandard)) {
          const clampedStandardPct = Math.min(
            MAX_STANDARD_PCT,
            Math.max(MIN_STANDARD_PCT, parsedStandard),
          );
          resolvedThreshold = Number((clampedStandardPct / 100).toFixed(2));
        }
      }

      let resolvedLead = draft.precompact_lead_tokens;
      if (editingLeadCustom) {
        const parsedLead = Number.parseInt(leadCustomText.trim(), 10);
        setEditingLeadCustom(false);
        if (Number.isFinite(parsedLead)) {
          const clampedLeadK = Math.min(
            MAX_PRECOMPACT_LEAD_K,
            Math.max(MIN_PRECOMPACT_LEAD_K, parsedLead),
          );
          resolvedLead = clampedLeadK * 1_000;
        }
      }

      const resolvedStandardPct = Math.round(resolvedThreshold * 100);
      const parsedMaxPct = Number.parseInt(maxThresholdText.trim(), 10);
      const clampedMaxPct = Number.isFinite(parsedMaxPct)
        ? Math.min(MAX_PRECOMPACT_LIMIT_PCT, Math.max(resolvedStandardPct, parsedMaxPct))
        : Math.max(resolvedStandardPct, Math.round(draft.precompact_max_threshold * 100));
      const normalizedMax = Number((clampedMaxPct / 100).toFixed(2));
      setMaxThresholdText(String(clampedMaxPct));

      const parsedWait = Number.parseInt(precompactMaxWaitText.trim(), 10);
      const normalizedMaxWaitSecs = Number.isFinite(parsedWait)
        ? Math.min(MAX_PRECOMPACT_MAX_WAIT_SECS, Math.max(MIN_PRECOMPACT_MAX_WAIT_SECS, parsedWait))
        : Math.min(
            MAX_PRECOMPACT_MAX_WAIT_SECS,
            Math.max(MIN_PRECOMPACT_MAX_WAIT_SECS, Math.round(draft.precompact_max_wait_secs)),
          );
      setPrecompactMaxWaitText(String(normalizedMaxWaitSecs));

      const resolvedMaxFreshPct = Math.min(
        MAX_FRESH_KEEP_PCT,
        Math.max(10, resolvedStandardPct - 10),
      );
      const parsedFreshPct = Number.parseInt(freshKeepText.trim(), 10);
      const clampedFreshPct = Number.isFinite(parsedFreshPct)
        ? Math.min(resolvedMaxFreshPct, Math.max(MIN_FRESH_KEEP_PCT, parsedFreshPct))
        : Math.min(resolvedMaxFreshPct, Math.round(draft.fresh_keep_ratio * 100));
      const normalizedFresh = Number((clampedFreshPct / 100).toFixed(2));
      setFreshKeepText(String(clampedFreshPct));

      const saved = await postContextCompactionSettings({
        ...draft,
        compact_threshold: resolvedThreshold,
        precompact_lead_tokens: resolvedLead,
        precompact_max_threshold: normalizedMax,
        precompact_max_wait_secs: normalizedMaxWaitSecs,
        fresh_keep_ratio: normalizedFresh,
      });
      syncUiFromSettings(saved);
      window.dispatchEvent(
        new CustomEvent('jeikcode:context_settings_changed', {
          detail: { settings: saved },
        }),
      );
      setSavedSuccess(true);
      window.setTimeout(() => setSavedSuccess(false), 2000);
    } catch {
      /* ignore */
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }

  saveActionRef.current = () => {
    if (loading || saving) return;
    void handleSave();
  };

  // 支持 Ctrl / Cmd + S 快捷保存，与桌面系统设置页签保持一致
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      if (e.key.toLowerCase() !== 's') return;
      e.preventDefault();
      saveActionRef.current();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const updateDraft = <K extends keyof ContextCompactionSettings>(
    key: K,
    value: ContextCompactionSettings[K],
  ) => {
    setSavedSuccess(false);
    setDraft((prev) => ({ ...prev, [key]: value }));
  };

  const handleResetDefaults = () => {
    setSavedSuccess(false);
    setDraft({ ...DEFAULT_CONTEXT_COMPACTION_SETTINGS });
    setEditingStandardCustom(false);
    setEditingLeadCustom(false);
    setLeadCustomText('');
    setMaxThresholdText(
      String(Math.round(DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_max_threshold * 100)),
    );
    setPrecompactMaxWaitText(
      String(DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_max_wait_secs),
    );
    setFreshKeepText(
      String(Math.round(DEFAULT_CONTEXT_COMPACTION_SETTINGS.fresh_keep_ratio * 100)),
    );
  };

  // 行内进入标准压缩水位自定义编辑
  const startEditingStandardCustom = () => {
    setStandardCustomText(isStandardCustom ? String(standardPct) : '');
    setEditingStandardCustom(true);
    window.requestAnimationFrame(() => {
      standardCustomInputRef.current?.focus();
      standardCustomInputRef.current?.select();
    });
  };

  const commitStandardCustom = () => {
    const parsed = Number.parseInt(standardCustomText.trim(), 10);
    setEditingStandardCustom(false);
    if (!Number.isFinite(parsed)) return;
    const clamped = Math.min(MAX_STANDARD_PCT, Math.max(MIN_STANDARD_PCT, parsed));
    applyStandardThreshold(clamped / 100);
  };

  const cancelStandardCustom = () => {
    setEditingStandardCustom(false);
  };

  // 预压缩提前量：自动（0）vs 行内自定义固定值（5K ~ 200K）
  const selectAutoLead = () => {
    setEditingLeadCustom(false);
    setLeadCustomText('');
    updateDraft('precompact_lead_tokens', 0);
  };

  const startEditingLeadCustom = () => {
    setLeadCustomText(
      isCustomLead ? String(customLeadK) : String(DEFAULT_PRECOMPACT_CUSTOM_LEAD_K),
    );
    setEditingLeadCustom(true);
    window.requestAnimationFrame(() => {
      leadCustomInputRef.current?.focus();
      leadCustomInputRef.current?.select();
    });
  };

  const commitLeadCustom = () => {
    const parsed = Number.parseInt(leadCustomText.trim(), 10);
    setEditingLeadCustom(false);
    if (!Number.isFinite(parsed)) return;
    const clamped = Math.min(MAX_PRECOMPACT_LEAD_K, Math.max(MIN_PRECOMPACT_LEAD_K, parsed));
    updateDraft('precompact_lead_tokens', clamped * 1_000);
  };

  const cancelLeadCustom = () => {
    setEditingLeadCustom(false);
  };

  // 预压缩期间的最大压缩水位输入处理（不小于标准压缩水位，上限 99%）
  const handleMaxThresholdInput = (raw: string) => {
    const digits = raw.replace(/[^\d]/g, '').slice(0, 2);
    setMaxThresholdText(digits);
    const parsed = Number.parseInt(digits, 10);
    if (Number.isFinite(parsed) && parsed >= standardPct && parsed <= MAX_PRECOMPACT_LIMIT_PCT) {
      updateDraft('precompact_max_threshold', Number((parsed / 100).toFixed(2)));
    }
  };

  const commitMaxThreshold = () => {
    const parsed = Number.parseInt(maxThresholdText.trim(), 10);
    const clamped = Number.isFinite(parsed)
      ? Math.min(MAX_PRECOMPACT_LIMIT_PCT, Math.max(standardPct, parsed))
      : Math.max(standardPct, maxThresholdPct);
    setMaxThresholdText(String(clamped));
    updateDraft('precompact_max_threshold', Number((clamped / 100).toFixed(2)));
  };

  // 预压缩最大压缩水位超限后的最大等待超时（0 ~ 180 秒，默认 10 秒）
  const handlePrecompactMaxWaitInput = (raw: string) => {
    const digits = raw.replace(/[^\d]/g, '').slice(0, 3);
    setPrecompactMaxWaitText(digits);
    const parsed = Number.parseInt(digits, 10);
    if (
      Number.isFinite(parsed) &&
      parsed >= MIN_PRECOMPACT_MAX_WAIT_SECS &&
      parsed <= MAX_PRECOMPACT_MAX_WAIT_SECS
    ) {
      updateDraft('precompact_max_wait_secs', parsed);
    }
  };

  const commitPrecompactMaxWait = () => {
    const parsed = Number.parseInt(precompactMaxWaitText.trim(), 10);
    const clamped = Number.isFinite(parsed)
      ? Math.min(MAX_PRECOMPACT_MAX_WAIT_SECS, Math.max(MIN_PRECOMPACT_MAX_WAIT_SECS, parsed))
      : draft.precompact_max_wait_secs;
    setPrecompactMaxWaitText(String(clamped));
    updateDraft('precompact_max_wait_secs', clamped);
  };

  // 新鲜会话保底比例输入处理（0% ~ 50%）
  const handleFreshKeepInput = (raw: string) => {
    const digits = raw.replace(/[^\d]/g, '').slice(0, 2);
    setFreshKeepText(digits);
    const parsed = Number.parseInt(digits, 10);
    if (Number.isFinite(parsed) && parsed >= MIN_FRESH_KEEP_PCT && parsed <= maxAllowedFreshPct) {
      updateDraft('fresh_keep_ratio', Number((parsed / 100).toFixed(2)));
    }
  };

  const commitFreshKeep = () => {
    const parsed = Number.parseInt(freshKeepText.trim(), 10);
    const clamped = Number.isFinite(parsed)
      ? Math.min(maxAllowedFreshPct, Math.max(MIN_FRESH_KEEP_PCT, parsed))
      : Math.min(maxAllowedFreshPct, freshKeepPct);
    setFreshKeepText(String(clamped));
    updateDraft('fresh_keep_ratio', Number((clamped / 100).toFixed(2)));
  };

  // 实时计算当前配置在示例窗口下的生效参数（先扣安全输出预留，与后端 input_watermark_budget 完全一致）
  const previewMetrics = useMemo(() => {
    const parsedInlineWin = editingPreviewCustom
      ? Number.parseInt(previewCustomText.trim(), 10)
      : Number.NaN;
    const effectivePreviewWindow =
      editingPreviewCustom &&
      Number.isFinite(parsedInlineWin) &&
      parsedInlineWin >= MIN_PREVIEW_WINDOW_K &&
      parsedInlineWin <= MAX_PREVIEW_WINDOW_K
        ? parsedInlineWin * 1_000
        : previewWindow;
    const { budget: effectiveBudget, reserve } = inputWatermarkBudget(effectivePreviewWindow);
    const watermark = Math.floor(effectiveBudget * draft.compact_threshold);
    const freshFloor = Math.floor(effectiveBudget * draft.fresh_keep_ratio);
    const parsedInlineLead = editingLeadCustom
      ? Number.parseInt(leadCustomText.trim(), 10)
      : Number.NaN;
    const configuredLead =
      editingLeadCustom &&
      Number.isFinite(parsedInlineLead) &&
      parsedInlineLead >= MIN_PRECOMPACT_LEAD_K &&
      parsedInlineLead <= MAX_PRECOMPACT_LEAD_K
        ? parsedInlineLead * 1_000
        : draft.precompact_lead_tokens;
    const isAutoLead = configuredLead === 0;
    const lead = effectivePrecompactLeadTokens(
      configuredLead,
      effectiveBudget,
      draft.compact_threshold,
    );
    const minRunway = minPrecompactRunwayTokens(effectiveBudget);
    const canPrecompact = watermark >= lead + minRunway;
    const prefireAt = Math.max(0, watermark - lead);
    const maxGuardAt = Math.floor(effectiveBudget * draft.precompact_max_threshold);
    return {
      reserveText: formatTokenCount(reserve),
      budgetText: formatTokenCount(effectiveBudget),
      watermarkText: `${formatTokenCount(watermark)} (${standardPct}%)`,
      prefireText: canPrecompact
        ? `${formatTokenCount(prefireAt)} (-${formatTokenCount(lead)}${
            isAutoLead ? ` · ${t('settings.contextPreviewAutoTag')}` : ''
          })`
        : t('settings.contextPreviewFallbackSync'),
      guardText: `${formatTokenCount(maxGuardAt)} (${maxThresholdPct}%)`,
      freshKeepText:
        freshKeepPct > 0
          ? `≥ ${formatTokenCount(freshFloor)} (${freshKeepPct}%)`
          : t('settings.contextPreviewLatestTurnOnly'),
    };
  }, [
    draft.compact_threshold,
    draft.fresh_keep_ratio,
    draft.precompact_lead_tokens,
    draft.precompact_max_threshold,
    editingLeadCustom,
    editingPreviewCustom,
    freshKeepPct,
    leadCustomText,
    maxThresholdPct,
    previewCustomText,
    previewWindow,
    standardPct,
    t,
  ]);

  const setStrategy = (mode: CompactionStrategyMode) => {
    updateDraft('compaction_strategy', mode);
  };

  return (
    <div class="system-settings-pane ds-settings-pane cc-settings-pane">
      {/* 顶部标题与操作栏（与系统设置页签完全对齐） */}
      <div class="ds-pane-header">
        <h4 class="system-settings-pane-title">
          {t('settings.tabContext')}
        </h4>
        <div class="ds-pane-header-actions">
          {savedSuccess && (
            <span class="system-settings-saved-hint" role="status">
              ✓ {t('settings.savedSuccess')}
            </span>
          )}
          <button
            type="button"
            class="btn btn-ghost cc-reset-btn"
            disabled={loading || saving || isAtDefaults}
            onClick={handleResetDefaults}
            title={t('settings.contextResetDefaults')}
          >
            <RotateCcw size={13} strokeWidth={1.9} aria-hidden="true" />
            <span>{t('settings.contextResetDefaults')}</span>
          </button>
          <button
            type="button"
            class="btn btn-primary system-settings-save-btn ds-top-save-btn"
            disabled={loading || saving}
            onClick={handleSave}
          >
            <span>
              {saving ? t('settings.saving') : t('settings.save')}
            </span>
            <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
              Ctrl + S
            </span>
          </button>
        </div>
      </div>

      {/* 1. 核心压缩策略切换（预压缩 / 传统） */}
      <div class="ds-settings-list cc-strategy-block">
        <div class="ds-setting-row cc-strategy-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title-row">
              <span class="ds-setting-title">{t('settings.contextStrategyTitle')}</span>
              <span class="ds-info-tip">
                <button
                  type="button"
                  class="ds-info-tip-trigger"
                  aria-label={t('settings.contextStrategyTipAria')}
                  aria-describedby="context-strategy-tip"
                >
                  <Info size={13} strokeWidth={2} aria-hidden="true" />
                </button>
                <span id="context-strategy-tip" class="ds-info-tip-popover" role="tooltip">
                  {t('settings.contextStrategyTip')}
                </span>
              </span>
            </span>
          </div>
          <div class="ds-setting-control">
            <div
              class="ds-seg-group"
              role="radiogroup"
              aria-label={t('settings.contextStrategyTitle')}
            >
              <label class={'ds-seg-item' + (isPrecompute ? ' active' : '')}>
                <input
                  type="radio"
                  class="ds-sr-only"
                  name="compaction_strategy"
                  value="precompute"
                  checked={isPrecompute}
                  onChange={() => setStrategy('precompute')}
                />
                <span>{t('settings.contextStrategyPrecompute')}</span>
              </label>
              <label class={'ds-seg-item' + (!isPrecompute ? ' active' : '')}>
                <input
                  type="radio"
                  class="ds-sr-only"
                  name="compaction_strategy"
                  value="legacy"
                  checked={!isPrecompute}
                  onChange={() => setStrategy('legacy')}
                />
                <span>{t('settings.contextStrategyLegacy')}</span>
              </label>
            </div>
          </div>
        </div>

        {/* 当前策略说明横幅（标明预压缩内置能力或传统升级机制） */}
        <div class={'cc-strategy-banner' + (isPrecompute ? ' is-precompute' : ' is-legacy')}>
          <span class="cc-strategy-dot" aria-hidden="true" />
          <span class="cc-strategy-banner-text">
            {isPrecompute
              ? t('settings.contextStrategyPrecomputeBanner')
              : t('settings.contextStrategyLegacyBanner')}
          </span>
        </div>
      </div>

      {/* 2. 核心水位与新鲜保底设置 */}
      <div class="ds-settings-list">
        {/* 标准压缩水位：80% / 88% / 92% / _自定义_（有自定义数值时原地显示黄色数字） */}
        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.contextThresholdTitle')}</span>
            <span class="ds-setting-desc">{t('settings.contextThresholdDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <div
              class="ds-seg-group"
              role="radiogroup"
              aria-label={t('settings.contextThresholdTitle')}
            >
              {STANDARD_THRESHOLD_PRESETS.map((preset) => {
                const active =
                  !editingStandardCustom && Math.abs(draft.compact_threshold - preset) < 0.005;
                return (
                  <label
                    key={preset}
                    class={'ds-seg-item' + (active ? ' active' : '')}
                  >
                    <input
                      type="radio"
                      class="ds-sr-only"
                      name="compact_threshold"
                      value={String(preset)}
                      checked={active}
                      onChange={() => {
                        setEditingStandardCustom(false);
                        applyStandardThreshold(preset);
                      }}
                    />
                    <span>{Math.round(preset * 100)}%</span>
                  </label>
                );
              })}

              {editingStandardCustom ? (
                <span class="ds-seg-item active cc-seg-custom-editing">
                  <input
                    ref={standardCustomInputRef}
                    type="text"
                    inputMode="numeric"
                    class="cc-seg-inline-input"
                    aria-label={t('settings.contextThresholdCustomAria')}
                    placeholder="85"
                    value={standardCustomText}
                    onInput={(e) =>
                      setStandardCustomText(
                        (e.target as HTMLInputElement).value.replace(/[^\d]/g, '').slice(0, 2),
                      )
                    }
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        commitStandardCustom();
                      } else if (e.key === 'Escape') {
                        e.preventDefault();
                        e.stopPropagation();
                        cancelStandardCustom();
                      }
                    }}
                    onBlur={commitStandardCustom}
                  />
                  <span class="cc-seg-inline-unit" aria-hidden="true">%</span>
                </span>
              ) : (
                <button
                  type="button"
                  role="radio"
                  aria-checked={isStandardCustom}
                  class={
                    'ds-seg-item cc-seg-custom-btn' +
                    (isStandardCustom ? ' active is-custom-value' : '')
                  }
                  onClick={startEditingStandardCustom}
                  title={t('settings.contextThresholdCustomAria')}
                >
                  <span class="cc-seg-custom-label">
                    {isStandardCustom ? `${standardPct}%` : t('settings.contextThresholdCustom')}
                  </span>
                </button>
              )}
            </div>
          </div>
        </div>

        {/* 预压缩提前量：自动 / _自定义_ K（仅预压缩策略生效） */}
        <div
          class={'ds-setting-row' + (!isPrecompute ? ' cc-row-inactive' : '')}
          aria-disabled={!isPrecompute ? 'true' : undefined}
        >
          <div class="ds-setting-info">
            <span class="ds-setting-title-row">
              <span class="ds-setting-title">{t('settings.contextPrecompactLeadTitle')}</span>
              {!isPrecompute && (
                <span class="cc-section-badge">{t('settings.contextPrecomputeOnlyBadge')}</span>
              )}
            </span>
            <span class="ds-setting-desc">{t('settings.contextPrecompactLeadDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <div
              class="ds-seg-group"
              role="radiogroup"
              aria-label={t('settings.contextPrecompactLeadTitle')}
            >
              <label
                class={
                  'ds-seg-item' + (!editingLeadCustom && !isCustomLead ? ' active' : '')
                }
              >
                <input
                  type="radio"
                  class="ds-sr-only"
                  name="precompact_lead_mode"
                  value="auto"
                  disabled={!isPrecompute}
                  checked={!editingLeadCustom && !isCustomLead}
                  onChange={selectAutoLead}
                />
                <span>{t('settings.contextPrecompactLeadAuto')}</span>
              </label>

              {editingLeadCustom ? (
                <span class="ds-seg-item active cc-seg-custom-editing">
                  <input
                    ref={leadCustomInputRef}
                    type="text"
                    inputMode="numeric"
                    class="cc-seg-inline-input cc-seg-inline-input-k"
                    aria-label={t('settings.contextPrecompactLeadAria')}
                    placeholder={String(DEFAULT_PRECOMPACT_CUSTOM_LEAD_K)}
                    disabled={!isPrecompute}
                    value={leadCustomText}
                    onInput={(e) =>
                      setLeadCustomText(
                        (e.target as HTMLInputElement).value.replace(/[^\d]/g, '').slice(0, 3),
                      )
                    }
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        commitLeadCustom();
                      } else if (e.key === 'Escape') {
                        e.preventDefault();
                        e.stopPropagation();
                        cancelLeadCustom();
                      }
                    }}
                    onBlur={commitLeadCustom}
                  />
                  <span class="cc-seg-inline-unit" aria-hidden="true">K</span>
                </span>
              ) : (
                <button
                  type="button"
                  role="radio"
                  aria-checked={isCustomLead}
                  disabled={!isPrecompute}
                  class={
                    'ds-seg-item cc-seg-custom-btn' +
                    (isCustomLead ? ' active is-custom-value' : '')
                  }
                  onClick={startEditingLeadCustom}
                  title={t('settings.contextPrecompactLeadCustomAria')}
                >
                  <span class="cc-seg-custom-label">
                    {isCustomLead ? `${customLeadK}K` : t('settings.contextThresholdCustom')}
                  </span>
                </button>
              )}
            </div>
          </div>
        </div>

        {/* 预压缩期间的最大压缩水位：_95_%（不小于标准压缩水位） */}
        <div
          class={'ds-setting-row' + (!isPrecompute ? ' cc-row-inactive' : '')}
          aria-disabled={!isPrecompute ? 'true' : undefined}
        >
          <div class="ds-setting-info">
            <span class="ds-setting-title-row">
              <span class="ds-setting-title">{t('settings.contextMaxThresholdTitle')}</span>
              {!isPrecompute && (
                <span class="cc-section-badge">{t('settings.contextPrecomputeOnlyBadge')}</span>
              )}
            </span>
            <span class="ds-setting-desc">{t('settings.contextMaxThresholdDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <label class={'cc-underline-field' + (!isPrecompute ? ' is-disabled' : '')}>
              <input
                type="text"
                inputMode="numeric"
                class="cc-underline-input"
                aria-label={t('settings.contextMaxThresholdAria')}
                disabled={!isPrecompute}
                value={maxThresholdText}
                onFocus={(e) => (e.target as HTMLInputElement).select()}
                onInput={(e) => handleMaxThresholdInput((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    commitMaxThreshold();
                    (e.target as HTMLInputElement).blur();
                  }
                }}
                onBlur={commitMaxThreshold}
              />
              <span class="cc-underline-unit" aria-hidden="true">%</span>
            </label>
          </div>
        </div>

        {/* 预压缩最大压缩水位超限后，等待预压缩结果的最大超时时间：_10_S */}
        <div
          class={'ds-setting-row' + (!isPrecompute ? ' cc-row-inactive' : '')}
          aria-disabled={!isPrecompute ? 'true' : undefined}
        >
          <div class="ds-setting-info">
            <span class="ds-setting-title-row">
              <span class="ds-setting-title">{t('settings.contextMaxWaitTitle')}</span>
              {!isPrecompute && (
                <span class="cc-section-badge">{t('settings.contextPrecomputeOnlyBadge')}</span>
              )}
            </span>
            <span class="ds-setting-desc">{t('settings.contextMaxWaitDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <label class={'cc-underline-field' + (!isPrecompute ? ' is-disabled' : '')}>
              <input
                type="text"
                inputMode="numeric"
                class="cc-underline-input"
                aria-label={t('settings.contextMaxWaitAria')}
                disabled={!isPrecompute}
                value={precompactMaxWaitText}
                onFocus={(e) => (e.target as HTMLInputElement).select()}
                onInput={(e) => handlePrecompactMaxWaitInput((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    commitPrecompactMaxWait();
                    (e.target as HTMLInputElement).blur();
                  }
                }}
                onBlur={commitPrecompactMaxWait}
              />
              <span class="cc-underline-unit" aria-hidden="true">S</span>
            </label>
          </div>
        </div>

        {/* 新鲜会话保底比例：_25_% */}
        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.contextFreshKeepTitle')}</span>
            <span class="ds-setting-desc">{t('settings.contextFreshKeepDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <label class="cc-underline-field">
              <input
                type="text"
                inputMode="numeric"
                class="cc-underline-input"
                aria-label={t('settings.contextFreshKeepAria')}
                value={freshKeepText}
                onFocus={(e) => (e.target as HTMLInputElement).select()}
                onInput={(e) => handleFreshKeepInput((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    commitFreshKeep();
                    (e.target as HTMLInputElement).blur();
                  }
                }}
                onBlur={commitFreshKeep}
              />
              <span class="cc-underline-unit" aria-hidden="true">%</span>
            </label>
          </div>
        </div>
      </div>

      {/* 3. 当前生效参数预览卡片 */}
      <div class="cc-preview-card">
        <div class="cc-preview-header">
          <div class="cc-preview-title-wrap">
            <span class="cc-preview-title">{t('settings.contextPreviewTitle')}</span>
            <span class="cc-preview-budget-note">
              {t('settings.contextPreviewEffectiveBudget', {
                reserve: previewMetrics.reserveText,
                budget: previewMetrics.budgetText,
              })}
            </span>
          </div>
          <div class="cc-preview-window-tabs" role="group" aria-label={t('settings.contextPreviewTitle')}>
            {PREVIEW_WINDOW_PRESETS.map((win) => (
              <button
                key={win}
                type="button"
                class={
                  'cc-preview-win-btn' +
                  (!editingPreviewCustom && previewWindow === win ? ' active' : '')
                }
                onClick={() => {
                  setEditingPreviewCustom(false);
                  setPreviewWindow(win);
                }}
              >
                {t(PREVIEW_WINDOW_LABEL_KEY[win])}
              </button>
            ))}

            {editingPreviewCustom ? (
              <span class="cc-preview-win-editing">
                <input
                  ref={previewCustomInputRef}
                  type="text"
                  inputMode="numeric"
                  class="cc-preview-win-input"
                  aria-label={t('settings.contextPreviewCustomAria')}
                  placeholder={String(DEFAULT_PREVIEW_CUSTOM_K)}
                  value={previewCustomText}
                  onInput={(e) =>
                    setPreviewCustomText(
                      (e.target as HTMLInputElement).value.replace(/[^\d]/g, '').slice(0, 4),
                    )
                  }
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault();
                      commitPreviewCustom();
                    } else if (e.key === 'Escape') {
                      e.preventDefault();
                      e.stopPropagation();
                      cancelPreviewCustom();
                    }
                  }}
                  onBlur={commitPreviewCustom}
                />
                <span class="cc-preview-win-unit" aria-hidden="true">K</span>
              </span>
            ) : (
              <button
                type="button"
                class={
                  'cc-preview-win-btn cc-preview-win-custom' +
                  (isPreviewCustom ? ' active is-custom-value' : '')
                }
                onClick={startEditingPreviewCustom}
                title={t('settings.contextPreviewCustomAria')}
              >
                <span class="cc-seg-custom-label">
                  {isPreviewCustom
                    ? formatTokenCount(previewWindow)
                    : t('settings.contextThresholdCustom')}
                </span>
              </button>
            )}
          </div>
        </div>

        <div class="cc-preview-grid">
          <div class="cc-preview-metric">
            <span class="cc-preview-metric-label">{t('settings.contextPreviewWatermarkLabel')}</span>
            <strong class="cc-preview-metric-value">{previewMetrics.watermarkText}</strong>
          </div>
          <div class="cc-preview-metric">
            <span class="cc-preview-metric-label">
              {isPrecompute
                ? t('settings.contextPreviewPrefireLabel')
                : t('settings.contextPreviewLegacyChannelLabel')}
            </span>
            <strong class="cc-preview-metric-value">
              {isPrecompute
                ? previewMetrics.prefireText
                : t('settings.contextPreviewLegacyChannelValue')}
            </strong>
          </div>
          <div class="cc-preview-metric">
            <span class="cc-preview-metric-label">{t('settings.contextPreviewGuardLabel')}</span>
            <strong class="cc-preview-metric-value">
              {isPrecompute ? previewMetrics.guardText : t('settings.contextPreviewGuardOff')}
            </strong>
          </div>
          <div class="cc-preview-metric">
            <span class="cc-preview-metric-label">{t('settings.contextPreviewFreshKeepLabel')}</span>
            <strong class="cc-preview-metric-value">{previewMetrics.freshKeepText}</strong>
          </div>
        </div>
      </div>
    </div>
  );
}
