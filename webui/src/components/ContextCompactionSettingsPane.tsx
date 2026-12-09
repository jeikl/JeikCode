import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Info, RotateCcw } from 'lucide-react';
import {
  DEFAULT_CONTEXT_COMPACTION_SETTINGS,
  getContextCompactionSettings,
  postContextCompactionSettings,
  type CompactionStrategyMode,
  type ContextCompactionSettings,
} from '../api';
import { useSettings } from '../settings';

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
const MIN_PRECOMPACT_LEAD_K = 5;
const MAX_PRECOMPACT_LEAD_K = 200;
const PRECOMPACT_MIN_RUNWAY_FLOOR_TOKENS = 15_000;
/** 对齐内核 agent.rs::OUTPUT_WATERMARK_BUFFER，所有水位按扣除输出预留后的有效输入预算计算。 */
const OUTPUT_WATERMARK_BUFFER = 20_000;

function isStandardPreset(value: number): boolean {
  return STANDARD_THRESHOLD_PRESETS.some((p) => Math.abs(p - value) < 0.005);
}

function inputWatermarkBudget(windowTokens: number): { budget: number; reserve: number } {
  const reserve = Math.min(OUTPUT_WATERMARK_BUFFER, Math.floor(windowTokens / 4));
  return { budget: Math.max(0, windowTokens - reserve), reserve };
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

  // 预压缩提前量行内下划线编辑状态（默认 45K，推荐 35～65K）
  const [precompactLeadText, setPrecompactLeadText] = useState(
    String(Math.round(DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_lead_tokens / 1_000)),
  );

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

  const [previewWindow, setPreviewWindow] = useState<1_000_000 | 500_000 | 256_000>(1_000_000);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [savedSuccess, setSavedSuccess] = useState(false);
  const saveActionRef = useRef<() => void>(() => {});
  const isDirtyRef = useRef(false);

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
    setPrecompactLeadText(String(Math.round(res.precompact_lead_tokens / 1_000)));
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

  // 跨标签页同步保存后的设置
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onSettings = (event: Event) => {
      const next = (event as CustomEvent<{ settings?: ContextCompactionSettings }>).detail?.settings;
      if (!next) return;
      syncUiFromSettings(next);
    };
    window.addEventListener('jeikcode:context_settings_changed', onSettings);
    return () => window.removeEventListener('jeikcode:context_settings_changed', onSettings);
  }, []);

  const isPrecompute = draft.compaction_strategy === 'precompute';
  const standardPct = Math.round(draft.compact_threshold * 100);
  const maxThresholdPct = Math.round(draft.precompact_max_threshold * 100);
  const freshKeepPct = Math.round(draft.fresh_keep_ratio * 100);
  const maxAllowedFreshPct = Math.min(MAX_FRESH_KEEP_PCT, Math.max(10, standardPct - 10));
  const isStandardCustom = !isStandardPreset(draft.compact_threshold);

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
    setSaving(true);
    setSavedSuccess(false);
    try {
      const normalizedMax = Math.min(
        MAX_PRECOMPACT_LIMIT_PCT / 100,
        Math.max(draft.compact_threshold, draft.precompact_max_threshold),
      );
      const normalizedMaxWaitSecs = Math.min(
        MAX_PRECOMPACT_MAX_WAIT_SECS,
        Math.max(MIN_PRECOMPACT_MAX_WAIT_SECS, Math.round(draft.precompact_max_wait_secs)),
      );
      const normalizedFresh = Math.min(
        maxAllowedFreshPct / 100,
        Math.max(MIN_FRESH_KEEP_PCT / 100, draft.fresh_keep_ratio),
      );
      const saved = await postContextCompactionSettings({
        ...draft,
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
    setPrecompactLeadText(
      String(Math.round(DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_lead_tokens / 1_000)),
    );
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

  // 预压缩提前量输入处理（5K ~ 200K，默认 45K）
  const handlePrecompactLeadInput = (raw: string) => {
    const digits = raw.replace(/[^\d]/g, '').slice(0, 3);
    setPrecompactLeadText(digits);
    const parsed = Number.parseInt(digits, 10);
    if (Number.isFinite(parsed) && parsed >= MIN_PRECOMPACT_LEAD_K && parsed <= MAX_PRECOMPACT_LEAD_K) {
      updateDraft('precompact_lead_tokens', parsed * 1_000);
    }
  };

  const commitPrecompactLead = () => {
    const parsed = Number.parseInt(precompactLeadText.trim(), 10);
    const fallback = Math.round(draft.precompact_lead_tokens / 1_000);
    const clamped = Number.isFinite(parsed)
      ? Math.min(MAX_PRECOMPACT_LEAD_K, Math.max(MIN_PRECOMPACT_LEAD_K, parsed))
      : fallback;
    setPrecompactLeadText(String(clamped));
    updateDraft('precompact_lead_tokens', clamped * 1_000);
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
    const { budget: effectiveBudget, reserve } = inputWatermarkBudget(previewWindow);
    const watermark = Math.floor(effectiveBudget * draft.compact_threshold);
    const freshFloor = Math.floor(effectiveBudget * draft.fresh_keep_ratio);
    const lead = draft.precompact_lead_tokens;
    const canPrecompact = watermark >= lead + PRECOMPACT_MIN_RUNWAY_FLOOR_TOKENS;
    const prefireAt = Math.max(0, watermark - lead);
    const maxGuardAt = Math.floor(effectiveBudget * draft.precompact_max_threshold);
    return {
      reserveText: formatTokenCount(reserve),
      budgetText: formatTokenCount(effectiveBudget),
      watermarkText: `${formatTokenCount(watermark)} (${standardPct}%)`,
      prefireText: canPrecompact
        ? `${formatTokenCount(prefireAt)} (-${formatTokenCount(lead)})`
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
    freshKeepPct,
    maxThresholdPct,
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

        {/* 预压缩提前量：_45_ K（仅预压缩策略生效） */}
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
            <label class={'cc-underline-field' + (!isPrecompute ? ' is-disabled' : '')}>
              <input
                type="text"
                inputMode="numeric"
                class="cc-underline-input cc-underline-input-lead"
                aria-label={t('settings.contextPrecompactLeadAria')}
                disabled={!isPrecompute}
                value={precompactLeadText}
                onFocus={(e) => (e.target as HTMLInputElement).select()}
                onInput={(e) => handlePrecompactLeadInput((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    commitPrecompactLead();
                    (e.target as HTMLInputElement).blur();
                  }
                }}
                onBlur={commitPrecompactLead}
              />
              <span class="cc-underline-unit" aria-hidden="true">K</span>
            </label>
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
            <button
              type="button"
              class={'cc-preview-win-btn' + (previewWindow === 1_000_000 ? ' active' : '')}
              onClick={() => setPreviewWindow(1_000_000)}
            >
              {t('settings.contextPreviewWindow1m')}
            </button>
            <button
              type="button"
              class={'cc-preview-win-btn' + (previewWindow === 500_000 ? ' active' : '')}
              onClick={() => setPreviewWindow(500_000)}
            >
              {t('settings.contextPreviewWindow500k')}
            </button>
            <button
              type="button"
              class={'cc-preview-win-btn' + (previewWindow === 256_000 ? ' active' : '')}
              onClick={() => setPreviewWindow(256_000)}
            >
              {t('settings.contextPreviewWindow256k')}
            </button>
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
