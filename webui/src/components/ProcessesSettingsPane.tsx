import { useCallback, useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Check, ChevronDown, X } from 'lucide-react';
import {
  DEFAULT_RUNTIME_SETTINGS,
  getRuntimeSettings,
  postRuntimeSettings,
  type RuntimeSettingsConfig,
  type WebSearchProviderMode,
} from '../api';
import { useSettings } from '../settings';
import { SettingsPaneHeader } from './SettingsPaneHeader';
import { SettingsNumberInput } from './SettingsControls';

export interface ProcessesSettingsPaneProps {
  onRegisterDirtyCheck?: (fn: () => boolean) => void;
}

function normalizeWakeupLadder(ladder: [number, number, number]): [number, number, number] {
  const clamp = (v: number) => Math.min(270, Math.max(1, Math.round(Number.isFinite(v) ? v : 1)));
  const next: [number, number, number] = [clamp(ladder[0]), clamp(ladder[1]), clamp(ladder[2])];
  if (next[1] < next[0]) next[1] = next[0];
  if (next[2] < next[1]) next[2] = next[1];
  return next;
}

function cloneRuntime(src: RuntimeSettingsConfig): RuntimeSettingsConfig {
  return {
    bash: {
      ...src.bash,
      wakeup_ladder_secs: [...(src.bash.wakeup_ladder_secs ?? DEFAULT_RUNTIME_SETTINGS.bash.wakeup_ladder_secs)] as [number, number, number],
      pty_pulse_interval_secs:
        src.bash.pty_pulse_interval_secs ?? DEFAULT_RUNTIME_SETTINGS.bash.pty_pulse_interval_secs,
    },
    tool_timeouts: { ...src.tool_timeouts },
    mcp_session_idle_ttl_secs: src.mcp_session_idle_ttl_secs,
    mcp_initial_connect_wait_secs: Math.max(
      20,
      src.mcp_initial_connect_wait_secs ?? DEFAULT_RUNTIME_SETTINGS.mcp_initial_connect_wait_secs,
    ),
    coding: { ...src.coding },
    subagent: { ...src.subagent },
    tool_output_no_fold_tools: [...src.tool_output_no_fold_tools],
    web_search: { ...src.web_search },
  };
}

function runtimeEqual(a: RuntimeSettingsConfig, b: RuntimeSettingsConfig): boolean {
  if (
    a.bash.max_timeout_secs !== b.bash.max_timeout_secs ||
    a.bash.pty_pulse_interval_secs !== b.bash.pty_pulse_interval_secs ||
    a.bash.wakeup_ladder_secs.length !== b.bash.wakeup_ladder_secs.length ||
    a.bash.wakeup_ladder_secs.some((v, i) => v !== b.bash.wakeup_ladder_secs[i]) ||
    a.tool_timeouts.web_request_secs !== b.tool_timeouts.web_request_secs ||
    a.tool_timeouts.mcp_secs !== b.tool_timeouts.mcp_secs ||
    a.mcp_session_idle_ttl_secs !== b.mcp_session_idle_ttl_secs ||
    a.mcp_initial_connect_wait_secs !== b.mcp_initial_connect_wait_secs ||
    a.coding.connect_timeout_secs !== b.coding.connect_timeout_secs ||
    a.coding.open_timeout_secs !== b.coding.open_timeout_secs ||
    a.coding.ttft_secs !== b.coding.ttft_secs ||
    a.coding.transition_secs !== b.coding.transition_secs ||
    a.coding.streaming_sliding_secs !== b.coding.streaming_sliding_secs ||
    a.coding.first_token_timeout_retries !== b.coding.first_token_timeout_retries ||
    a.subagent.max_rounds !== b.subagent.max_rounds ||
    a.web_search.provider !== b.web_search.provider ||
    a.tool_output_no_fold_tools.length !== b.tool_output_no_fold_tools.length
  ) {
    return false;
  }
  return a.tool_output_no_fold_tools.every((v, i) => v === b.tool_output_no_fold_tools[i]);
}

const BASH_MAX_PRESETS = [
  { secs: 1800, label: '30m' },
  { secs: 3600, label: '60m' },
] as const;

interface MinutesPresetOption {
  readonly secs: number;
  readonly label: string;
}

/** 纯胶囊内原地编辑的分钟数预设控件（与上下文与压缩胶囊样式一致：点击自定义原地输入分钟数） */
function MinutesPresetControl({
  name,
  ariaLabel,
  valueSecs,
  minCustomMins,
  maxCustomMins,
  defaultCustomMins,
  presets,
  customLabel,
  customAriaLabel,
  resetToken,
  onChangeSecs,
}: {
  name: string;
  ariaLabel: string;
  valueSecs: number;
  minCustomMins: number;
  maxCustomMins: number;
  defaultCustomMins: number;
  presets: readonly MinutesPresetOption[];
  customLabel: string;
  customAriaLabel: string;
  resetToken: number;
  onChangeSecs: (nextSecs: number) => void;
}) {
  const inputRef = useRef<HTMLInputElement>(null);
  const [editing, setEditing] = useState(false);
  const [editText, setEditText] = useState('');

  useEffect(() => {
    setEditing(false);
    setEditText('');
  }, [resetToken]);

  const matchesPreset = presets.some((p) => p.secs === valueSecs);
  const isCustom = !matchesPreset;
  const customMins =
    valueSecs <= 0
      ? defaultCustomMins
      : Math.max(minCustomMins, Math.min(maxCustomMins, Math.round(valueSecs / 60)));

  const startEditing = () => {
    setEditText(isCustom ? String(customMins) : '');
    setEditing(true);
    window.requestAnimationFrame(() => {
      inputRef.current?.focus();
      inputRef.current?.select();
    });
  };

  const commitEditing = () => {
    const parsed = Number.parseInt(editText.trim(), 10);
    setEditing(false);
    if (!Number.isFinite(parsed)) return;
    const clamped = Math.min(maxCustomMins, Math.max(minCustomMins, parsed));
    onChangeSecs(clamped * 60);
  };

  return (
    <div class="ds-setting-control">
      <div class="ds-seg-group" role="radiogroup" aria-label={ariaLabel}>
        {presets.map((p) => {
          const active = !editing && valueSecs === p.secs;
          return (
            <label key={p.secs} class={'ds-seg-item' + (active ? ' active' : '')}>
              <input
                type="radio"
                class="ds-sr-only"
                name={name}
                value={p.secs}
                checked={active}
                onChange={() => {
                  setEditing(false);
                  onChangeSecs(p.secs);
                }}
              />
              <span>{p.label}</span>
            </label>
          );
        })}

        {editing ? (
          <span class="ds-seg-item active cc-seg-custom-editing">
            <input
              ref={inputRef}
              type="text"
              inputMode="numeric"
              class="cc-seg-inline-input cc-seg-inline-input-mm"
              aria-label={customAriaLabel}
              placeholder={String(defaultCustomMins)}
              value={editText}
              onInput={(e) =>
                setEditText((e.target as HTMLInputElement).value.replace(/[^\d]/g, '').slice(0, 4))
              }
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  commitEditing();
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  e.stopPropagation();
                  setEditing(false);
                }
              }}
              onBlur={commitEditing}
            />
            <span class="cc-seg-inline-unit" aria-hidden="true">
              m
            </span>
          </span>
        ) : (
          <button
            type="button"
            role="radio"
            aria-checked={isCustom}
            class={'ds-seg-item cc-seg-custom-btn' + (isCustom ? ' active is-custom-value' : '')}
            title={customAriaLabel}
            onClick={startEditing}
          >
            <span class="cc-seg-custom-label">
              {isCustom ? `${customMins}m` : customLabel}
            </span>
          </button>
        )}
      </div>
    </div>
  );
}

/** 内置工具真实注册清单（与 Rust capabilities `Tool::name` 严格一致） */
const BUILTIN_NO_FOLD_TOOLS = [
  'code_explore',
  'web_search',
  'web_fetch',
  'read',
  'grep',
  'glob',
  'run_command',
  'edit',
  'write',
  'task_ctl',
  'todo_write',
  'use_skill',
  'task',
  'request_user_input',
  'jeikcode_config',
  'recall',
  'report_finding',
] as const;

/** 支持内置工具下拉检索（点一下或回车直接添加）与手写自定义/MCP 工具名的选择器 */
function NoFoldToolPicker({
  selectedTools,
  placeholder,
  addLabel,
  onAddTool,
}: {
  selectedTools: readonly string[];
  placeholder: string;
  addLabel: string;
  onAddTool: (name: string) => void;
}) {
  const [query, setQuery] = useState('');
  const [open, setOpen] = useState(false);
  const [highlightIdx, setHighlightIdx] = useState(0);
  const rootRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const filteredTools = useMemo(() => {
    const q = query.trim().toLowerCase();
    return BUILTIN_NO_FOLD_TOOLS.filter((name) => !q || name.toLowerCase().includes(q));
  }, [query]);

  useEffect(() => {
    setHighlightIdx(0);
  }, [query, open]);

  useEffect(() => {
    if (!open) return;
    requestAnimationFrame(() => {
      menuRef.current?.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    });
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open]);

  const commitName = (raw: string) => {
    const clean = raw.trim();
    if (!clean) return;
    onAddTool(clean);
    setQuery('');
  };

  const handleEnter = () => {
    const trimmed = query.trim();
    if (open && filteredTools.length > 0 && (trimmed === '' || filteredTools[highlightIdx])) {
      const target = trimmed
        ? filteredTools.find((n) => n === trimmed) ?? filteredTools[highlightIdx] ?? trimmed
        : filteredTools[highlightIdx];
      if (target) {
        commitName(target);
        return;
      }
    }
    if (trimmed) commitName(trimmed);
  };

  return (
    <div class="cfg-tool-picker" ref={rootRef}>
      <div class="cfg-chip-input-row">
        <div class="cfg-tool-combobox">
          <input
            ref={inputRef}
            type="text"
            role="combobox"
            aria-expanded={open}
            aria-autocomplete="list"
            class="cfg-text-input cfg-chip-input cfg-tool-picker-input"
            placeholder={placeholder}
            value={query}
            onFocus={() => setOpen(true)}
            onInput={(e) => {
              setQuery((e.target as HTMLInputElement).value);
              if (!open) setOpen(true);
            }}
            onKeyDown={(e) => {
              if (e.key === 'ArrowDown') {
                e.preventDefault();
                if (!open) setOpen(true);
                else if (filteredTools.length > 0) {
                  setHighlightIdx((i) => (i + 1) % filteredTools.length);
                }
              } else if (e.key === 'ArrowUp') {
                e.preventDefault();
                if (open && filteredTools.length > 0) {
                  setHighlightIdx((i) => (i - 1 + filteredTools.length) % filteredTools.length);
                }
              } else if (e.key === 'Enter') {
                e.preventDefault();
                handleEnter();
              }
            }}
          />
          <button
            type="button"
            class="cfg-tool-picker-toggle"
            aria-label={addLabel}
            tabIndex={-1}
            onClick={() => {
              setOpen((prev) => {
                const next = !prev;
                if (next) inputRef.current?.focus();
                return next;
              });
            }}
          >
            <ChevronDown size={13} strokeWidth={2} class={open ? 'is-open' : ''} aria-hidden="true" />
          </button>
        </div>
        <button
          type="button"
          class="btn btn-ghost cfg-chip-add-btn"
          onClick={handleEnter}
        >
          {addLabel}
        </button>
      </div>

      {open && filteredTools.length > 0 && (
        <div class="cfg-tool-picker-menu" ref={menuRef} role="listbox">
          {filteredTools.map((toolName, idx) => {
            const added = selectedTools.includes(toolName);
            const active = idx === highlightIdx;
            return (
              <button
                key={toolName}
                type="button"
                role="option"
                aria-selected={added}
                class={
                  'cfg-tool-picker-item' +
                  (active ? ' is-highlighted' : '') +
                  (added ? ' is-added' : '')
                }
                onMouseEnter={() => setHighlightIdx(idx)}
                onMouseDown={(e) => {
                  e.preventDefault();
                  commitName(toolName);
                }}
              >
                <span class="cfg-tool-picker-name">{toolName}</span>
                {added && <Check size={12} strokeWidth={2.2} class="cfg-tool-picker-check" aria-hidden="true" />}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

export function ProcessesSettingsPane({ onRegisterDirtyCheck }: ProcessesSettingsPaneProps) {
  const { t } = useSettings();
  const [draft, setDraft] = useState<RuntimeSettingsConfig>(() =>
    cloneRuntime(DEFAULT_RUNTIME_SETTINGS),
  );
  const [baseline, setBaseline] = useState<RuntimeSettingsConfig>(() =>
    cloneRuntime(DEFAULT_RUNTIME_SETTINGS),
  );
  const [exaKeyInput, setExaKeyInput] = useState('');
  const [clearExaKey, setClearExaKey] = useState(false);
  const [resetToken, setResetToken] = useState(0);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [savedSuccess, setSavedSuccess] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

  const dirty = useMemo(
    () => !runtimeEqual(draft, baseline) || exaKeyInput.trim().length > 0 || clearExaKey,
    [draft, baseline, exaKeyInput, clearExaKey],
  );
  const dirtyRef = useRef(false);
  dirtyRef.current = dirty;

  useEffect(() => {
    onRegisterDirtyCheck?.(() => dirtyRef.current);
  }, [onRegisterDirtyCheck]);

  useEffect(() => {
    let cancelled = false;
    const load = () => {
      getRuntimeSettings()
        .then((res) => {
          if (cancelled || dirtyRef.current) return;
          setDraft(cloneRuntime(res));
          setBaseline(cloneRuntime(res));
          setExaKeyInput('');
          setClearExaKey(false);
        })
        .catch(() => {})
        .finally(() => {
          if (!cancelled) setLoading(false);
        });
    };
    load();
    window.addEventListener('jeikcode:config-reloaded', load);
    return () => {
      cancelled = true;
      window.removeEventListener('jeikcode:config-reloaded', load);
    };
  }, []);

  const isAtDefaults = useMemo(
    () =>
      runtimeEqual(draft, DEFAULT_RUNTIME_SETTINGS) &&
      !draft.web_search.has_api_key &&
      exaKeyInput.trim().length === 0 &&
      !clearExaKey,
    [draft, exaKeyInput, clearExaKey],
  );

  const handleResetDefaults = useCallback(() => {
    setDraft(cloneRuntime(DEFAULT_RUNTIME_SETTINGS));
    setExaKeyInput('');
    setClearExaKey(baseline.web_search.has_api_key);
    setResetToken((n) => n + 1);
    setSavedSuccess(false);
    setSaveError(null);
  }, [baseline.web_search.has_api_key]);

  const handleSave = useCallback(async () => {
    if (saving) return;
    setSaving(true);
    setSavedSuccess(false);
    setSaveError(null);
    try {
      const trimmedKey = exaKeyInput.trim();
      const saved = await postRuntimeSettings({
        bash: draft.bash,
        tool_timeouts: draft.tool_timeouts,
        mcp_session_idle_ttl_secs: draft.mcp_session_idle_ttl_secs,
        mcp_initial_connect_wait_secs: Math.max(20, draft.mcp_initial_connect_wait_secs),
        coding: draft.coding,
        subagent: draft.subagent,
        tool_output_no_fold_tools: draft.tool_output_no_fold_tools,
        web_search: {
          provider: draft.web_search.provider,
          ...(trimmedKey ? { api_key: trimmedKey } : {}),
          ...(clearExaKey && !trimmedKey ? { clear_api_key: true } : {}),
        },
      });
      setDraft(cloneRuntime(saved));
      setBaseline(cloneRuntime(saved));
      setExaKeyInput('');
      setClearExaKey(false);
      setSavedSuccess(true);
      window.setTimeout(() => setSavedSuccess(false), 2000);
    } catch (err) {
      setSaveError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }, [saving, draft, exaKeyInput, clearExaKey]);

  const addNoFoldTool = (rawName: string) => {
    const clean = rawName.trim();
    if (!clean) return;
    setDraft((prev) => {
      if (prev.tool_output_no_fold_tools.includes(clean)) return prev;
      return {
        ...prev,
        tool_output_no_fold_tools: [...prev.tool_output_no_fold_tools, clean],
      };
    });
  };

  const removeNoFoldTool = (name: string) => {
    setDraft((prev) => ({
      ...prev,
      tool_output_no_fold_tools: prev.tool_output_no_fold_tools.filter((x) => x !== name),
    }));
  };

  return (
    <div class="system-settings-pane ds-settings-pane cc-settings-pane">
      <SettingsPaneHeader
        title={t('settings.tabProcesses')}
        loading={loading}
        saving={saving}
        savedSuccess={savedSuccess}
        saveError={saveError}
        dirty={dirty}
        isAtDefaults={isAtDefaults}
        onResetDefaults={handleResetDefaults}
        onSave={handleSave}
      />

      <div class="ds-settings-list">
        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procStreamConnectTitle')}</span>
            <span class="ds-setting-desc">{t('settings.procStreamConnectDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <SettingsNumberInput
              value={draft.coding.connect_timeout_secs}
              min={1}
              max={300}
              unit="s"
              ariaLabel={t('settings.procStreamConnectTitle')}
              onCommit={(v) =>
                setDraft((prev) => ({
                  ...prev,
                  coding: { ...prev.coding, connect_timeout_secs: v },
                }))
              }
            />
          </div>
        </div>

        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procWebSearchProviderTitle')}</span>
            <span class="ds-setting-desc">{t('settings.procWebSearchProviderDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <div class="ds-seg-group" role="radiogroup" aria-label={t('settings.procWebSearchProviderTitle')}>
              {(['exa', 'duckduckgo'] as const).map((provider: WebSearchProviderMode) => {
                const active = draft.web_search.provider === provider;
                return (
                  <label key={provider} class={'ds-seg-item' + (active ? ' active' : '')}>
                    <input
                      type="radio"
                      class="ds-sr-only"
                      name="web_search_provider"
                      value={provider}
                      checked={active}
                      onChange={() =>
                        setDraft((prev) => ({
                          ...prev,
                          web_search: { ...prev.web_search, provider },
                        }))
                      }
                    />
                    <span>{provider === 'exa' ? 'Exa' : 'DuckDuckGo'}</span>
                  </label>
                );
              })}
            </div>
          </div>
        </div>

        {draft.web_search.provider === 'exa' && (
          <div class="ds-setting-row">
            <div class="ds-setting-info">
              <span class="ds-setting-title">{t('settings.procWebSearchApiKeyTitle')}</span>
              <span class="ds-setting-desc">{t('settings.procWebSearchApiKeyDesc')}</span>
            </div>
            <div class="ds-setting-control cfg-control-pair">
              <input
                type="password"
                class="cfg-text-input cfg-input-md"
                aria-label={t('settings.procWebSearchApiKeyTitle')}
                placeholder={
                  draft.web_search.has_api_key && !clearExaKey
                    ? t('settings.cfgSecretConfiguredMask')
                    : t('settings.procWebSearchApiKeyPlaceholder')
                }
                value={exaKeyInput}
                onInput={(e) => {
                  setExaKeyInput((e.target as HTMLInputElement).value);
                  setClearExaKey(false);
                }}
              />
              {draft.web_search.has_api_key && !clearExaKey && (
                <button
                  type="button"
                  class="btn btn-ghost cfg-clear-btn"
                  onClick={() => {
                    setClearExaKey(true);
                    setExaKeyInput('');
                  }}
                >
                  {t('settings.cfgClear')}
                </button>
              )}
            </div>
          </div>
        )}

        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procTimeoutWebRequestTitle')}</span>
          </div>
          <div class="ds-setting-control">
            <SettingsNumberInput
              value={draft.tool_timeouts.web_request_secs}
              min={1}
              max={600}
              unit="s"
              ariaLabel={t('settings.procTimeoutWebRequestTitle')}
              onCommit={(v) =>
                setDraft((prev) => ({
                  ...prev,
                  tool_timeouts: { ...prev.tool_timeouts, web_request_secs: v },
                }))
              }
            />
          </div>
        </div>
        <div class="ds-setting-row cfg-stacked-row">
          <div class="cfg-row-head">
            <div class="ds-setting-info">
              <span class="ds-setting-title">{t('settings.procNoFoldToolsTitle')}</span>
              <span class="ds-setting-desc">{t('settings.procNoFoldToolsDesc')}</span>
            </div>
            <div class="ds-setting-control">
              <NoFoldToolPicker
                selectedTools={draft.tool_output_no_fold_tools}
                placeholder={t('settings.procNoFoldPlaceholder')}
                addLabel={t('settings.cfgAdd')}
                onAddTool={addNoFoldTool}
              />
            </div>
          </div>
          {draft.tool_output_no_fold_tools.length > 0 && (
            <div class="cfg-chips-wrap cfg-chips-bar">
              {draft.tool_output_no_fold_tools.map((name) => (
                <span key={name} class="cfg-chip">
                  <span>{name}</span>
                  <button
                    type="button"
                    class="cfg-chip-remove"
                    aria-label={name}
                    onClick={() => removeNoFoldTool(name)}
                  >
                    <X size={11} strokeWidth={2.1} aria-hidden="true" />
                  </button>
                </span>
              ))}
            </div>
          )}
        </div>
      </div>

      {/* 3. 超时设置 */}
      <div class="cc-section-head">
        <span class="cc-section-title">{t('settings.procSectionStreaming')}</span>
      </div>
      <div class="ds-settings-list">
        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procBashMaxTimeoutTitle')}</span>
          </div>
          <MinutesPresetControl
            name="bash_max_timeout"
            ariaLabel={t('settings.procBashMaxTimeoutTitle')}
            valueSecs={draft.bash.max_timeout_secs}
            minCustomMins={1}
            maxCustomMins={1440}
            defaultCustomMins={90}
            presets={BASH_MAX_PRESETS}
            customLabel={t('settings.contextThresholdCustom')}
            customAriaLabel={t('settings.procBashMaxTimeoutTitle')}
            resetToken={resetToken}
            onChangeSecs={(v) =>
              setDraft((prev) => ({ ...prev, bash: { ...prev.bash, max_timeout_secs: v } }))
            }
          />
        </div>

        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procBashWakeupLadderTitle')}</span>
            <span class="ds-setting-desc">{t('settings.procBashWakeupLadderDesc')}</span>
          </div>
          <div class="ds-setting-control bash-wakeup-ladder">
            {([0, 1, 2] as const).map((i) => (
              <span key={i} class="bash-wakeup-step">
                {i > 0 && (
                  <span class="bash-wakeup-arrow" aria-hidden="true">
                    →
                  </span>
                )}
                <SettingsNumberInput
                  value={draft.bash.wakeup_ladder_secs[i]}
                  min={1}
                  max={270}
                  unit="s"
                  widthClass="cfg-num-w-md"
                  ariaLabel={`${t('settings.procBashWakeupLadderTitle')} ${i + 1}`}
                  onCommit={(v) =>
                    setDraft((prev) => {
                      const next = [...prev.bash.wakeup_ladder_secs] as [number, number, number];
                      next[i] = v;
                      return {
                        ...prev,
                        bash: { ...prev.bash, wakeup_ladder_secs: normalizeWakeupLadder(next) },
                      };
                    })
                  }
                />
              </span>
            ))}
          </div>
        </div>

        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procBashPtyPulseIntervalTitle')}</span>
            <span class="ds-setting-desc">{t('settings.procBashPtyPulseIntervalDesc')}</span>
          </div>
          <SettingsNumberInput
            value={draft.bash.pty_pulse_interval_secs}
            min={5}
            max={240}
            unit="s"
            widthClass="cfg-num-w-md"
            ariaLabel={t('settings.procBashPtyPulseIntervalTitle')}
            onCommit={(v) =>
              setDraft((prev) => ({
                ...prev,
                bash: {
                  ...prev.bash,
                  pty_pulse_interval_secs: Math.min(240, Math.max(5, Math.round(v))),
                },
              }))
            }
          />
        </div>

        {(
          [
            ['open_timeout_secs', 'settings.procStreamOpenTitle', 0, 1800, undefined],
            ['ttft_secs', 'settings.procStreamTtftTitle', 0, 1800, undefined],
            [
              'transition_secs',
              'settings.procStreamTransitionTitle',
              0,
              1800,
              'settings.procStreamTransitionDesc',
            ],
            ['streaming_sliding_secs', 'settings.procStreamSlidingTitle', 0, 1800, undefined],
            ['first_token_timeout_retries', 'settings.procStreamRetriesTitle', 0, 20, undefined],
          ] as const
        ).map(([field, labelKey, min, max, descKey]) => (
          <div key={field} class="ds-setting-row">
            <div class="ds-setting-info">
              <span class="ds-setting-title">{t(labelKey)}</span>
              {descKey && <span class="ds-setting-desc">{t(descKey)}</span>}
            </div>
            <div class="ds-setting-control">
              <SettingsNumberInput
                value={draft.coding[field]}
                min={min}
                max={max}
                unit={field === 'first_token_timeout_retries' ? undefined : 's'}
                ariaLabel={t(labelKey)}
                onCommit={(v) =>
                  setDraft((prev) => ({
                    ...prev,
                    coding: { ...prev.coding, [field]: v },
                  }))
                }
              />
            </div>
          </div>
        ))}
        {/* 工具与轮次控制（紧接模型通信参数，无小节标题，保持统一行距） */}
        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procTimeoutMcpTitle')}</span>
          </div>
          <div class="ds-setting-control">
            <SettingsNumberInput
              value={draft.tool_timeouts.mcp_secs}
              min={1}
              max={1800}
              unit="s"
              ariaLabel={t('settings.procTimeoutMcpTitle')}
              onCommit={(v) =>
                setDraft((prev) => ({
                  ...prev,
                  tool_timeouts: { ...prev.tool_timeouts, mcp_secs: v },
                }))
              }
            />
          </div>
        </div>

        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procMcpInitialWaitTitle')}</span>
            <span class="ds-setting-desc">{t('settings.procMcpInitialWaitDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <SettingsNumberInput
              value={draft.mcp_initial_connect_wait_secs}
              min={20}
              max={300}
              unit="s"
              ariaLabel={t('settings.procMcpInitialWaitTitle')}
              onCommit={(v) =>
                setDraft((prev) => ({
                  ...prev,
                  mcp_initial_connect_wait_secs: Math.max(20, v),
                }))
              }
            />
          </div>
        </div>

        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procMcpIdleTtlTitle')}</span>
            <span class="ds-setting-desc">{t('settings.procMcpIdleTtlDesc')}</span>
          </div>
          <MinutesPresetControl
            name="mcp_idle_ttl"
            ariaLabel={t('settings.procMcpIdleTtlTitle')}
            valueSecs={draft.mcp_session_idle_ttl_secs}
            minCustomMins={0}
            maxCustomMins={1440}
            defaultCustomMins={15}
            presets={[
              { secs: 0, label: t('settings.cfgUnlimitedOrOff') },
              { secs: 300, label: '5m' },
              { secs: 600, label: '10m' },
            ]}
            customLabel={t('settings.contextThresholdCustom')}
            customAriaLabel={t('settings.procMcpIdleTtlTitle')}
            resetToken={resetToken}
            onChangeSecs={(v) =>
              setDraft((prev) => ({ ...prev, mcp_session_idle_ttl_secs: v }))
            }
          />
        </div>

        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.procSubagentRoundsTitle')}</span>
            <span class="ds-setting-desc">{t('settings.procSubagentRoundsDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <SettingsNumberInput
              value={draft.subagent.max_rounds}
              min={0}
              max={10000}
              ariaLabel={t('settings.procSubagentRoundsTitle')}
              onCommit={(v) =>
                setDraft((prev) => ({
                  ...prev,
                  subagent: { ...prev.subagent, max_rounds: v },
                }))
              }
            />
          </div>
        </div>
      </div>
    </div>
  );
}
