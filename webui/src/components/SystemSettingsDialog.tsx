import type { VNode } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import {
  Activity,
  Blocks,
  Check,
  ChevronDown,
  Cpu,
  FileText,
  Info,
  Layers,
  Settings2,
  ShieldCheck,
  SlidersHorizontal,
  Terminal,
  X,
} from 'lucide-react';
import {
  DEFAULT_GENERAL_CONFIG_SETTINGS,
  getDesktopSettings,
  getGeneralConfigSettings,
  postDesktopSettings,
  postGeneralConfigSettings,
  getHealth,
  getNotificationState,
  getProjects,
  invalidateBootstrapCache,
  setNotificationAutoPopup,
  type ApprovalMode,
  type DesktopSettings,
  type ProcessDisplayMode,
  type ProjectInfo,
} from '../api';
import { bakedAppVersion, normalizeAppVersion } from '../lib/appVersion';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { loadSettingsUiState, patchSettingsUiState, type SystemSettingsTabKey } from '../lib/settingsUiState';
import { notificationLocaleForLang } from '../lib/notifications';
import { normalizeProcessDisplayMode, useSettings } from '../settings';
import type { MsgKey } from '../i18n';
import { ConfirmDialog } from './ConfirmDialog';
import { ContextCompactionSettingsPane } from './ContextCompactionSettingsPane';
import { ModelConfigView } from './SettingsDialogs';
import { McpSkillsSettingsPane } from './McpSkillsSettingsPane';
import { NetworkSettingsPane } from './NetworkSettingsPane';
import { ProcessesSettingsPane } from './ProcessesSettingsPane';
import { PromptsSettingsPane } from './PromptsSettingsPane';
import { SettingsInfoTip, SettingsNumberInput, SettingsToggleSwitch } from './SettingsControls';
import { ShortcutRecorder } from './ShortcutRecorder';
import { StorageEngineCard } from './StorageEngineCard';
import { TerminalCheckCard } from './TerminalCheckCard';

interface SystemSettingsDialogProps {
  onClose: () => void;
  initialTab?: TabKey;
  focusSection?: 'agent_mode';
  projects?: ProjectInfo[];
  currentCwd?: string;
  onStorageChanged?: () => void;
}

type TabKey = SystemSettingsTabKey;

interface ModuleTab {
  key: TabKey;
  labelKey: string;
  defaultLabel: string;
  icon: VNode;
}

const AGENT_MODE_OPTIONS: readonly { val: ApprovalMode; labelKey: MsgKey; descKey: MsgKey }[] = [
  { val: 'build', labelKey: 'mode.build', descKey: 'mode.build.desc' },
  { val: 'plan', labelKey: 'mode.plan', descKey: 'mode.plan.desc' },
  { val: 'accept_edits', labelKey: 'mode.accept_edits', descKey: 'mode.accept_edits.desc' },
  { val: 'bypass', labelKey: 'mode.auto', descKey: 'mode.auto.desc' },
];

/** 与分段器等高对齐的 Agent 模式自绘下拉选择框 */
function AgentGlobalModeSelect({
  value,
  muted,
  ariaLabel,
  title,
  onSelect,
}: {
  value: ApprovalMode;
  muted: boolean;
  ariaLabel: string;
  title: string;
  onSelect: (mode: ApprovalMode) => void;
}) {
  const { t } = useSettings();
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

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

  const current = AGENT_MODE_OPTIONS.find((opt) => opt.val === value) ?? AGENT_MODE_OPTIONS[0];
  const isBypass = value === 'bypass';

  return (
    <div class="ds-mode-dropdown" ref={rootRef}>
      <button
        type="button"
        class={
          'ds-mode-trigger' +
          (muted ? ' is-muted' : '') +
          (isBypass ? ' is-bypass' : '') +
          (open ? ' is-open' : '')
        }
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={title}
        onClick={(e) => {
          e.stopPropagation();
          setOpen((prev) => !prev);
        }}
      >
        <span class="ds-mode-trigger-label">{t(current.labelKey)}</span>
        <ChevronDown
          size={13}
          strokeWidth={2}
          class={'ds-mode-chevron' + (open ? ' is-open' : '')}
          aria-hidden="true"
        />
      </button>
      {open && (
        <div class="ds-mode-menu" role="listbox" aria-label={ariaLabel}>
          {AGENT_MODE_OPTIONS.map((opt) => {
            const active = opt.val === value;
            const optBypass = opt.val === 'bypass';
            return (
              <button
                key={opt.val}
                type="button"
                role="option"
                aria-selected={active}
                class={
                  'ds-mode-option' +
                  (active ? ' active' : '') +
                  (optBypass ? ' is-bypass' : '')
                }
                onClick={() => {
                  onSelect(opt.val);
                  setOpen(false);
                }}
              >
                <div class="ds-mode-option-head">
                  <span class="ds-mode-option-title">{t(opt.labelKey)}</span>
                  {active && <Check size={13} strokeWidth={2.2} class="ds-mode-option-check" aria-hidden="true" />}
                </div>
                <span class="ds-mode-option-desc">{t(opt.descKey)}</span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

export function SystemSettingsDialog({
  onClose,
  initialTab,
  focusSection,
  projects: propProjects,
  currentCwd = '',
  onStorageChanged,
}: SystemSettingsDialogProps) {
  const {
    t,
    lang,
    escUndoEnabled,
    setEscUndoEnabled,
    chatModifiedFileAction,
    setChatModifiedFileAction,
    headerFoldEnabled,
    setHeaderFoldEnabled,
    processDisplayMode: globalProcessDisplayMode,
  } = useSettings();
  const [activeTab, setActiveTab] = useState<TabKey>(
    () => initialTab || loadSettingsUiState().activeTab || 'desktop',
  );
  const [fallbackProjects, setFallbackProjects] = useState<ProjectInfo[]>([]);
  const [closeAction, setCloseAction] = useState<'ask' | 'tray' | 'quit'>('ask');
  const [agentModePolicy, setAgentModePolicy] = useState<'memory' | 'global'>('memory');
  const [agentGlobalMode, setAgentGlobalMode] = useState<ApprovalMode>('build');
  const [processDisplayMode, setProcessDisplayMode] = useState<ProcessDisplayMode>(
    () => globalProcessDisplayMode,
  );
  const [githubCoauthor, setGithubCoauthor] = useState(true);
  const [runtimeModelSwitch, setRuntimeModelSwitch] = useState(false);
  const [showProviderInModelLabel, setShowProviderInModelLabel] = useState(false);
  const [autostart, setAutostart] = useState(false);
  const savedAutostartRef = useRef(false);
  const [autostartError, setAutostartError] = useState<string | null>(null);
  const [hideTaskbarIcon, setHideTaskbarIcon] = useState(false);
  const [hideTaskbarIconSupported, setHideTaskbarIconSupported] = useState(true);
  const [toggleShortcut, setToggleShortcut] = useState('Ctrl+Alt+J');
  const [aiSessionNaming, setAiSessionNaming] = useState(
    DEFAULT_GENERAL_CONFIG_SETTINGS.ai_session_naming,
  );
  const [githubLogoEnabled, setGithubLogoEnabled] = useState(
    DEFAULT_GENERAL_CONFIG_SETTINGS.github_logo,
  );
  const [autoUpdateEnabled, setAutoUpdateEnabled] = useState(
    DEFAULT_GENERAL_CONFIG_SETTINGS.auto_update,
  );
  const [autoUpdateIntervalMins, setAutoUpdateIntervalMins] = useState(
    DEFAULT_GENERAL_CONFIG_SETTINGS.auto_update_interval_mins,
  );
  const [generalLoaded, setGeneralLoaded] = useState(false);
  const [notificationAutoPopupEnabled, setNotificationAutoPopupEnabled] = useState(true);
  const [notificationPrefsLoaded, setNotificationPrefsLoaded] = useState(false);
  const [notificationAutoPopupSaving, setNotificationAutoPopupSaving] = useState(false);
  const [notificationAutoPopupError, setNotificationAutoPopupError] = useState<string | null>(null);
  const [desktopLoaded, setDesktopLoaded] = useState(false);
  const [aboutLoaded, setAboutLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [savedSuccess, setSavedSuccess] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [appVersion, setAppVersion] = useState(bakedAppVersion());
  const agentModeBoxRef = useRef<HTMLDivElement>(null);
  const desktopSaveActionRef = useRef<() => void>(() => {});
  const hasUnsavedChangesRef = useRef<() => boolean>(() => false);
  const [pendingExitAction, setPendingExitAction] = useState<(() => void) | null>(null);

  const runGuarded = (action: () => void) => {
    if (hasUnsavedChangesRef.current()) {
      setPendingExitAction(() => action);
      return;
    }
    action();
  };

  const selectTab = (tab: SystemSettingsTabKey) => {
    if (tab === activeTab) return;
    runGuarded(() => {
      setActiveTab(tab);
      patchSettingsUiState({ activeTab: tab });
    });
  };

  const requestClose = () => runGuarded(onClose);

  useEffect(() => {
    if (
      activeTab !== 'mcp_skills' &&
      activeTab !== 'prompts' &&
      activeTab !== 'context' &&
      activeTab !== 'processes' &&
      activeTab !== 'network'
    ) {
      hasUnsavedChangesRef.current = () => false;
    }
  }, [activeTab]);

  // 遮罩空白处点击关闭：避免弹窗内拖拽划词时被误判为外部点击而秒关，并在关闭前检查未保存改动。
  const backdropDismiss = useBackdropDismiss(requestClose);

  const projects = propProjects && propProjects.length > 0 ? propProjects : fallbackProjects;

  useEffect(() => {
    if ((activeTab !== 'mcp_skills' && activeTab !== 'prompts') || (propProjects && propProjects.length > 0)) {
      return;
    }
    let cancelled = false;
    getProjects()
      .then((list) => {
        if (!cancelled && Array.isArray(list)) setFallbackProjects(list);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [activeTab, propProjects]);

  const tabs: ModuleTab[] = [
    {
      key: 'desktop',
      labelKey: 'settings.tabDesktop',
      defaultLabel: '系统设置',
      icon: <Settings2 size={15} strokeWidth={1.8} aria-hidden="true" />,
    },
    {
      key: 'prompts',
      labelKey: 'settings.tabPrompts',
      defaultLabel: '提示词',
      icon: <FileText size={15} strokeWidth={1.8} aria-hidden="true" />,
    },
    {
      key: 'models',
      labelKey: 'settings.tabModels',
      defaultLabel: '提供商与模型',
      icon: <Cpu size={15} strokeWidth={1.8} aria-hidden="true" />,
    },
    {
      key: 'context',
      labelKey: 'settings.tabContext',
      defaultLabel: '上下文与压缩',
      icon: <Layers size={15} strokeWidth={1.8} aria-hidden="true" />,
    },
    {
      key: 'processes',
      labelKey: 'settings.tabProcesses',
      defaultLabel: '进程与工具',
      icon: <Activity size={15} strokeWidth={1.8} aria-hidden="true" />,
    },
    {
      key: 'mcp_skills',
      labelKey: 'settings.tabMcpSkills',
      defaultLabel: 'MCP & Skills',
      icon: <Blocks size={15} strokeWidth={1.8} aria-hidden="true" />,
    },
    {
      key: 'network',
      labelKey: 'settings.tabNetwork',
      defaultLabel: '网络与安全',
      icon: <ShieldCheck size={15} strokeWidth={1.8} aria-hidden="true" />,
    },
    {
      key: 'terminal',
      labelKey: 'settings.tabTerminal',
      defaultLabel: '终端检测',
      icon: <Terminal size={15} strokeWidth={1.8} aria-hidden="true" />,
    },
    {
      key: 'about',
      labelKey: 'settings.tabAbout',
      defaultLabel: '关于与版本',
      icon: <Info size={15} strokeWidth={1.8} aria-hidden="true" />,
    },
  ];

  // 仅当用户切换到桌面设置页签时再拉取，打开模型配置时零多余请求
  useEffect(() => {
    if (activeTab !== 'desktop' || (desktopLoaded && generalLoaded)) return;
    let cancelled = false;
    setLoading(true);
    Promise.all([
      desktopLoaded ? Promise.resolve(null) : getDesktopSettings(),
      generalLoaded ? Promise.resolve(null) : getGeneralConfigSettings().catch(() => null),
    ])
      .then(([res, genRes]) => {
        if (cancelled) return;
        if (res) {
          if (res.close_action) setCloseAction(res.close_action);
          if (res.agent_mode_policy) setAgentModePolicy(res.agent_mode_policy);
          if (res.agent_global_mode) setAgentGlobalMode(res.agent_global_mode);
          const nextProcessMode = normalizeProcessDisplayMode(res.process_display_mode);
          if (nextProcessMode) setProcessDisplayMode(nextProcessMode);
          if (typeof res.github_coauthor === 'boolean') setGithubCoauthor(res.github_coauthor);
          if (typeof res.runtime_model_switch === 'boolean') setRuntimeModelSwitch(res.runtime_model_switch);
          if (typeof res.show_provider_in_model_label === 'boolean') setShowProviderInModelLabel(res.show_provider_in_model_label);
          if (typeof res.autostart === 'boolean') {
            savedAutostartRef.current = res.autostart;
            setAutostart(res.autostart);
          }
          setAutostartError(typeof res.autostart_error === 'string' && res.autostart_error.trim() ? res.autostart_error.trim() : null);
          if (typeof res.hide_taskbar_icon === 'boolean') setHideTaskbarIcon(res.hide_taskbar_icon);
          if (typeof res.hide_taskbar_icon_supported === 'boolean') {
            setHideTaskbarIconSupported(res.hide_taskbar_icon_supported);
          }
          if (typeof res.toggle_shortcut === 'string') setToggleShortcut(res.toggle_shortcut);
          setDesktopLoaded(true);
        }
        if (genRes) {
          setAiSessionNaming(genRes.ai_session_naming);
          setGithubLogoEnabled(genRes.github_logo);
          setAutoUpdateEnabled(genRes.auto_update);
          setAutoUpdateIntervalMins(genRes.auto_update_interval_mins);
          setGeneralLoaded(true);
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [activeTab, desktopLoaded, generalLoaded]);

  // 通知公告开关：桌面设置页签打开时读取 daemon 持久化偏好，不参与下方“保存设置”批量提交。
  useEffect(() => {
    if (activeTab !== 'desktop' || notificationPrefsLoaded) return;
    let cancelled = false;
    getNotificationState(notificationLocaleForLang(lang))
      .then((res) => {
        if (cancelled) return;
        setNotificationAutoPopupEnabled(res.auto_popup_enabled);
        setNotificationPrefsLoaded(true);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [activeTab, notificationPrefsLoaded, lang]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onNotificationsUpdated = () => {
      getNotificationState(notificationLocaleForLang(lang))
        .then((res) => setNotificationAutoPopupEnabled(res.auto_popup_enabled))
        .catch(() => {});
    };
    window.addEventListener('jeikcode:notifications_updated', onNotificationsUpdated);
    return () => window.removeEventListener('jeikcode:notifications_updated', onNotificationsUpdated);
  }, [lang]);

  // 从模式选择器齿轮跳转过来时，加载完成后自动定位到 Agent 模式设置区块
  useEffect(() => {
    if (activeTab !== 'desktop' || focusSection !== 'agent_mode' || !desktopLoaded) return;
    agentModeBoxRef.current?.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
  }, [activeTab, focusSection, desktopLoaded]);

  useEffect(() => {
    if (activeTab !== 'about' || aboutLoaded) return;
    let cancelled = false;
    getHealth()
      .then((info) => {
        if (cancelled) return;
        const running = normalizeAppVersion(info.version);
        if (running) setAppVersion(running);
        setAboutLoaded(true);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [activeTab, aboutLoaded]);

  const handleToggleNotificationAutoPopup = (next: boolean) => {
    if (notificationAutoPopupSaving) return;
    setNotificationAutoPopupError(null);
    setNotificationAutoPopupEnabled(next);
    setNotificationAutoPopupSaving(true);
    setNotificationAutoPopup(next)
      .then((res) => {
        setNotificationAutoPopupEnabled(res.auto_popup_enabled);
      })
      .catch((err) => {
        setNotificationAutoPopupEnabled(!next);
        setNotificationAutoPopupError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => setNotificationAutoPopupSaving(false));
  };

  async function handleSaveDesktopSettings() {
    if (saving) return;
    setSaving(true);
    setSavedSuccess(false);
    setSaveError(null);
    const autostartChanged = savedAutostartRef.current !== autostart;
    try {
      const [saved] = await Promise.all([
        postDesktopSettings({
          close_action: closeAction,
          agent_mode_policy: agentModePolicy,
          agent_global_mode: agentGlobalMode,
          process_display_mode: processDisplayMode,
          github_coauthor: githubCoauthor,
          runtime_model_switch: runtimeModelSwitch,
          show_provider_in_model_label: showProviderInModelLabel,
          autostart,
          hide_taskbar_icon: hideTaskbarIcon,
          toggle_shortcut: toggleShortcut,
        }),
        postGeneralConfigSettings({
          ai_session_naming: aiSessionNaming,
          github_logo: githubLogoEnabled,
          auto_update: autoUpdateEnabled,
          auto_update_interval_mins: autoUpdateIntervalMins,
        }),
      ]);
      if (saved) {
        if (typeof saved.autostart === 'boolean') {
          savedAutostartRef.current = saved.autostart;
          setAutostart(saved.autostart);
        }
        setAutostartError(
          typeof saved.autostart_error === 'string' && saved.autostart_error.trim()
            ? saved.autostart_error.trim()
            : null,
        );
      } else {
        savedAutostartRef.current = autostart;
        setAutostartError(null);
      }
      if (autostartChanged) {
        // 桌面宿主约每 1 秒轮询一次配置文件并执行 schtasks；延后复核一次以捕获后台执行失败与自动回滚。
        window.setTimeout(() => {
          getDesktopSettings()
            .then((latest) => {
              if (typeof latest.autostart === 'boolean') {
                savedAutostartRef.current = latest.autostart;
                setAutostart(latest.autostart);
              }
              setAutostartError(
                typeof latest.autostart_error === 'string' && latest.autostart_error.trim()
                  ? latest.autostart_error.trim()
                  : null,
              );
            })
            .catch(() => {});
        }, 1400);
      }
      invalidateBootstrapCache();
      window.dispatchEvent(
        new CustomEvent('jeikcode:desktop_settings_changed', {
          detail: {
            settings: saved ?? {
              close_action: closeAction,
              agent_mode_policy: agentModePolicy,
              agent_global_mode: agentGlobalMode,
              process_display_mode: processDisplayMode,
              github_coauthor: githubCoauthor,
              runtime_model_switch: runtimeModelSwitch,
              show_provider_in_model_label: showProviderInModelLabel,
              autostart,
              hide_taskbar_icon: hideTaskbarIcon,
              toggle_shortcut: toggleShortcut,
            },
          },
        }),
      );
      window.dispatchEvent(
        new CustomEvent('jeikcode:mode_global_changed', {
          detail: {
            enabled: agentModePolicy === 'global',
            mode: agentModePolicy === 'global' ? agentGlobalMode : 'build',
          },
        }),
      );
      setSavedSuccess(true);
      window.setTimeout(() => setSavedSuccess(false), 2000);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setSaveError(msg || t('settings.saveFailed'));
    } finally {
      setSaving(false);
    }
  }

  // Cross-instance alignment: another WebUI may save these settings while this
  // dialog is open. The daemon broadcasts the merged document; apply it in
  // place so the shortcut/autostart/model-switch controls never show stale state.
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onSettings = (event: Event) => {
      const settings = (event as CustomEvent<{ settings?: DesktopSettings }>).detail
        ?.settings;
      if (!settings) return;
      if (settings.close_action) setCloseAction(settings.close_action);
      if (settings.agent_mode_policy) setAgentModePolicy(settings.agent_mode_policy);
      if (settings.agent_global_mode) setAgentGlobalMode(settings.agent_global_mode);
      const nextProcessMode = normalizeProcessDisplayMode(settings.process_display_mode);
      if (nextProcessMode) setProcessDisplayMode(nextProcessMode);
      if (typeof settings.github_coauthor === 'boolean') {
        setGithubCoauthor(settings.github_coauthor);
      }
      if (typeof settings.runtime_model_switch === 'boolean') {
        setRuntimeModelSwitch(settings.runtime_model_switch);
      }
      if (typeof settings.show_provider_in_model_label === 'boolean') {
        setShowProviderInModelLabel(settings.show_provider_in_model_label);
      }
      if (typeof settings.autostart === 'boolean') {
        savedAutostartRef.current = settings.autostart;
        setAutostart(settings.autostart);
      }
      if ('autostart_error' in settings) {
        setAutostartError(
          typeof settings.autostart_error === 'string' && settings.autostart_error.trim()
            ? settings.autostart_error.trim()
            : null,
        );
      }
      if (typeof settings.hide_taskbar_icon === 'boolean') setHideTaskbarIcon(settings.hide_taskbar_icon);
      if (typeof settings.hide_taskbar_icon_supported === 'boolean') {
        setHideTaskbarIconSupported(settings.hide_taskbar_icon_supported);
      }
      if (typeof settings.toggle_shortcut === 'string') {
        setToggleShortcut(settings.toggle_shortcut);
      }
      setDesktopLoaded(true);
    };
    const onConfigReloaded = () => {
      getGeneralConfigSettings()
        .then((genRes) => {
          setAiSessionNaming(genRes.ai_session_naming);
          setGithubLogoEnabled(genRes.github_logo);
          setAutoUpdateEnabled(genRes.auto_update);
          setAutoUpdateIntervalMins(genRes.auto_update_interval_mins);
          setGeneralLoaded(true);
        })
        .catch(() => {});
    };
    window.addEventListener('jeikcode:desktop_settings_changed', onSettings);
    window.addEventListener('jeikcode:config-reloaded', onConfigReloaded);
    return () => {
      window.removeEventListener('jeikcode:desktop_settings_changed', onSettings);
      window.removeEventListener('jeikcode:config-reloaded', onConfigReloaded);
    };
  }, []);

  desktopSaveActionRef.current = () => {
    if (activeTab !== 'desktop' || loading || saving) return;
    void handleSaveDesktopSettings();
  };

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (e.key === 'Escape' && !pendingExitAction) {
        e.preventDefault();
        requestClose();
        return;
      }
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      if (e.key.toLowerCase() !== 's') return;
      const target = e.target as HTMLElement | null;
      if (target?.closest('.shortcut-recorder.is-recording')) return;
      if (activeTab === 'desktop') {
        e.preventDefault();
        desktopSaveActionRef.current();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [activeTab, pendingExitAction]);

  const modal = (
    <div
      class="modal-overlay system-settings-modal-overlay"
      {...backdropDismiss}
      role="dialog"
      aria-modal="true"
    >
      <div
        class="modal-card modal-card-lg system-settings-card"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div class="modal-header system-settings-header">
          <div class="system-settings-header-title">
            <span class="system-settings-header-icon" aria-hidden="true">
              <SlidersHorizontal size={16} strokeWidth={1.9} />
            </span>
            <h3>{t('settings.systemSettings') || '系统设置'}</h3>
          </div>
          <button
            type="button"
            class="modal-close btn btn-ghost"
            onClick={requestClose}
            aria-label="Close"
          >
            <X size={15} strokeWidth={2} aria-hidden="true" />
          </button>
        </div>

        {/* Content with Left Nav & Right Body (自适应：桌面左右分栏，手机顶部横向胶囊Tab + 100%满宽内容) */}
        <div class="system-settings-body">
          {/* Module Tabs */}
          <div class="system-settings-nav" role="tablist">
            {tabs.map((tab) => {
              const active = activeTab === tab.key;
              return (
                <button
                  type="button"
                  key={tab.key}
                  role="tab"
                  aria-selected={active}
                  class={'system-settings-tab-btn' + (active ? ' active' : '')}
                  onClick={() => selectTab(tab.key)}
                >
                  <span class="tab-icon" aria-hidden="true">{tab.icon}</span>
                  <span class="tab-label">{t(tab.labelKey as any) || tab.defaultLabel}</span>
                </button>
              );
            })}
          </div>

          {/* Right Module Details */}
          <div
            class={'system-settings-content' + (activeTab === 'models' ? ' is-models' : '')}
            role="tabpanel"
          >
            {activeTab === 'models' && (
              <ModelConfigView key="models" onDone={onClose} />
            )}
            {activeTab === 'context' && (
              <ContextCompactionSettingsPane
                key="context"
                onRegisterDirtyCheck={(fn) => {
                  hasUnsavedChangesRef.current = fn;
                }}
              />
            )}
            {activeTab === 'processes' && (
              <ProcessesSettingsPane
                key="processes"
                onRegisterDirtyCheck={(fn) => {
                  hasUnsavedChangesRef.current = fn;
                }}
              />
            )}
            {activeTab === 'mcp_skills' && (
              <McpSkillsSettingsPane
                key="mcp_skills"
                projects={projects}
                currentCwd={currentCwd}
                onRegisterDirtyCheck={(fn) => {
                  hasUnsavedChangesRef.current = fn;
                }}
              />
            )}
            {activeTab === 'prompts' && (
              <PromptsSettingsPane
                key="prompts"
                projects={projects}
                currentCwd={currentCwd}
                onRegisterDirtyCheck={(fn) => {
                  hasUnsavedChangesRef.current = fn;
                }}
              />
            )}
            {activeTab === 'network' && (
              <NetworkSettingsPane
                key="network"
                onRegisterDirtyCheck={(fn) => {
                  hasUnsavedChangesRef.current = fn;
                }}
              />
            )}
            {activeTab === 'desktop' && (
              <div class="system-settings-pane ds-settings-pane">
                <div class="ds-pane-header">
                  <h4 class="system-settings-pane-title">
                    {t('settings.tabDesktop') || '系统设置'}
                  </h4>
                  <div class="ds-pane-header-actions">
                    {saveError && (
                      <span class="ds-save-error" role="alert">
                        {saveError}
                      </span>
                    )}
                    {savedSuccess && (
                      <span class="system-settings-saved-hint" role="status">
                        ✓ {t('settings.savedSuccess') || '设置已保存'}
                      </span>
                    )}
                    <button
                      type="button"
                      class="btn btn-primary system-settings-save-btn ds-top-save-btn"
                      disabled={loading || saving}
                      onClick={handleSaveDesktopSettings}
                    >
                      <span>
                        {saving
                          ? (t('settings.saving') || '正在保存…')
                          : (t('settings.save') || '保存设置')}
                      </span>
                      <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
                        Ctrl + S
                      </span>
                    </button>
                  </div>
                </div>

                <div class="ds-settings-list">
                  {/* 1. 开机自启 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.autostartLabel')}</span>
                      {autostartError && (
                        <span class="ds-setting-desc ds-save-error">
                          {t('settings.autostartErrorPrefix')}{autostartError}
                        </span>
                      )}
                    </div>
                    <div class="ds-setting-control">
                      <label class="ds-switch">
                        <input
                          type="checkbox"
                          class="ds-switch-input"
                          aria-label={t('settings.autostartLabel')}
                          checked={autostart}
                          onChange={(e) => setAutostart((e.target as HTMLInputElement).checked)}
                        />
                        <span class="ds-switch-track" aria-hidden="true">
                          <span class="ds-switch-thumb" />
                        </span>
                      </label>
                    </div>
                  </div>

                  {/* 2. Agent 模式 */}
                  <div
                    ref={agentModeBoxRef}
                    class={
                      'ds-setting-row' +
                      (focusSection === 'agent_mode' ? ' is-highlight' : '')
                    }
                  >
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.agentModeTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.agentModeDesc')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <div class="ds-seg-group" role="radiogroup" aria-label={t('settings.agentModeTitle')}>
                        <label
                          class={'ds-seg-item' + (agentModePolicy === 'memory' ? ' active' : '')}
                          title={t('settings.agentModeMemoryTooltip')}
                        >
                          <input
                            type="radio"
                            class="ds-sr-only"
                            name="agent_mode_policy"
                            value="memory"
                            checked={agentModePolicy === 'memory'}
                            onChange={() => setAgentModePolicy('memory')}
                          />
                          <span>{t('settings.agentModeMemory')}</span>
                        </label>
                        <label
                          class={'ds-seg-item' + (agentModePolicy === 'global' ? ' active' : '')}
                          title={t('settings.agentModeGlobalTooltip')}
                        >
                          <input
                            type="radio"
                            class="ds-sr-only"
                            name="agent_mode_policy"
                            value="global"
                            checked={agentModePolicy === 'global'}
                            onChange={() => setAgentModePolicy('global')}
                          />
                          <span>{t('settings.agentModeGlobal')}</span>
                        </label>
                      </div>
                      <AgentGlobalModeSelect
                        value={agentGlobalMode}
                        muted={agentModePolicy !== 'global'}
                        ariaLabel={t('settings.agentModeGlobalSelectAria')}
                        title={t('settings.agentModeGlobalTooltip')}
                        onSelect={(mode) => {
                          setAgentModePolicy('global');
                          setAgentGlobalMode(mode);
                        }}
                      />
                    </div>
                  </div>

                  {/* 3. 工作过程展示模式 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.processDisplayTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.processDisplayDesc')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <div class="ds-seg-group" role="radiogroup" aria-label={t('settings.processDisplayTitle')}>
                        <label
                          class={'ds-seg-item' + (processDisplayMode === 'key_details' ? ' active' : '')}
                          title={t('settings.processDisplayKeyDetailsHint')}
                        >
                          <input
                            type="radio"
                            class="ds-sr-only"
                            name="process_display_mode"
                            value="key_details"
                            checked={processDisplayMode === 'key_details'}
                            onChange={() => setProcessDisplayMode('key_details')}
                          />
                          <span>{t('settings.processDisplayKeyDetails')}</span>
                        </label>
                        <label
                          class={'ds-seg-item' + (processDisplayMode === 'full' ? ' active' : '')}
                          title={t('settings.processDisplayFullHint')}
                        >
                          <input
                            type="radio"
                            class="ds-sr-only"
                            name="process_display_mode"
                            value="full"
                            checked={processDisplayMode === 'full'}
                            onChange={() => setProcessDisplayMode('full')}
                          />
                          <span>{t('settings.processDisplayFull')}</span>
                        </label>
                      </div>
                    </div>
                  </div>

                  {/* 4. 回答中的修改文件 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.chatModifiedFileTitle')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <div class="ds-seg-group" role="radiogroup" aria-label={t('settings.chatModifiedFileTitle')}>
                        <label class={'ds-seg-item' + (chatModifiedFileAction === 'preview' ? ' active' : '')}>
                          <input
                            type="radio"
                            class="ds-sr-only"
                            name="chat_modified_file_action"
                            value="preview"
                            checked={chatModifiedFileAction === 'preview'}
                            onChange={() => setChatModifiedFileAction('preview')}
                          />
                          <span>{t('settings.chatModifiedFilePreview')}</span>
                        </label>
                        <label class={'ds-seg-item' + (chatModifiedFileAction === 'diff' ? ' active' : '')}>
                          <input
                            type="radio"
                            class="ds-sr-only"
                            name="chat_modified_file_action"
                            value="diff"
                            checked={chatModifiedFileAction === 'diff'}
                            onChange={() => setChatModifiedFileAction('diff')}
                          />
                          <span>{t('settings.chatModifiedFileDiff')}</span>
                        </label>
                      </div>
                    </div>
                  </div>

                  {/* 5. 运行时切换模型 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.runtimeModelSwitchTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.runtimeModelSwitchDesc')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <label class="ds-switch">
                        <input
                          type="checkbox"
                          class="ds-switch-input"
                          aria-label={t('settings.runtimeModelSwitchTitle')}
                          checked={runtimeModelSwitch}
                          onChange={(e) => setRuntimeModelSwitch((e.target as HTMLInputElement).checked)}
                        />
                        <span class="ds-switch-track" aria-hidden="true">
                          <span class="ds-switch-thumb" />
                        </span>
                      </label>
                    </div>
                  </div>

                  {/* 聊天输入栏的模型标签 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.showProviderInModelLabelTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.showProviderInModelLabelDesc')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <SettingsToggleSwitch
                        ariaLabel={t('settings.showProviderInModelLabelTitle')}
                        checked={showProviderInModelLabel}
                        disabled={loading || saving}
                        onChange={setShowProviderInModelLabel}
                      />
                    </div>
                  </div>

                  {/* 6. 仅 GitHub 提交携带 JeikCode 共创 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title-row">
                        <span class="ds-setting-title">{t('settings.githubCoauthorTitle')}</span>
                        <SettingsInfoTip
                          text={t('settings.githubCoauthorNote')}
                          ariaLabel={t('settings.githubCoauthorNoteAria')}
                        />
                      </span>
                      <span class="ds-setting-desc">{t('settings.githubCoauthorDesc')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <label class="ds-switch">
                        <input
                          type="checkbox"
                          class="ds-switch-input"
                          aria-label={t('settings.githubCoauthorTitle')}
                          checked={githubCoauthor}
                          onChange={(e) => setGithubCoauthor((e.target as HTMLInputElement).checked)}
                        />
                        <span class="ds-switch-track" aria-hidden="true">
                          <span class="ds-switch-thumb" />
                        </span>
                      </label>
                    </div>
                  </div>

                  {/* 7. ESC 快捷撤销 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.escUndoLabel')}</span>
                      <span class="ds-setting-desc">{t('settings.escUndoDesc')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <label class="ds-switch">
                        <input
                          type="checkbox"
                          class="ds-switch-input"
                          aria-label={t('settings.escUndoLabel')}
                          checked={escUndoEnabled}
                          onChange={(e) => setEscUndoEnabled((e.target as HTMLInputElement).checked)}
                        />
                        <span class="ds-switch-track" aria-hidden="true">
                          <span class="ds-switch-thumb" />
                        </span>
                      </label>
                    </div>
                  </div>

                  {/* 7. 窄屏折叠顶栏 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.headerFoldTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.headerFoldHint')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <label class="ds-switch">
                        <input
                          type="checkbox"
                          class="ds-switch-input"
                          aria-label={t('settings.headerFoldTitle')}
                          checked={headerFoldEnabled}
                          onChange={(e) => setHeaderFoldEnabled((e.target as HTMLInputElement).checked)}
                        />
                        <span class="ds-switch-track" aria-hidden="true">
                          <span class="ds-switch-thumb" />
                        </span>
                      </label>
                    </div>
                  </div>

                  {/* 8. 关闭主窗口 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.closeActionLabel')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <div class="ds-seg-group" role="radiogroup" aria-label={t('settings.closeActionLabel')}>
                        <label class={'ds-seg-item' + (closeAction === 'tray' ? ' active' : '')}>
                          <input
                            type="radio"
                            class="ds-sr-only"
                            name="close_action"
                            value="tray"
                            checked={closeAction === 'tray'}
                            onChange={() => setCloseAction('tray')}
                          />
                          <span>{t('settings.closeActionTray')}</span>
                        </label>
                        <label class={'ds-seg-item' + (closeAction === 'quit' ? ' active' : '')}>
                          <input
                            type="radio"
                            class="ds-sr-only"
                            name="close_action"
                            value="quit"
                            checked={closeAction === 'quit'}
                            onChange={() => setCloseAction('quit')}
                          />
                          <span>{t('settings.closeActionQuit')}</span>
                        </label>
                        <label class={'ds-seg-item' + (closeAction === 'ask' ? ' active' : '')}>
                          <input
                            type="radio"
                            class="ds-sr-only"
                            name="close_action"
                            value="ask"
                            checked={closeAction === 'ask'}
                            onChange={() => setCloseAction('ask')}
                          />
                          <span>{t('settings.closeActionAsk')}</span>
                        </label>
                      </div>
                    </div>
                  </div>

                  {/* 9. 隐藏任务栏图标 */}
                  {hideTaskbarIconSupported && (
                    <div class="ds-setting-row">
                      <div class="ds-setting-info">
                        <span class="ds-setting-title">{t('settings.hideTaskbarIconLabel')}</span>
                      </div>
                      <div class="ds-setting-control">
                        <label class="ds-switch">
                          <input
                            type="checkbox"
                            class="ds-switch-input"
                            aria-label={t('settings.hideTaskbarIconLabel')}
                            checked={hideTaskbarIcon}
                            onChange={(e) => setHideTaskbarIcon((e.target as HTMLInputElement).checked)}
                          />
                          <span class="ds-switch-track" aria-hidden="true">
                            <span class="ds-switch-thumb" />
                          </span>
                        </label>
                      </div>
                    </div>
                  )}

                  {/* 10. 全局快捷键 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.shortcutTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.shortcutHint')}</span>
                    </div>
                    <div class="ds-setting-control ds-shortcut-control">
                      <ShortcutRecorder value={toggleShortcut} onChange={setToggleShortcut} hideHint />
                    </div>
                  </div>

                  {/* 11. AI 自动生成会话标题 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.aiSessionNamingTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.aiSessionNamingDesc')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <SettingsToggleSwitch
                        checked={aiSessionNaming}
                        ariaLabel={t('settings.aiSessionNamingTitle')}
                        onChange={setAiSessionNaming}
                      />
                    </div>
                  </div>

                  {/* 12. GitHub 仓库标识 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.githubLogoTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.githubLogoDesc')}</span>
                    </div>
                    <div class="ds-setting-control">
                      <SettingsToggleSwitch
                        checked={githubLogoEnabled}
                        ariaLabel={t('settings.githubLogoTitle')}
                        onChange={setGithubLogoEnabled}
                      />
                    </div>
                  </div>

                  {/* 13. 自动检查更新与间隔 */}
                  <div class="ds-setting-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.autoUpdateTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.autoUpdateDesc')}</span>
                    </div>
                    <div class="ds-setting-control cfg-control-pair">
                      {autoUpdateEnabled && (
                        <SettingsNumberInput
                          value={autoUpdateIntervalMins}
                          min={5}
                          max={1440}
                          unit="m"
                          ariaLabel={t('settings.autoUpdateIntervalAria')}
                          onCommit={setAutoUpdateIntervalMins}
                        />
                      )}
                      <SettingsToggleSwitch
                        checked={autoUpdateEnabled}
                        ariaLabel={t('settings.autoUpdateTitle')}
                        onChange={setAutoUpdateEnabled}
                      />
                    </div>
                  </div>

                  {/* 14. 通知公告：自动展示一次最新通知 */}
                  <div class="ds-setting-row notification-auto-popup-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-title">{t('settings.notificationAutoPopupTitle')}</span>
                      <span class="ds-setting-desc">{t('settings.notificationAutoPopupDesc')}</span>
                      {notificationAutoPopupError && (
                        <span class="ds-setting-desc ds-save-error">{notificationAutoPopupError}</span>
                      )}
                    </div>
                    <div class="ds-setting-control">
                      <SettingsToggleSwitch
                        checked={notificationAutoPopupEnabled}
                        ariaLabel={t('settings.notificationAutoPopupTitle')}
                        disabled={notificationAutoPopupSaving}
                        onChange={handleToggleNotificationAutoPopup}
                      />
                    </div>
                  </div>
                </div>
                <StorageEngineCard onStorageChanged={onStorageChanged} />
              </div>
            )}

            {activeTab === 'terminal' && (
              <div class="system-settings-pane">
                <h4 class="system-settings-pane-title">
                  {t('settings.tabTerminal') || '终端检测'}
                </h4>
                <TerminalCheckCard />
              </div>
            )}

            {activeTab === 'about' && (
              <div class="system-settings-pane">
                <h4 class="system-settings-pane-title">
                  {t('settings.aboutTitle')}
                </h4>
                <div class="system-settings-card-box about-box">
                  <div class="about-hero-row">
                    <strong class="about-app-title">JeikCode</strong>
                    {appVersion && (
                      <span class="about-version-badge">v{appVersion}</span>
                    )}
                  </div>
                  <div class="about-desc">
                    {t('settings.aboutDesc')}
                  </div>
                  <div class="about-features">
                    {t('settings.aboutFeatures')}
                  </div>
                </div>
              </div>
            )}
          </div>
        </div>
      </div>
      {pendingExitAction && (
        <ConfirmDialog
          title={t('settings.unsavedTitle')}
          body={t('settings.unsavedDiscardConfirm')}
          confirmLabel={t('settings.discardChanges')}
          cancelLabel={t('common.cancel')}
          danger={true}
          onConfirm={() => {
            const act = pendingExitAction;
            setPendingExitAction(null);
            hasUnsavedChangesRef.current = () => false;
            act();
          }}
          onClose={() => setPendingExitAction(null)}
        />
      )}
    </div>
  );

  return typeof document !== 'undefined' ? createPortal(modal, document.body) : modal;
}
