import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Info, RotateCcw } from 'lucide-react';
import {
  DEFAULT_CONTEXT_COMPACTION_SETTINGS,
  getContextCompactionSettings,
  postContextCompactionSettings,
  type CompactionStrategyMode,
  type ContextCompactionSettings,
  type ImageCleanScope,
  type ImageCompressionMode,
} from '../api';
import {
  DEFAULT_PRECOMPACT_CUSTOM_LEAD_K,
  MAX_MAX_HISTORY_IMAGES,
  MAX_MAX_HISTORY_IMAGE_MB,
  MAX_MAX_SINGLE_REQUEST_IMAGES,
  MAX_PRECOMPACT_LEAD_K,
  MIN_MAX_HISTORY_IMAGES,
  MIN_MAX_HISTORY_IMAGE_MB,
  MIN_MAX_SINGLE_REQUEST_IMAGES,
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

type ContextSettingsSubTab = 'strategy' | 'multimodal';
type MultimodalCustomField = 'singleImages' | 'historyImages' | 'historyMb';

const MAX_SINGLE_REQUEST_IMAGES_PRESETS = [10, 20] as const;
const MAX_HISTORY_IMAGES_PRESETS = [0, 20] as const;
const MAX_HISTORY_IMAGE_MB_PRESETS = [32, 64, 0] as const;

const MM_CUSTOM_SPECS: Record<
  MultimodalCustomField,
  {
    key:
      | 'max_single_request_images'
      | 'max_history_images'
      | 'max_history_image_mb';
    min: number;
    max: number;
    defaultCustom: number;
    maxDigits: number;
  }
> = {
  singleImages: {
    key: 'max_single_request_images',
    min: MIN_MAX_SINGLE_REQUEST_IMAGES,
    max: MAX_MAX_SINGLE_REQUEST_IMAGES,
    defaultCustom: 15,
    maxDigits: 3,
  },
  historyImages: {
    key: 'max_history_images',
    min: MIN_MAX_HISTORY_IMAGES,
    max: MAX_MAX_HISTORY_IMAGES,
    defaultCustom: 40,
    maxDigits: 3,
  },
  historyMb: {
    key: 'max_history_image_mb',
    min: MIN_MAX_HISTORY_IMAGE_MB,
    max: MAX_MAX_HISTORY_IMAGE_MB,
    defaultCustom: 48,
    maxDigits: 3,
  },
};

function clampMmCustom(field: MultimodalCustomField, parsed: number): number {
  const { min, max } = MM_CUSTOM_SPECS[field];
  return Math.min(max, Math.max(min, Math.round(parsed)));
}

interface NumericPresetOption {
  value: number;
  label: string;
}

function MultimodalPresetControl(props: {
  name: string;
  ariaLabel: string;
  options: readonly NumericPresetOption[];
  value: number;
  isCustom: boolean;
  customDisplayLabel: string;
  customButtonLabel: string;
  customAriaLabel: string;
  inputAriaLabel: string;
  unitLabel: string;
  placeholder: number;
  maxDigits: number;
  editing: boolean;
  editText: string;
  inputRef: preact.RefObject<HTMLInputElement>;
  onSelectPreset: (value: number) => void;
  onStartCustom: () => void;
  onEditText: (text: string) => void;
  onCommitCustom: () => void;
  onCancelCustom: () => void;
}) {
  return (
    <div class="ds-seg-group" role="radiogroup" aria-label={props.ariaLabel}>
      {props.options.map((opt) => {
        const active = !props.editing && props.value === opt.value;
        return (
          <label key={opt.value} class={'ds-seg-item' + (active ? ' active' : '')}>
            <input
              type="radio"
              class="ds-sr-only"
              name={props.name}
              value={String(opt.value)}
              checked={active}
              onChange={() => props.onSelectPreset(opt.value)}
            />
            <span>{opt.label}</span>
          </label>
        );
      })}

      {props.editing ? (
        <span class="ds-seg-item active cc-seg-custom-editing">
          <input
            ref={props.inputRef}
            type="text"
            inputMode="numeric"
            class="cc-seg-inline-input cc-seg-inline-input-mm"
            aria-label={props.inputAriaLabel}
            placeholder={String(props.placeholder)}
            value={props.editText}
            onInput={(e) =>
              props.onEditText(
                (e.target as HTMLInputElement).value.replace(/[^\d]/g, '').slice(0, props.maxDigits),
              )
            }
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                props.onCommitCustom();
              } else if (e.key === 'Escape') {
                e.preventDefault();
                e.stopPropagation();
                props.onCancelCustom();
              }
            }}
            onBlur={props.onCommitCustom}
          />
          <span class="cc-seg-inline-unit" aria-hidden="true">
            {props.unitLabel}
          </span>
        </span>
      ) : (
        <button
          type="button"
          role="radio"
          aria-checked={props.isCustom}
          class={
            'ds-seg-item cc-seg-custom-btn' + (props.isCustom ? ' active is-custom-value' : '')
          }
          onClick={props.onStartCustom}
          title={props.customAriaLabel}
        >
          <span class="cc-seg-custom-label">
            {props.isCustom ? props.customDisplayLabel : props.customButtonLabel}
          </span>
        </button>
      )}
    </div>
  );
}

const STANDARD_THRESHOLD_PRESETS = [0.80, 0.88, 0.92] as const;
const MIN_STANDARD_PCT = 50;
const MAX_STANDARD_PCT = 95;
const MAX_PRECOMPACT_LIMIT_PCT = 99;
const MIN_PRECOMPACT_MAX_WAIT_SECS = 0;
const MAX_PRECOMPACT_MAX_WAIT_SECS = 180;
const MIN_COMPACTION_SUMMARY_TIMEOUT_SECS = 60;
const MAX_COMPACTION_SUMMARY_TIMEOUT_SECS = 1800;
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
    a.compaction_summary_timeout_secs === b.compaction_summary_timeout_secs &&
    Math.abs(a.fresh_keep_ratio - b.fresh_keep_ratio) < 0.001 &&
    a.image_clean_scope === b.image_clean_scope &&
    a.max_single_request_images === b.max_single_request_images &&
    a.max_history_images === b.max_history_images &&
    a.max_history_image_mb === b.max_history_image_mb &&
    a.image_compression_mode === b.image_compression_mode
  );
}

export function ContextCompactionSettingsPane({
  onRegisterDirtyCheck,
}: ContextCompactionSettingsPaneProps) {
  const { t } = useSettings();
  const [subTab, setSubTab] = useState<ContextSettingsSubTab>('strategy');
  const [draft, setDraft] = useState<ContextCompactionSettings>(() => ({
    ...DEFAULT_CONTEXT_COMPACTION_SETTINGS,
  }));
  const [savedSnapshot, setSavedSnapshot] = useState<ContextCompactionSettings>(() => ({
    ...DEFAULT_CONTEXT_COMPACTION_SETTINGS,
  }));
  const [editingMmField, setEditingMmField] = useState<MultimodalCustomField | null>(null);
  const [mmCustomText, setMmCustomText] = useState('');
  const mmCustomInputRef = useRef<HTMLInputElement>(null);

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
  const [compactionSummaryTimeoutText, setCompactionSummaryTimeoutText] = useState(
    String(DEFAULT_CONTEXT_COMPACTION_SETTINGS.compaction_summary_timeout_secs),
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
    setEditingMmField(null);
    setMmCustomText('');
    setLeadCustomText('');
    setMaxThresholdText(String(Math.round(res.precompact_max_threshold * 100)));
    setPrecompactMaxWaitText(String(res.precompact_max_wait_secs));
    setCompactionSummaryTimeoutText(String(res.compaction_summary_timeout_secs));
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

      const parsedSummaryTimeout = Number.parseInt(compactionSummaryTimeoutText.trim(), 10);
      const normalizedSummaryTimeoutSecs = Number.isFinite(parsedSummaryTimeout)
        ? Math.min(
            MAX_COMPACTION_SUMMARY_TIMEOUT_SECS,
            Math.max(MIN_COMPACTION_SUMMARY_TIMEOUT_SECS, parsedSummaryTimeout),
          )
        : Math.min(
            MAX_COMPACTION_SUMMARY_TIMEOUT_SECS,
            Math.max(
              MIN_COMPACTION_SUMMARY_TIMEOUT_SECS,
              Math.round(draft.compaction_summary_timeout_secs),
            ),
          );
      setCompactionSummaryTimeoutText(String(normalizedSummaryTimeoutSecs));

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

      let resolvedMaxSingleImages = draft.max_single_request_images;
      let resolvedMaxHistoryImages = draft.max_history_images;
      let resolvedMaxHistoryMb = draft.max_history_image_mb;
      if (editingMmField) {
        const parsedMm = Number.parseInt(mmCustomText.trim(), 10);
        const targetField = editingMmField;
        setEditingMmField(null);
        setMmCustomText('');
        if (Number.isFinite(parsedMm)) {
          const clampedMm = clampMmCustom(targetField, parsedMm);
          if (targetField === 'singleImages') resolvedMaxSingleImages = clampedMm;
          else if (targetField === 'historyImages') resolvedMaxHistoryImages = clampedMm;
          else resolvedMaxHistoryMb = clampedMm;
        }
      }

      const saved = await postContextCompactionSettings({
        ...draft,
        compact_threshold: resolvedThreshold,
        precompact_lead_tokens: resolvedLead,
        precompact_max_threshold: normalizedMax,
        precompact_max_wait_secs: normalizedMaxWaitSecs,
        compaction_summary_timeout_secs: normalizedSummaryTimeoutSecs,
        fresh_keep_ratio: normalizedFresh,
        max_single_request_images: resolvedMaxSingleImages,
        max_history_images: resolvedMaxHistoryImages,
        max_history_image_mb: resolvedMaxHistoryMb,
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
    setEditingMmField(null);
    setMmCustomText('');
    setLeadCustomText('');
    setMaxThresholdText(
      String(Math.round(DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_max_threshold * 100)),
    );
    setPrecompactMaxWaitText(
      String(DEFAULT_CONTEXT_COMPACTION_SETTINGS.precompact_max_wait_secs),
    );
    setCompactionSummaryTimeoutText(
      String(DEFAULT_CONTEXT_COMPACTION_SETTINGS.compaction_summary_timeout_secs),
    );
    setFreshKeepText(
      String(Math.round(DEFAULT_CONTEXT_COMPACTION_SETTINGS.fresh_keep_ratio * 100)),
    );
  };

  const selectMmPreset = (field: MultimodalCustomField, val: number) => {
    if (editingMmField === field) {
      setEditingMmField(null);
      setMmCustomText('');
    }
    updateDraft(MM_CUSTOM_SPECS[field].key, val);
  };

  const startEditingMmCustom = (field: MultimodalCustomField) => {
    const spec = MM_CUSTOM_SPECS[field];
    const current = draft[spec.key];
    const initial = current > 0 ? current : spec.defaultCustom;
    setMmCustomText(String(initial));
    setEditingMmField(field);
    window.requestAnimationFrame(() => {
      mmCustomInputRef.current?.focus();
      mmCustomInputRef.current?.select();
    });
  };

  const commitMmCustom = (field: MultimodalCustomField) => {
    const parsed = Number.parseInt(mmCustomText.trim(), 10);
    setEditingMmField((prev) => (prev === field ? null : prev));
    if (!Number.isFinite(parsed)) return;
    updateDraft(MM_CUSTOM_SPECS[field].key, clampMmCustom(field, parsed));
  };

  const cancelMmCustom = () => {
    setEditingMmField(null);
  };

  const handleSubTabChange = (nextTab: ContextSettingsSubTab) => {
    if (nextTab === subTab) return;
    if (editingStandardCustom) commitStandardCustom();
    if (editingLeadCustom) commitLeadCustom();
    if (editingMmField) commitMmCustom(editingMmField);
    setSubTab(nextTab);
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

  const handleCompactionSummaryTimeoutInput = (raw: string) => {
    const digits = raw.replace(/[^\d]/g, '').slice(0, 4);
    setCompactionSummaryTimeoutText(digits);
    const parsed = Number.parseInt(digits, 10);
    if (
      Number.isFinite(parsed) &&
      parsed >= MIN_COMPACTION_SUMMARY_TIMEOUT_SECS &&
      parsed <= MAX_COMPACTION_SUMMARY_TIMEOUT_SECS
    ) {
      updateDraft('compaction_summary_timeout_secs', parsed);
    }
  };

  const commitCompactionSummaryTimeout = () => {
    const parsed = Number.parseInt(compactionSummaryTimeoutText.trim(), 10);
    const clamped = Number.isFinite(parsed)
      ? Math.min(
          MAX_COMPACTION_SUMMARY_TIMEOUT_SECS,
          Math.max(MIN_COMPACTION_SUMMARY_TIMEOUT_SECS, parsed),
        )
      : draft.compaction_summary_timeout_secs;
    setCompactionSummaryTimeoutText(String(clamped));
    updateDraft('compaction_summary_timeout_secs', clamped);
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

  const setImageCleanScope = (scope: ImageCleanScope) => {
    updateDraft('image_clean_scope', scope);
  };

  const setImageCompressionMode = (mode: ImageCompressionMode) => {
    updateDraft('image_compression_mode', mode);
  };

  const isSingleImagesCustom = !MAX_SINGLE_REQUEST_IMAGES_PRESETS.some(
    (p) => p === draft.max_single_request_images,
  );
  const isHistoryImagesCustom = !MAX_HISTORY_IMAGES_PRESETS.some(
    (p) => p === draft.max_history_images,
  );
  const isHistoryMbCustom = !MAX_HISTORY_IMAGE_MB_PRESETS.some(
    (p) => p === draft.max_history_image_mb,
  );

  return (
    <div class="system-settings-pane ds-settings-pane cc-settings-pane">
      {/* 顶部标题与子菜单切换 + 操作栏 */}
      <div class="ds-pane-header">
        <div class="cc-header-left">
          <h4 class="system-settings-pane-title">
            {t('settings.tabContext')}
          </h4>
          <div
            class="settings-v2-seg-group cc-subtab-group"
            role="tablist"
            aria-label={t('settings.tabContext')}
          >
            <button
              type="button"
              role="tab"
              aria-selected={subTab === 'strategy'}
              class={'settings-v2-seg-btn' + (subTab === 'strategy' ? ' active' : '')}
              onClick={() => handleSubTabChange('strategy')}
            >
              {t('settings.contextSubTabStrategy')}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={subTab === 'multimodal'}
              class={'settings-v2-seg-btn' + (subTab === 'multimodal' ? ' active' : '')}
              onClick={() => handleSubTabChange('multimodal')}
            >
              {t('settings.contextSubTabMultimodal')}
            </button>
          </div>
        </div>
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

      {subTab === 'strategy' ? (
        <>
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

        {/* 压缩摘要总超时：600 S */}
        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.contextSummaryTimeoutTitle')}</span>
            <span class="ds-setting-desc">{t('settings.contextSummaryTimeoutDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <label class="cc-underline-field">
              <input
                type="text"
                inputMode="numeric"
                class="cc-underline-input"
                aria-label={t('settings.contextSummaryTimeoutAria')}
                value={compactionSummaryTimeoutText}
                onFocus={(e) => (e.target as HTMLInputElement).select()}
                onInput={(e) =>
                  handleCompactionSummaryTimeoutInput((e.target as HTMLInputElement).value)
                }
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    commitCompactionSummaryTimeout();
                    (e.target as HTMLInputElement).blur();
                  }
                }}
                onBlur={commitCompactionSummaryTimeout}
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
        </>
      ) : (
        <>
          {/* 多模态历史保鲜与单次请求上限控制 */}
          <div class="cc-strategy-banner is-precompute">
            <span class="cc-strategy-dot" aria-hidden="true" />
            <span class="cc-strategy-banner-text">{t('settings.mmOverviewBanner')}</span>
          </div>

          <div class="ds-settings-list">
            {/* 1. 历史清理范围：工具图 | 工具图+用户图 */}
            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.mmCleanScopeTitle')}</span>
                <span class="ds-setting-desc">{t('settings.mmCleanScopeDesc')}</span>
              </div>
              <div class="ds-setting-control">
                <div
                  class="ds-seg-group"
                  role="radiogroup"
                  aria-label={t('settings.mmCleanScopeTitle')}
                >
                  <label
                    class={
                      'ds-seg-item' + (draft.image_clean_scope === 'synthetic_only' ? ' active' : '')
                    }
                  >
                    <input
                      type="radio"
                      class="ds-sr-only"
                      name="image_clean_scope"
                      value="synthetic_only"
                      checked={draft.image_clean_scope === 'synthetic_only'}
                      onChange={() => setImageCleanScope('synthetic_only')}
                    />
                    <span>{t('settings.mmCleanScopeTools')}</span>
                  </label>
                  <label
                    class={'ds-seg-item' + (draft.image_clean_scope === 'all' ? ' active' : '')}
                  >
                    <input
                      type="radio"
                      class="ds-sr-only"
                      name="image_clean_scope"
                      value="all"
                      checked={draft.image_clean_scope === 'all'}
                      onChange={() => setImageCleanScope('all')}
                    />
                    <span>{t('settings.mmCleanScopeAll')}</span>
                  </label>
                </div>
              </div>
            </div>

            {/* 3. 单次请求最大图片张数：10 张 | 20 张 | 自定义 */}
            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.mmSingleMaxImagesTitle')}</span>
                <span class="ds-setting-desc">{t('settings.mmSingleMaxImagesDesc')}</span>
              </div>
              <div class="ds-setting-control">
                <MultimodalPresetControl
                  name="max_single_request_images"
                  ariaLabel={t('settings.mmSingleMaxImagesTitle')}
                  options={[
                    { value: 10, label: t('settings.mmImagesCountPreset', { n: '10' }) },
                    { value: 20, label: t('settings.mmImagesCountPreset', { n: '20' }) },
                  ]}
                  value={draft.max_single_request_images}
                  isCustom={isSingleImagesCustom}
                  customDisplayLabel={t('settings.mmImagesCountPreset', {
                    n: String(draft.max_single_request_images),
                  })}
                  customButtonLabel={t('settings.contextThresholdCustom')}
                  customAriaLabel={t('settings.mmSingleMaxImagesCustomAria')}
                  inputAriaLabel={t('settings.mmSingleMaxImagesInputAria')}
                  unitLabel={t('settings.mmUnitImages')}
                  placeholder={MM_CUSTOM_SPECS.singleImages.defaultCustom}
                  maxDigits={MM_CUSTOM_SPECS.singleImages.maxDigits}
                  editing={editingMmField === 'singleImages'}
                  editText={mmCustomText}
                  inputRef={mmCustomInputRef}
                  onSelectPreset={(v) => selectMmPreset('singleImages', v)}
                  onStartCustom={() => startEditingMmCustom('singleImages')}
                  onEditText={setMmCustomText}
                  onCommitCustom={() => commitMmCustom('singleImages')}
                  onCancelCustom={cancelMmCustom}
                />
              </div>
            </div>

            {/* 4. 历史最大图片张数：不限 | 20 张 | 自定义 */}
            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.mmHistoryMaxImagesTitle')}</span>
                <span class="ds-setting-desc">{t('settings.mmHistoryMaxImagesDesc')}</span>
              </div>
              <div class="ds-setting-control">
                <MultimodalPresetControl
                  name="max_history_images"
                  ariaLabel={t('settings.mmHistoryMaxImagesTitle')}
                  options={[
                    { value: 0, label: t('settings.mmUnlimited') },
                    { value: 20, label: t('settings.mmImagesCountPreset', { n: '20' }) },
                  ]}
                  value={draft.max_history_images}
                  isCustom={isHistoryImagesCustom}
                  customDisplayLabel={t('settings.mmImagesCountPreset', {
                    n: String(draft.max_history_images),
                  })}
                  customButtonLabel={t('settings.contextThresholdCustom')}
                  customAriaLabel={t('settings.mmHistoryMaxImagesCustomAria')}
                  inputAriaLabel={t('settings.mmHistoryMaxImagesInputAria')}
                  unitLabel={t('settings.mmUnitImages')}
                  placeholder={MM_CUSTOM_SPECS.historyImages.defaultCustom}
                  maxDigits={MM_CUSTOM_SPECS.historyImages.maxDigits}
                  editing={editingMmField === 'historyImages'}
                  editText={mmCustomText}
                  inputRef={mmCustomInputRef}
                  onSelectPreset={(v) => selectMmPreset('historyImages', v)}
                  onStartCustom={() => startEditingMmCustom('historyImages')}
                  onEditText={setMmCustomText}
                  onCommitCustom={() => commitMmCustom('historyImages')}
                  onCancelCustom={cancelMmCustom}
                />
              </div>
            </div>

            {/* 5. 历史累积图片内存上限：32 MB | 64 MB | 不限 | 自定义 */}
            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.mmHistoryMaxMemoryTitle')}</span>
                <span class="ds-setting-desc">{t('settings.mmHistoryMaxMemoryDesc')}</span>
              </div>
              <div class="ds-setting-control">
                <MultimodalPresetControl
                  name="max_history_image_mb"
                  ariaLabel={t('settings.mmHistoryMaxMemoryTitle')}
                  options={[
                    { value: 32, label: t('settings.mmHistoryMaxMemoryPreset', { n: '32' }) },
                    { value: 64, label: t('settings.mmHistoryMaxMemoryPreset', { n: '64' }) },
                    { value: 0, label: t('settings.mmUnlimited') },
                  ]}
                  value={draft.max_history_image_mb}
                  isCustom={isHistoryMbCustom}
                  customDisplayLabel={t('settings.mmHistoryMaxMemoryPreset', {
                    n: String(draft.max_history_image_mb),
                  })}
                  customButtonLabel={t('settings.contextThresholdCustom')}
                  customAriaLabel={t('settings.mmHistoryMaxMemoryCustomAria')}
                  inputAriaLabel={t('settings.mmHistoryMaxMemoryInputAria')}
                  unitLabel={t('settings.mmUnitMb')}
                  placeholder={MM_CUSTOM_SPECS.historyMb.defaultCustom}
                  maxDigits={MM_CUSTOM_SPECS.historyMb.maxDigits}
                  editing={editingMmField === 'historyMb'}
                  editText={mmCustomText}
                  inputRef={mmCustomInputRef}
                  onSelectPreset={(v) => selectMmPreset('historyMb', v)}
                  onStartCustom={() => startEditingMmCustom('historyMb')}
                  onEditText={setMmCustomText}
                  onCommitCustom={() => commitMmCustom('historyMb')}
                  onCancelCustom={cancelMmCustom}
                />
              </div>
            </div>

            {/* 6. 图片压缩：自动 | 不压缩 */}
            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.mmImageCompressTitle')}</span>
                <span class="ds-setting-desc">{t('settings.mmImageCompressDesc')}</span>
              </div>
              <div class="ds-setting-control">
                <div
                  class="ds-seg-group"
                  role="radiogroup"
                  aria-label={t('settings.mmImageCompressTitle')}
                >
                  <label
                    class={
                      'ds-seg-item' + (draft.image_compression_mode === 'auto' ? ' active' : '')
                    }
                  >
                    <input
                      type="radio"
                      class="ds-sr-only"
                      name="image_compression_mode"
                      value="auto"
                      checked={draft.image_compression_mode === 'auto'}
                      onChange={() => setImageCompressionMode('auto')}
                    />
                    <span>{t('settings.mmImageCompressAuto')}</span>
                  </label>
                  <label
                    class={
                      'ds-seg-item' + (draft.image_compression_mode === 'none' ? ' active' : '')
                    }
                  >
                    <input
                      type="radio"
                      class="ds-sr-only"
                      name="image_compression_mode"
                      value="none"
                      checked={draft.image_compression_mode === 'none'}
                      onChange={() => setImageCompressionMode('none')}
                    />
                    <span>{t('settings.mmImageCompressOff')}</span>
                  </label>
                </div>
              </div>
            </div>
          </div>
        </>
      )}
    </div>
  );
}
