// Individual settings dialogs: theme, language, and (read-only) model config.
// Each is opened on its own from the sidebar settings menu.

import { ComponentChildren } from 'preact';
import { createPortal } from 'preact/compat';
import { useEffect, useId, useMemo, useRef, useState } from 'preact/hooks';
import {
  getConfig,
  peekConfigCache,
  invalidateConfigCache,
  ConfigInfo,
  ProviderInfo,
  AccountInfo,
  ProviderCatalog,
  EndpointInfo,
  getProviderCatalog,
  setupProvider,
  createProviderEndpoint,
  updateProviderEndpoint,
  deleteProviderEndpoint,
  createOrUpdateAccount,
  deleteAccount,
  createProvider,
  updateProvider,
  setDefaultProvider,
  deleteProvider,
  fetchUpstreamModels,
  fetchModelCapabilities,
  getGeneralConfigSettings,
  postGeneralConfigSettings,
  probeUpstreamModel,
  ModelCapabilities,
  UpstreamModel,
} from '../api';
import { useSettings, Theme } from '../settings';
import { languageOptions, Lang, MsgKey } from '../i18n';
import { ConfirmDialog } from './ConfirmDialog';
import { Select, type SelectOption } from './Select';
import { ContextWindowControl, fmtContextWindow } from './ContextWindowControl';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { providerDisplayName } from '../lib/modelLabel';
import { loadSettingsUiState, patchSettingsUiState } from '../lib/settingsUiState';
import { sortModelsByLabel, sortProviderGroupsByAccountId } from '../lib/modelSort';
import { sortReasoningLevels, STANDARD_REASONING_LEVELS } from '../lib/reasoningLevels';
import {
  normalizeGeminiBaseUrl,
  normalizeProviderType,
  protocolTag,
} from '../lib/providerProtocol';

/** 最大输出预算预设档位（计算机标准二进制 1024 进制）：32K / 64K / 128K / 256K / 384K / 512K + 自定义。
 * 该值作为各协议的 max_tokens / max budget 原样下发。 */
const MAX_OUTPUT_PRESETS = [32768, 65536, 131072, 262144, 393216, 524288];

const DEFAULT_THINKING_BUDGETS: Record<string, number> = {
  minimal: 1024,
  low: 2048,
  medium: 8192,
  high: 16384,
  xhigh: 32768,
  max: 65536,
};

function fmtMaxTokens(v: number): string {
  if (v <= 0) return String(v);
  if (v >= 1048576 && v % 1048576 === 0) {
    return `${v / 1048576}M (${v.toLocaleString()})`;
  }
  if (v >= 1024) {
    const k = v % 1024 === 0 ? v / 1024 : v % 1000 === 0 ? v / 1000 : Math.round(v / 1024);
    return `${k}K (${v.toLocaleString()})`;
  }
  return String(v);
}

function PlusGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
      <path d="M8 3v10M3 8h10" />
    </svg>
  );
}

function PencilGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" aria-hidden="true">
      <path d="M10.8 2.6l2.6 2.6-7.3 7.3-3 .7.7-3z" />
    </svg>
  );
}

function TrashGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M2.5 4.5h11M6 4.5V2.8h4v1.7M4.2 4.5v8.2c0 .7.5 1.3 1.2 1.3h5.2c.7 0 1.2-.6 1.2-1.3V4.5" />
      <path d="M6.6 7.2v4.4M9.4 7.2v4.4" />
    </svg>
  );
}

function StarGlyph({ filled = false }: { filled?: boolean }) {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill={filled ? 'currentColor' : 'none'} stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" aria-hidden="true">
      <path d="M8 1.8l1.8 3.7 4.1.6-3 2.9.7 4.1L8 11.2l-3.6 1.9.7-4.1-3-2.9 4.1-.6z" />
    </svg>
  );
}

function ChevronGlyph({ up = false }: { up?: boolean }) {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d={up ? 'M4 10l4-4 4 4' : 'M4 6l4 4 4-4'} />
    </svg>
  );
}

function ContextGlyph() {
  return (
    <svg width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true">
      <rect x="2.2" y="3.2" width="11.6" height="9.6" rx="1.4" />
      <path d="M5.2 3.2v9.6M10.8 3.2v9.6" />
    </svg>
  );
}

function ImageGlyph() {
  return (
    <svg width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="2" y="2.5" width="12" height="11" rx="1.5" />
      <circle cx="5.6" cy="6" r="1.2" />
      <path d="M2.8 12.2l3.6-3.6 2.5 2.5 2-2 2.3 2.3" />
    </svg>
  );
}

function ReasoningGlyph() {
  return (
    <svg width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M6.2 2.5a3.5 3.5 0 0 0-3.4 4.4A2.8 2.8 0 0 0 4 12.3a3.2 3.2 0 0 0 4.2 1.1V2.5z" />
      <path d="M9.8 2.5a3.5 3.5 0 0 1 3.4 4.4 2.8 2.8 0 0 1-1.2 5.4 3.2 3.2 0 0 1-4.2 1.1V2.5z" />
    </svg>
  );
}

function HistoryGlyph() {
  return (
    <svg width="11" height="11" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M2.5 8a5.5 5.5 0 1 0 1.6-3.9" />
      <path d="M2.5 2.8v3.6H6" />
      <path d="M8 5.4V8l1.8 1.1" />
    </svg>
  );
}

function CheckGlyph() {
  return (
    <svg width="10" height="10" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M3.4 8.6l3 3 6.2-6.8" />
    </svg>
  );
}

function SparkleGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
      <path d="M8 1.2l1.7 4.6 4.6 1.7-4.6 1.7L8 13.8 6.3 9.2 1.7 7.5l4.6-1.7z" />
    </svg>
  );
}

function RefreshGlyph() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M13.3 8a5.3 5.3 0 1 1-1.6-3.8" />
      <path d="M13.5 1.9v2.9h-2.9" />
    </svg>
  );
}

/** Shared modal chrome for the settings dialogs. */
function SettingsModal({
  title,
  wide,
  large,
  extraLarge,
  hideFooter,
  cardClass,
  footer,
  onClose,
  children,
}: {
  title: string;
  wide?: boolean;
  large?: boolean;
  extraLarge?: boolean;
  // 弹窗自带底部操作（如「添加模型」的 关闭/添加）时隐藏这里的页脚关闭，避免重复。
  hideFooter?: boolean;
  /** 额外的卡片级样式类（例如为模型表单定制更紧凑的宽度与主题色） */
  cardClass?: string;
  /** 自定义底部操作区（与标准 modal-footer 对齐） */
  footer?: ComponentChildren;
  onClose: () => void;
  children: ComponentChildren;
}) {
  const { t } = useSettings();
  const mountTimeRef = useRef(Date.now());

  // 遮罩空白处点击关闭：仅在「按下」与「松开」都落在遮罩本身时生效，避免拖拽划词误关。
  // 挂载前 150ms 忽略外部点击，防双层弹窗点击穿透。
  const backdropDismiss = useBackdropDismiss(() => {
    if (Date.now() - mountTimeRef.current < 150) return;
    onClose();
  });
  const sizeClass = extraLarge
    ? ' modal-card-xl'
    : large
    ? ' modal-card-lg'
    : wide
    ? ''
    : ' modal-card-sm';
  const modalContent = (
    <div
      class="modal-overlay"
      {...backdropDismiss}
      style={{ zIndex: 99999 }}
    >
      <div class={'modal-card' + sizeClass + (cardClass ? ' ' + cardClass : '')} onClick={(e) => e.stopPropagation()}>
        <div class="modal-header">
          <h3>{title}</h3>
          <button class="ghost-btn modal-close" onClick={onClose} aria-label={t('settings.close')}>
            ×
          </button>
        </div>
        <div class="modal-body">{children}</div>
        {footer ? (
          <div class="modal-footer">{footer}</div>
        ) : !hideFooter && (
          <div class="modal-footer">
            <button class="btn" onClick={onClose}>
              {t('settings.close')}
            </button>
          </div>
        )}
      </div>
    </div>
  );

  return typeof document !== 'undefined' ? createPortal(modalContent, document.body) : modalContent;
}

export function ThemeDialog({ onClose }: { onClose: () => void }) {
  const { theme, setTheme, t } = useSettings();
  const options: { value: Theme; label: string }[] = [
    { value: 'light', label: t('settings.theme.light') },
    { value: 'dark', label: t('settings.theme.dark') },
    { value: 'system', label: t('settings.theme.system') },
  ];
  return (
    <SettingsModal title={t('settings.menuTheme')} onClose={onClose}>
      <div class="field-group">
        <span class="modal-label">{t('settings.theme')}</span>
        <div class="segmented">
          {options.map((o) => (
            <button
              key={o.value}
              class={'segmented-btn' + (theme === o.value ? ' active' : '')}
              onClick={() => setTheme(o.value)}
              type="button"
            >
              {o.label}
            </button>
          ))}
        </div>
      </div>
    </SettingsModal>
  );
}

export function LanguageDialog({ onClose }: { onClose: () => void }) {
  const { lang, setLang, t } = useSettings();
  const options = languageOptions;
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState(false);
  const chooseLanguage = async (next: Lang) => {
    if (saving) return;
    setSaving(true);
    setError(false);
    try {
      await setLang(next);
    } catch {
      setError(true);
    } finally {
      setSaving(false);
    }
  };
  return (
    <SettingsModal title={t('settings.menuLang')} onClose={onClose}>
      <div class="field-group">
        <span class="modal-label">{t('settings.language')}</span>
        <div class="segmented-language-grid">
          {options.map((o) => (
            <button
              key={o.value}
              class={'segmented-language-btn' + (lang === o.value ? ' active' : '')}
              onClick={() => void chooseLanguage(o.value)}
              disabled={saving}
              type="button"
            >
              <span class="lang-btn-name">{o.label}</span>
              {lang === o.value && <span class="lang-btn-check">✓</span>}
            </button>
          ))}
        </div>
        {error && <p role="alert">{t('settings.languageSaveFailed')}</p>}
      </div>
    </SettingsModal>
  );
}

/** 提供商账号编辑弹窗 */
function AccountFormDialog({
  editing,
  catalog,
  endpoints = [],
  onClose,
  onSaved,
}: {
  editing?: AccountInfo;
  catalog: ProviderCatalog;
  endpoints?: EndpointInfo[];
  onClose: () => void;
  onSaved: (accountId?: string) => void;
}) {
  const { t } = useSettings();
  const isEdit = !!editing;
  const originalId = editing?.id ?? '';
  const initialProvider = catalog.providers.find((entry) => entry.id === editing?.provider)
    ?? catalog.providers.find((entry) => entry.id === 'custom')
    ?? catalog.providers[0];
  const initialProtocol = catalog.protocols.find((entry) => entry.id === editing?.protocol)
    ?? catalog.protocols.find((entry) => entry.id === editing?.type)
    ?? catalog.protocols.find((entry) => entry.id === initialProvider?.default_protocol)
    ?? catalog.protocols[0];
  const [id, setId] = useState(editing?.id ?? '');
  const [provider, setProvider] = useState(initialProvider?.id ?? 'custom');
  const [type, setType] = useState(initialProtocol?.id ?? 'chat-completions');
  const defaultEndpoint = editing?.default_endpoint
    ? endpoints.find((endpoint) => endpoint.id === editing.default_endpoint)
    : endpoints.find((endpoint) => endpoint.account === editing?.id);
  const [baseUrl, setBaseUrl] = useState(
    defaultEndpoint?.base_url ?? editing?.base_url ?? initialProvider?.default_base_url ?? '',
  );
  const [apiKey, setApiKey] = useState('');
  const [skipTls, setSkipTls] = useState(Boolean(editing?.skip_tls_verify));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ctrlSaveActionRef = useRef<() => void>(() => {});
  const providerOptions = useMemo<SelectOption<string>[]>(() => catalog.providers.map((entry) => ({
    value: entry.id,
    label: entry.id === 'custom' ? t('settings.customProvider') : entry.display_name,
  })), [catalog.providers, t]);
  const protocolOptions = useMemo<SelectOption<string>[]>(() => catalog.protocols.map((entry) => ({
    value: entry.id,
    label: entry.display_name,
  })), [catalog.protocols]);

  const handleProviderChange = (nextProvider: string) => {
    setProvider(nextProvider);
    const descriptor = catalog.providers.find((entry) => entry.id === nextProvider);
    if (descriptor) {
      setType(descriptor.default_protocol);
      if (!isEdit) setBaseUrl(descriptor.default_base_url ?? '');
    }
  };

  const handleTypeChange = (nextType: string) => {
    setType(nextType);
    if (normalizeProviderType(nextType) === 'gemini') {
      setBaseUrl((prev) => normalizeGeminiBaseUrl(prev));
    }
  };

  const normalizeCurrentGeminiUrl = () => {
    if (normalizeProviderType(type) === 'gemini') {
      setBaseUrl((prev) => normalizeGeminiBaseUrl(prev));
    }
  };

  const handleSave = async () => {
    const trimmedId = id.trim();
    if (!trimmedId) {
      setError(t('settings.nameModelRequired'));
      return;
    }
    const rawBaseUrl = baseUrl.trim();
    const resolvedBaseUrl =
      normalizeProviderType(type) === 'gemini'
        ? normalizeGeminiBaseUrl(rawBaseUrl)
        : rawBaseUrl;
    if (resolvedBaseUrl !== baseUrl) {
      setBaseUrl(resolvedBaseUrl);
    }
    setSaving(true);
    setError(null);
    try {
      if (isEdit) {
        const saved = await createOrUpdateAccount(originalId, {
          id: trimmedId,
          deduplicate: true,
          provider: isEdit && editing?.provider && !catalog.providers.some((entry) => entry.id === editing.provider)
            ? undefined
            : provider,
          protocol: type,
          base_url: resolvedBaseUrl || undefined,
          clear_base_url: !resolvedBaseUrl,
          api_key: apiKey.trim() || undefined,
          skip_tls_verify: skipTls,
        });
        onSaved(saved?.id || trimmedId);
      } else {
        const result = await setupProvider({
          account: {
            id: trimmedId,
            provider,
            protocol: type,
            api_key: apiKey.trim() || undefined,
            base_url: resolvedBaseUrl || undefined,
          },
          endpoints: resolvedBaseUrl ? [{
            id: `${trimmedId}-default`,
            account: trimmedId,
            protocol: type,
            base_url: resolvedBaseUrl,
          }] : [],
        });
        onSaved(result.account_id);
      }
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  ctrlSaveActionRef.current = () => {
    if (saving) return;
    void handleSave();
  };

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      if (e.key.toLowerCase() !== 's') return;
      e.preventDefault();
      e.stopPropagation();
      ctrlSaveActionRef.current();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  return (
    <SettingsModal
      title={isEdit ? t('settings.editAccount') : t('settings.addAccount')}
      large
      cardClass="provider-form-card"
      onClose={onClose}
      footer={
        <>
          <button class="btn provider-form-cancel-btn" type="button" onClick={onClose} disabled={saving}>
            {t('settings.close')}
          </button>
          <button
            class="btn btn-primary settings-save-shortcut-btn provider-form-save-btn"
            type="button"
            onClick={handleSave}
            disabled={saving}
          >
            <span>{saving ? t('settings.saving') : t('settings.save')}</span>
            <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
              Ctrl + S
            </span>
          </button>
        </>
      }
    >
      {/* 与「添加 / 编辑模型」同一套行结构：标题在左、控件在右，窗口变宽时控件列仍然对齐 */}
      <div class="provider-form">
        <section class="provider-form-section">
          <div class="ds-settings-list">
            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.accountName')}</span>
              </div>
              <div class="ds-setting-control">
                <input
                  class="menu-input"
                  type="text"
                  aria-label={t('settings.accountName')}
                  placeholder={t('settings.accountNamePlaceholder')}
                  value={id}
                  onInput={(e) => setId((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.provider')}</span>
              </div>
              <div class="ds-setting-control">
                <Select
                  portal
                  ariaLabel={t('settings.provider')}
                  value={provider}
                  options={providerOptions}
                  onChange={handleProviderChange}
                  disabled={isEdit}
                />
              </div>
            </div>

            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.providerType')}</span>
              </div>
              <div class="ds-setting-control">
                <Select
                  portal
                  ariaLabel={t('settings.providerType')}
                  value={type}
                  options={protocolOptions}
                  onChange={handleTypeChange}
                />
              </div>
            </div>

            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.baseUrl')}</span>
              </div>
              <div class="ds-setting-control">
                <input
                  class="menu-input"
                  type="text"
                  aria-label={t('settings.baseUrl')}
                  placeholder={
                    normalizeProviderType(type) === 'gemini'
                      ? 'https://generativelanguage.googleapis.com/v1beta'
                      : 'https://api.openai.com/v1'
                  }
                  value={baseUrl}
                  onInput={(e) => setBaseUrl((e.target as HTMLInputElement).value)}
                  onBlur={normalizeCurrentGeminiUrl}
                />
              </div>
            </div>

            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.apiKeyInput')}</span>
              </div>
              <div class="ds-setting-control">
                <input
                  class="menu-input"
                  type="password"
                  aria-label={t('settings.apiKeyInput')}
                  placeholder={isEdit ? t('settings.apiKeyKeep') : 'sk-…'}
                  value={apiKey}
                  onInput={(e) => setApiKey((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
          </div>
        </section>

        {error && <div class="modal-error">{error}</div>}
      </div>
    </SettingsModal>
  );
}

function EndpointFormDialog({
  editing,
  defaultAccount,
  accounts,
  catalog,
  onClose,
  onSaved,
}: {
  editing?: EndpointInfo;
  defaultAccount?: string;
  accounts: AccountInfo[];
  catalog: ProviderCatalog;
  onClose: () => void;
  onSaved: () => void;
}) {
  const { t } = useSettings();
  const [account, setAccount] = useState(editing?.account ?? defaultAccount ?? accounts[0]?.id ?? '');
  const [protocol, setProtocol] = useState(
    editing?.protocol ?? catalog.protocols[0]?.id ?? 'chat-completions',
  );
  const [baseUrl, setBaseUrl] = useState(editing?.base_url ?? '');
  const [setDefault, setSetDefault] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const accountOptions = useMemo<SelectOption<string>[]>(() => accounts.map((entry) => ({
    value: entry.id,
    label: entry.id,
  })), [accounts]);
  const protocolOptions = useMemo<SelectOption<string>[]>(() => catalog.protocols.map((entry) => ({
    value: entry.id,
    label: entry.display_name,
  })), [catalog.protocols]);

  const handleSave = async () => {
    if (!account || !baseUrl.trim()) {
      setError(t('settings.allRequired'));
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const body = {
        id: editing?.id ?? `${account}-endpoint`,
        account,
        protocol,
        base_url: protocol === 'gemini' ? normalizeGeminiBaseUrl(baseUrl) : baseUrl.trim(),
        set_default: setDefault || undefined,
      };
      if (editing) await updateProviderEndpoint(editing.id, body);
      else await createProviderEndpoint(body);
      onSaved();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <SettingsModal
      title={editing ? t('settings.editEndpoint') : t('settings.addEndpoint')}
      large
      onClose={onClose}
      footer={
        <>
          <button class="btn" type="button" onClick={onClose} disabled={saving}>{t('settings.close')}</button>
          <button class="btn btn-primary" type="button" onClick={() => void handleSave()} disabled={saving || accounts.length === 0}>
            {saving ? t('settings.saving') : t('settings.save')}
          </button>
        </>
      }
    >
      <div class="provider-form">
        <section class="provider-form-section">
          <div class="ds-settings-list">
            <div class="ds-setting-row">
              <div class="ds-setting-info"><span class="ds-setting-title">{t('settings.accountSelect')}</span></div>
              <div class="ds-setting-control">
                <Select portal ariaLabel={t('settings.accountSelect')} value={account} options={accountOptions}
                  onChange={setAccount} disabled={Boolean(editing)} />
              </div>
            </div>
            <div class="ds-setting-row">
              <div class="ds-setting-info"><span class="ds-setting-title">{t('settings.providerType')}</span></div>
              <div class="ds-setting-control">
                <Select portal ariaLabel={t('settings.providerType')} value={protocol} options={protocolOptions}
                  onChange={(next) => {
                    setProtocol(next);
                    if (next === 'gemini') setBaseUrl((prev) => normalizeGeminiBaseUrl(prev));
                  }} />
              </div>
            </div>
            <div class="ds-setting-row">
              <div class="ds-setting-info"><span class="ds-setting-title">{t('settings.baseUrl')}</span></div>
              <div class="ds-setting-control">
                <input class="menu-input" type="text" aria-label={t('settings.baseUrl')} value={baseUrl}
                  onInput={(e) => setBaseUrl((e.target as HTMLInputElement).value)} />
              </div>
            </div>
            <div class="ds-setting-row">
              <div class="ds-setting-info"><span class="ds-setting-title">{t('settings.defaultEndpoint')}</span></div>
              <div class="ds-setting-control">
                <label class="ds-switch">
                  <input type="checkbox" class="ds-switch-input" aria-label={t('settings.defaultEndpoint')}
                    checked={setDefault} onChange={(e) => setSetDefault((e.target as HTMLInputElement).checked)} />
                  <span class="ds-switch-track" aria-hidden="true"><span class="ds-switch-thumb" /></span>
                </label>
              </div>
            </div>
          </div>
        </section>
        {error && <div class="modal-error">{error}</div>}
      </div>
    </SettingsModal>
  );
}

function notifyConfigChange() {
  invalidateConfigCache();
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent('jeikcode:config-reloaded'));
    window.dispatchEvent(new CustomEvent('jeikcode:reload-models'));
  }
}

function buildRoleModelOptions(providers: ProviderInfo[], emptyLabel: string): SelectOption<string>[] {
  return [
    { value: '', label: emptyLabel, selectedLabel: emptyLabel, title: emptyLabel },
    ...providers.map((p) => {
      const displayName = providerDisplayName(p);
      const fullTitle = p.account ? `${p.account} / ${displayName}` : displayName;
      return {
        value: p.name,
        selectedLabel: displayName,
        title: fullTitle,
        label: (
          <span class="cfg-role-option-main">
            <span class="cfg-role-option-name">{displayName}</span>
            {p.account && <span class="cfg-role-option-account">{p.account}</span>}
          </span>
        ),
      };
    }),
  ];
}

export function ModelConfigView({ onDone }: { onDone?: () => void }) {
  const { t } = useSettings();
  const [config, setConfig] = useState<ConfigInfo | null>(() => peekConfigCache());
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reloading, setReloading] = useState(false);
  const [catalog, setCatalog] = useState<ProviderCatalog>({ providers: [], protocols: [] });

  // 折叠状态（按 accountId 控制，默认全部展开；持久化至 localStorage 跨打开记忆）
  const [collapsedAccounts, setCollapsedAccounts] = useState<Record<string, boolean>>(
    () => loadSettingsUiState().models?.collapsedAccounts || {},
  );

  // 弹窗状态
  const [showAddModel, setShowAddModel] = useState(false);
  const [addModelDefaultAccount, setAddModelDefaultAccount] = useState<string | undefined>(undefined);
  const [editModelTarget, setEditModelTarget] = useState<ProviderInfo | null>(null);
  const [deleteModelTarget, setDeleteModelTarget] = useState<ProviderInfo | null>(null);

  const [editAccountTarget, setEditAccountTarget] = useState<AccountInfo | null>(null);
  const [showAddAccount, setShowAddAccount] = useState(false);
  const [deleteAccountTarget, setDeleteAccountTarget] = useState<string | null>(null);
  const [addEndpointAccount, setAddEndpointAccount] = useState<string | undefined>(undefined);
  const [editEndpointTarget, setEditEndpointTarget] = useState<EndpointInfo | null>(null);
  const [deleteEndpointTarget, setDeleteEndpointTarget] = useState<EndpointInfo | null>(null);
  const [visionRole, setVisionRole] = useState<string>('');
  const [evaluatorRole, setEvaluatorRole] = useState<string>('');
  const [roleSaving, setRoleSaving] = useState(false);
  const [roleSaved, setRoleSaved] = useState(false);
  // 本面板自己触发的 config-reloaded 已在 reload() 里拿到最新快照，跳过自监听造成的重复拉取。
  const selfNotifyRef = useRef(false);

  const loadAuxiliaryRoles = () => {
    getGeneralConfigSettings()
      .then((res) => {
        setVisionRole(res.vision_preprocessor_provider || '');
        setEvaluatorRole(res.evaluator_provider || '');
      })
      .catch(() => {});
  };

  const reload = (notify = false) => {
    setLoadError(null);
    setReloading(true);
    invalidateConfigCache();
    return getConfig()
      .then((cfg) => {
        setConfig(cfg);
        if (notify) {
          selfNotifyRef.current = true;
          try {
            notifyConfigChange();
          } finally {
            selfNotifyRef.current = false;
          }
        }
      })
      .catch((e: unknown) => {
        const raw = e instanceof Error ? e.message : String(e);
        const auth = /401|unauthorized|access token/i.test(raw);
        setLoadError(auth ? t('settings.authFailed') : raw);
      })
      .finally(() => {
        setReloading(false);
      });
  };

  useEffect(() => {
    void reload();
    loadAuxiliaryRoles();
    getProviderCatalog()
      .then((next) => setCatalog(next))
      .catch((e: unknown) => setLoadError(e instanceof Error ? e.message : String(e)));
  }, []);

  // Another instance may change the model catalog / default selection. The
  // server already broadcasts `config_reloaded`; re-read this pane in place so
  // the dialog never shows (or saves back) a stale snapshot.
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const refresh = () => {
      if (selfNotifyRef.current) return;
      invalidateConfigCache();
      getConfig()
        .then((cfg) => {
          setConfig(cfg);
        })
        .catch(() => {});
      loadAuxiliaryRoles();
    };
    window.addEventListener('jeikcode:config-reloaded', refresh);
    return () => window.removeEventListener('jeikcode:config-reloaded', refresh);
  }, []);

  const updateAuxiliaryRoles = async (nextVision: string, nextEvaluator: string) => {
    setVisionRole(nextVision);
    setEvaluatorRole(nextEvaluator);
    setRoleSaving(true);
    setRoleSaved(false);
    try {
      await postGeneralConfigSettings({
        vision_preprocessor_provider: nextVision || null,
        evaluator_provider: nextEvaluator || null,
      });
      setRoleSaved(true);
      window.setTimeout(() => setRoleSaved(false), 1800);
    } finally {
      setRoleSaving(false);
    }
  };

  // 设为默认：先在本地翻转标记（即时反馈，且稳定排序保证列表不跳位），再落库并回读权威快照。
  const activateModel = async (name: string) => {
    setConfig((prev) => (prev
      ? {
          ...prev,
          default_provider: name,
          providers: prev.providers.map((p) => (
            p.is_default === (p.name === name) ? p : { ...p, is_default: p.name === name }
          )),
        }
      : prev));
    try {
      await setDefaultProvider(name);
    } catch {
      /* 失败时直接回读服务端快照，撤销乐观更新 */
    }
    void reload(true);
  };

  const toggleCollapse = (accId: string) => {
    setCollapsedAccounts((prev) => ({ ...prev, [accId]: !prev[accId] }));
  };

  useEffect(() => {
    patchSettingsUiState({ models: { collapsedAccounts } });
  }, [collapsedAccounts]);

  // 按提供商账号归类模型
  const accountGroups = useMemo(() => {
    if (!config) return [];
    const accounts: AccountInfo[] = Array.isArray(config.accounts)
      ? config.accounts
      : (Object.values(config.accounts ?? {}) as AccountInfo[]);
    const providers: ProviderInfo[] = Array.isArray(config.providers)
      ? config.providers
      : (Object.values(config.providers ?? {}) as ProviderInfo[]);

    const groupMap = new Map<
      string,
      {
        account: AccountInfo;
        models: ProviderInfo[];
        endpoints: EndpointInfo[];
      }
    >();

    const endpoints: EndpointInfo[] = Array.isArray(config.endpoints)
      ? config.endpoints
      : (Object.values(config.endpoints ?? {}) as EndpointInfo[]);

    // 先填入所有已知账号
    for (const acc of accounts) {
      groupMap.set(acc.id, {
        account: acc,
        models: [],
        endpoints: endpoints.filter((endpoint) => endpoint.account === acc.id),
      });
    }

    // 归入模型
    for (const p of providers) {
      const accId = p.account || p.name;
      if (!groupMap.has(accId)) {
        groupMap.set(accId, {
          account: {
            id: accId,
            type: p.type,
            base_url: p.base_url,
            has_api_key: p.has_api_key,
            skip_tls_verify: p.skip_tls_verify,
            last_used_at: p.last_used_at,
            created_at: p.created_at,
          },
          models: [],
          endpoints: [],
        });
      }
      groupMap.get(accId)!.models.push(p);
    }

    // 稳定排序：只按名称。管理面板里“设为默认 / 最近使用”不能改变分组先后，否则每次激活都会整组跳位。
    return sortProviderGroupsByAccountId(Array.from(groupMap.values()));
  }, [config]);

  const [searchQuery, setSearchQuery] = useState('');

  const defaultModelDisplay = useMemo(() => {
    if (!config?.default_provider) return t('settings.notSet');
    const matched = config.providers.find((p) => p.name === config.default_provider);
    if (!matched) return config.default_provider;
    const label = providerDisplayName(matched);
    return matched.account && matched.display_name
      ? `${matched.account} · ${label}`
      : label;
  }, [config, t]);

  const filteredAccountGroups = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return accountGroups;
    return accountGroups
      .map((group) => {
        const accMatch =
          group.account.id.toLowerCase().includes(q) ||
          group.account.type.toLowerCase().includes(q) ||
          (group.account.provider && group.account.provider.toLowerCase().includes(q)) ||
          (group.account.base_url && group.account.base_url.toLowerCase().includes(q)) ||
          group.endpoints.some((endpoint) =>
            endpoint.id.toLowerCase().includes(q) ||
            endpoint.protocol.toLowerCase().includes(q) ||
            endpoint.base_url.toLowerCase().includes(q)
          );
        const matchingModels = group.models.filter(
          (m) =>
            providerDisplayName(m).toLowerCase().includes(q) ||
            m.name.toLowerCase().includes(q) ||
            m.model.toLowerCase().includes(q) ||
            m.type.toLowerCase().includes(q)
        );
        if (accMatch) return group;
        if (matchingModels.length > 0) {
          return { ...group, models: matchingModels };
        }
        return null;
      })
      .filter((g): g is NonNullable<typeof g> => g !== null);
  }, [accountGroups, searchQuery]);

  const allCollapsed =
    filteredAccountGroups.length > 0 &&
    filteredAccountGroups.every((g) => Boolean(collapsedAccounts[g.account.id]));

  const toggleAllCollapse = () => {
    const next: Record<string, boolean> = {};
    const target = !allCollapsed;
    for (const g of accountGroups) {
      next[g.account.id] = target;
    }
    setCollapsedAccounts(next);
  };

  return (
    <>
      <div class="field-group" style={{ gap: '14px' }}>
        {loadError && (
          <div class="modal-error" style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: '12px' }}>
            <span>{t('settings.loadFailed')}: {loadError}</span>
            <button
              type="button"
              class="btn"
              disabled={reloading}
              onClick={() => void reload()}
            >
              {t('common.retry')}
            </button>
          </div>
        )}
        {!config && !loadError && <div class="modal-loading">{t('settings.loading')}</div>}
        {config && (
          <>
            {/* Overview / Header Card */}
            <div class="model-config-overview">
              <div class="model-config-overview-top">
                <div class="model-config-overview-info">
                  <div class="model-config-overview-title">
                    <span>{t('settings.tabModels')}</span>
                  </div>
                </div>

                <div class="model-config-overview-actions">
                  <button
                    class="btn btn-primary model-config-action-btn"
                    type="button"
                    onClick={() => {
                      setAddModelDefaultAccount(undefined);
                      setShowAddModel(true);
                    }}
                  >
                    <PlusGlyph />
                    <span>{t('settings.addModel')}</span>
                  </button>
                  <button
                    class="btn model-config-action-btn"
                    type="button"
                    onClick={() => setShowAddAccount(true)}
                  >
                    <PlusGlyph />
                    <span>{t('settings.addAccount')}</span>
                  </button>
                </div>
              </div>

              <div class="model-config-overview-stats">
                <div
                  class="model-config-stat-chip default-provider"
                  title={config.default_provider || t('settings.activeDefaultModel')}
                >
                  <StarGlyph filled />
                  <strong>{defaultModelDisplay}</strong>
                </div>
                <div class="model-config-stat-chip">
                  <span>{t('settings.statsProviders', { n: accountGroups.length })}</span>
                </div>
                <div class="model-config-stat-chip">
                  <span>{t('settings.statsModels', { n: config.providers?.length ?? 0 })}</span>
                </div>
                {config.path && (
                  <div class="model-config-stat-chip config-path" title={config.path}>
                    <span>{config.path}</span>
                  </div>
                )}
              </div>
            </div>

            {/* Toolbar: Search + Controls */}
            <div class="model-config-toolbar">
              <div class="model-config-search-box">
                <span class="model-config-search-icon" aria-hidden="true">
                  <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round">
                    <circle cx="7" cy="7" r="4.5" />
                    <path d="M10.5 10.5L14 14" />
                  </svg>
                </span>
                <input
                  class="model-config-search-input"
                  type="text"
                  placeholder={t('settings.searchPlaceholder')}
                  value={searchQuery}
                  onInput={(e) => setSearchQuery((e.target as HTMLInputElement).value)}
                />
                {searchQuery && (
                  <button
                    class="model-config-search-clear"
                    type="button"
                    onClick={() => setSearchQuery('')}
                    title={t('common.clear')}
                  >
                    ×
                  </button>
                )}
              </div>

              <div class="model-config-toolbar-actions">
                <button
                  class="model-config-fold-btn"
                  type="button"
                  onClick={toggleAllCollapse}
                  title={allCollapsed ? t('settings.expandAll') : t('settings.collapseAll')}
                  aria-label={allCollapsed ? t('settings.expandAll') : t('settings.collapseAll')}
                >
                  <ChevronGlyph up={!allCollapsed} />
                </button>
              </div>
            </div>

            {/* Providers & Models List */}
            <div class="provider-list">
              {filteredAccountGroups.length === 0 && (
                <div class="model-config-empty">
                  <span>{t('settings.noSearchResults')}</span>
                  {searchQuery && (
                    <button
                      class="provider-group-btn"
                      type="button"
                      onClick={() => setSearchQuery('')}
                      style={{ marginTop: '6px' }}
                    >
                      {t('settings.resetSearch')}
                    </button>
                  )}
                </div>
              )}

              {filteredAccountGroups.map(({ account, models, endpoints }) => {
                const isCollapsed = Boolean(collapsedAccounts[account.id]);
                const tag = protocolTag(account.type);
                const hasDefault = models.some((m) => m.is_default);
                return (
                  <div key={account.id} class="provider-group">
                    <div
                      class="provider-group-header"
                      onClick={() => toggleCollapse(account.id)}
                    >
                      <div class="provider-group-info">
                        <span class={`provider-group-toggle ${!isCollapsed ? 'open' : ''}`}>
                          ▶
                        </span>
                        <span class="provider-group-title" title={account.base_url || account.id}>
                          {account.id}
                        </span>
                        {tag && (
                          <span class={`provider-group-badge proto-${tag.tone}`} title={account.type}>
                            {tag.label}
                          </span>
                        )}
                        <span
                          class="provider-group-count"
                          title={t('settings.modelsCount', { n: models.length })}
                          aria-label={t('settings.modelsCount', { n: models.length })}
                        >
                          {models.length}
                        </span>
                        {hasDefault && (
                          <span class="provider-group-default-tag" title={t('settings.activeDefaultModel')}>
                            <StarGlyph filled />
                            <span>{t('settings.default')}</span>
                          </span>
                        )}
                      </div>

                      <div class="provider-group-meta-actions" onClick={(e) => e.stopPropagation()}>
                        <div class="provider-group-actions">
                          <button
                            class="provider-group-icon-btn btn-accent"
                            type="button"
                            onClick={() => {
                              setAddModelDefaultAccount(account.id);
                              setShowAddModel(true);
                            }}
                            title={t('settings.addModel')}
                            aria-label={t('settings.addModel')}
                          >
                            <PlusGlyph />
                          </button>
                          <button
                            class="provider-group-icon-btn"
                            type="button"
                            onClick={() => setEditAccountTarget(account)}
                            title={t('settings.edit')}
                            aria-label={t('settings.edit')}
                          >
                            <PencilGlyph />
                          </button>
                          <button
                            class="provider-group-icon-btn danger"
                            type="button"
                            onClick={() => setDeleteAccountTarget(account.id)}
                            title={t('settings.delete')}
                            aria-label={t('settings.delete')}
                          >
                            <TrashGlyph />
                          </button>
                        </div>
                      </div>
                    </div>

                    {!isCollapsed && (
                      <div class="provider-group-models">
                        <div class="provider-group-endpoints">
                          <div class="provider-group-endpoints-title">
                            <span>{t('settings.endpoints')}</span>
                            <button
                              class="provider-group-icon-btn btn-accent"
                              type="button"
                              onClick={() => setAddEndpointAccount(account.id)}
                              title={t('settings.addEndpoint')}
                              aria-label={t('settings.addEndpoint')}
                            >
                              <PlusGlyph />
                            </button>
                          </div>
                          {endpoints.length === 0 ? (
                            <div class="provider-group-empty"><span>{t('settings.noEndpoints')}</span></div>
                          ) : endpoints.map((endpoint) => {
                            const isDefault = account.default_endpoint === endpoint.id;
                            return (
                              <div class="model-row endpoint-row" key={endpoint.id}>
                                <div class="model-row-info">
                                  <span class="model-row-name" title={endpoint.base_url}>{endpoint.base_url}</span>
                                  <span class="model-row-id">{endpoint.protocol}</span>
                                  {isDefault && <span class="model-row-default-tag">{t('settings.default')}</span>}
                                </div>
                                <div class="model-row-actions" onClick={(e) => e.stopPropagation()}>
                                  {!isDefault && (
                                    <button
                                      class="model-row-icon-btn btn-accent"
                                      type="button"
                                      title={t('settings.defaultEndpoint')}
                                      aria-label={t('settings.defaultEndpoint')}
                                      onClick={() => void updateProviderEndpoint(endpoint.id, {
                                        id: endpoint.id,
                                        account: endpoint.account,
                                        protocol: endpoint.protocol,
                                        base_url: endpoint.base_url,
                                        set_default: true,
                                      }).then(() => reload(true)).catch((e: unknown) => {
                                        setLoadError(e instanceof Error ? e.message : String(e));
                                      })}
                                    >
                                      <StarGlyph />
                                    </button>
                                  )}
                                  <button class="model-row-icon-btn" type="button"
                                    title={t('settings.edit')} aria-label={t('settings.edit')}
                                    onClick={() => setEditEndpointTarget(endpoint)}>
                                    <PencilGlyph />
                                  </button>
                                  <button class="model-row-icon-btn danger" type="button"
                                    title={t('settings.delete')} aria-label={t('settings.delete')}
                                    onClick={() => setDeleteEndpointTarget(endpoint)}>
                                    <TrashGlyph />
                                  </button>
                                </div>
                              </div>
                            );
                          })}
                        </div>
                        {models.length === 0 ? (
                          <div class="provider-group-empty">
                            <span>{t('settings.noModels')}</span>
                          </div>
                        ) : (
                          sortModelsByLabel(models, (m) => m.name, providerDisplayName)
                            .map((p) => {
                              const modelTitle = providerDisplayName(p);
                              return (
                              <div
                                key={p.name}
                                class={'model-row' + (p.is_default ? ' default' : ' is-selectable')}
                                title={p.is_default ? undefined : t('settings.setAsDefault')}
                                onClick={(e) => {
                                  if (p.is_default) return;
                                  if ((e.target as HTMLElement).closest('button')) return;
                                  const selection = window.getSelection?.();
                                  if (selection && selection.toString().trim()) return;
                                  void activateModel(p.name);
                                }}
                              >
                                <div class="model-row-info">
                                  <span class="model-row-name">{modelTitle}</span>
                                  {p.is_default && (
                                    <span class="model-row-default-star" title={t('settings.default')}>
                                      <StarGlyph filled />
                                    </span>
                                  )}
                                  {p.model && p.model !== modelTitle && (
                                    <span class="model-row-id" title={p.model}>{p.model}</span>
                                  )}
                                </div>
                                <div class="model-row-side">
                                  {(p.context_window || p.supports_vision || p.reasoning_model || p.reasoning_history) && (
                                    <div class="model-row-meta">
                                      {p.context_window && (
                                        <span class="model-row-meta-item" title={t('settings.contextWindow')}>
                                          <ContextGlyph />
                                          <span class="pv">{fmtContextWindow(p.context_window)}</span>
                                        </span>
                                      )}
                                      {p.supports_vision && (
                                        <span class="model-row-meta-item" title={t('settings.supportsVision')}>
                                          <ImageGlyph />
                                        </span>
                                      )}
                                      {p.reasoning_model && (
                                        <span class="model-row-meta-item" title={t('settings.reasoningModel')}>
                                          <ReasoningGlyph />
                                          {p.reasoning_effort && (
                                            <span class="pv mono">{p.reasoning_effort}</span>
                                          )}
                                        </span>
                                      )}
                                      {p.reasoning_history && (
                                        <span class="model-row-meta-item" title={t('settings.reasoningHistory')}>
                                          <HistoryGlyph />
                                          <span class="pv mono">{p.reasoning_history}</span>
                                        </span>
                                      )}
                                    </div>
                                  )}
                                  <div class="model-row-actions" onClick={(e) => e.stopPropagation()}>
                                    {!p.is_default && (
                                      <button
                                        class="model-row-icon-btn btn-accent"
                                        type="button"
                                        onClick={() => void activateModel(p.name)}
                                        title={t('settings.setAsDefault')}
                                        aria-label={t('settings.setAsDefault')}
                                      >
                                        <StarGlyph />
                                      </button>
                                    )}
                                    <button
                                      class="model-row-icon-btn"
                                      type="button"
                                      onClick={() => setEditModelTarget(p)}
                                      title={t('settings.edit')}
                                      aria-label={t('settings.edit')}
                                    >
                                      <PencilGlyph />
                                    </button>
                                    <button
                                      class="model-row-icon-btn danger"
                                      type="button"
                                      onClick={() => setDeleteModelTarget(p)}
                                      title={t('settings.delete')}
                                      aria-label={t('settings.delete')}
                                    >
                                      <TrashGlyph />
                                    </button>
                                  </div>
                                </div>
                              </div>
                            );
                            })
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>

            {/* Auxiliary Model Roles (vision_preprocessor_provider & evaluator_provider) */}
            <div class="system-settings-card-box model-roles-card">
              <div class="model-roles-header">
                <div>
                  <div class="system-settings-box-title">{t('settings.modelRolesTitle')}</div>
                  <div class="ds-setting-desc">{t('settings.modelRolesDesc')}</div>
                </div>
                {roleSaved && (
                  <span class="system-settings-saved-hint" role="status">
                    ✓ {t('settings.savedSuccess')}
                  </span>
                )}
              </div>
              <div class="ds-settings-list">
                <div class="ds-setting-row">
                  <div class="ds-setting-info">
                    <span class="ds-setting-title">{t('settings.modelRoleVisionTitle')}</span>
                    <span class="ds-setting-desc">{t('settings.modelRoleVisionDesc')}</span>
                  </div>
                  <div class="ds-setting-control">
                    <Select
                      class="cfg-role-dropdown"
                      ariaLabel={t('settings.modelRoleVisionTitle')}
                      disabled={roleSaving}
                      value={visionRole}
                      options={buildRoleModelOptions(
                        (config.providers || []).filter((p) => p.supports_vision),
                        t('settings.modelRoleUnset'),
                      )}
                      onChange={(val) => {
                        void updateAuxiliaryRoles(val, evaluatorRole);
                      }}
                    />
                  </div>
                </div>
                <div class="ds-setting-row">
                  <div class="ds-setting-info">
                    <span class="ds-setting-title">{t('settings.modelRoleEvaluatorTitle')}</span>
                    <span class="ds-setting-desc">{t('settings.modelRoleEvaluatorDesc')}</span>
                  </div>
                  <div class="ds-setting-control">
                    <Select
                      class="cfg-role-dropdown"
                      ariaLabel={t('settings.modelRoleEvaluatorTitle')}
                      disabled={roleSaving}
                      value={evaluatorRole}
                      options={buildRoleModelOptions(
                        config.providers || [],
                        t('settings.modelRoleFollowDefault'),
                      )}
                      onChange={(val) => {
                        void updateAuxiliaryRoles(visionRole, val);
                      }}
                    />
                  </div>
                </div>
              </div>
            </div>
          </>
        )}
      </div>

    {showAddModel && (
      <ProviderFormDialog
        defaultAccount={addModelDefaultAccount}
        accounts={config?.accounts ?? []}
        endpoints={config?.endpoints ?? []}
        onClose={() => {
          setShowAddModel(false);
          setAddModelDefaultAccount(undefined);
        }}
        onSaved={(savedAccountId) => {
          setShowAddModel(false);
          setAddModelDefaultAccount(undefined);
          if (savedAccountId) {
            setCollapsedAccounts((prev) => ({ ...prev, [savedAccountId]: false }));
          }
          void reload(true);
        }}
      />
    )}

    {editModelTarget && (
      <ProviderFormDialog
        editing={editModelTarget}
        accounts={config?.accounts ?? []}
        endpoints={config?.endpoints ?? []}
        onClose={() => setEditModelTarget(null)}
        onSaved={(savedAccountId) => {
          setEditModelTarget(null);
          if (savedAccountId) {
            setCollapsedAccounts((prev) => ({ ...prev, [savedAccountId]: false }));
          }
          void reload(true);
        }}
      />
    )}

    {showAddAccount && (
      <AccountFormDialog
        catalog={catalog}
        endpoints={config?.endpoints ?? []}
        onClose={() => setShowAddAccount(false)}
        onSaved={(savedAccountId) => {
          setShowAddAccount(false);
          if (savedAccountId) {
            setCollapsedAccounts((prev) => ({ ...prev, [savedAccountId]: false }));
          }
          void reload(true);
        }}
      />
    )}

    {editAccountTarget && (
      <AccountFormDialog
        editing={editAccountTarget}
        catalog={catalog}
        endpoints={config?.endpoints ?? []}
        onClose={() => setEditAccountTarget(null)}
        onSaved={(savedAccountId) => {
          setEditAccountTarget(null);
          if (savedAccountId) {
            setCollapsedAccounts((prev) => ({ ...prev, [savedAccountId]: false }));
          }
          void reload(true);
        }}
      />
    )}

    {addEndpointAccount && (
      <EndpointFormDialog
        defaultAccount={addEndpointAccount}
        accounts={config?.accounts ?? []}
        catalog={catalog}
        onClose={() => setAddEndpointAccount(undefined)}
        onSaved={() => {
          setAddEndpointAccount(undefined);
          void reload(true);
        }}
      />
    )}

    {editEndpointTarget && (
      <EndpointFormDialog
        editing={editEndpointTarget}
        accounts={config?.accounts ?? []}
        catalog={catalog}
        onClose={() => setEditEndpointTarget(null)}
        onSaved={() => {
          setEditEndpointTarget(null);
          void reload(true);
        }}
      />
    )}

    {deleteEndpointTarget && (
      <ConfirmDialog
        title={t('settings.deleteTitle')}
        body={t('settings.deleteEndpointConfirm', { name: deleteEndpointTarget.id })}
        confirmLabel={t('settings.delete')}
        cancelLabel={t('common.cancel')}
        onConfirm={async () => {
          await deleteProviderEndpoint(deleteEndpointTarget.id);
          setDeleteEndpointTarget(null);
          reload(true);
        }}
        onClose={() => setDeleteEndpointTarget(null)}
      />
    )}

    {deleteModelTarget && (
      <ConfirmDialog
        title={t('settings.deleteTitle')}
        body={t('settings.deleteConfirm', {
          name: deleteModelTarget.account && deleteModelTarget.display_name
            ? `${deleteModelTarget.account} / ${providerDisplayName(deleteModelTarget)}`
            : providerDisplayName(deleteModelTarget),
        })}
        confirmLabel={t('settings.delete')}
        cancelLabel={t('common.cancel')}
        onConfirm={async () => {
          await deleteProvider(deleteModelTarget.name);
          reload(true);
        }}
        onClose={() => setDeleteModelTarget(null)}
      />
    )}

    {deleteAccountTarget && (
      <ConfirmDialog
        title={t('settings.deleteAccountTitle')}
        body={t('settings.deleteAccountConfirm', { name: deleteAccountTarget })}
        confirmLabel={t('settings.delete')}
        cancelLabel={t('common.cancel')}
        onConfirm={async () => {
          await deleteAccount(deleteAccountTarget);
          reload(true);
        }}
        onClose={() => setDeleteAccountTarget(null)}
      />
    )}
    </>
  );
}

export function ModelConfigDialog({ onClose }: { onClose: () => void }) {
  const { t } = useSettings();
  return (
    <SettingsModal title={t('settings.menuModel')} extraLarge onClose={onClose}>
      <ModelConfigView onDone={onClose} />
    </SettingsModal>
  );
}

/**
 * 「添加 / 编辑模型」弹窗。
 * 协议 / Base URL / API Key 只在提供商账号阶段配置；这里只选账号，并填写
 * 模型别名、模型 ID（可从上游刷新）、上下文与思考类设置。
 */
function cleanReasoningLevels(raw: string[] | null | undefined): string[] | null {
  if (!Array.isArray(raw) || raw.length === 0) return null;
  const seen = new Set<string>();
  const list: string[] = [];
  for (const item of raw) {
    if (typeof item !== 'string') continue;
    const level = item.trim().toLowerCase();
    if (level && !seen.has(level)) {
      seen.add(level);
      list.push(level);
    }
  }
  return list.length > 0 ? sortReasoningLevels(list) : null;
}

function ProviderFormDialog({
  editing,
  defaultAccount,
  accounts = [],
  endpoints = [],
  onClose,
  onSaved,
}: {
  editing?: ProviderInfo;
  defaultAccount?: string;
  accounts?: AccountInfo[];
  endpoints?: EndpointInfo[];
  onClose: () => void;
  onSaved: (accountId?: string) => void;
}) {
  const { t } = useSettings();
  const isEdit = !!editing;
  const formId = useId();
  const aliasInputId = `${formId}-alias`;
  const modelInputId = `${formId}-model`;

  const initialAccount =
    editing?.account ||
    defaultAccount ||
    (accounts.length > 0 ? accounts[0]!.id : '');
  const [account, setAccount] = useState<string>(initialAccount);
  const selectedAccount = accounts.find((a) => a.id === account);
  const [endpoint, setEndpoint] = useState(editing?.endpoint ?? '');

  const [name] = useState(editing?.name ?? '');
  const [nameInput, setNameInput] = useState(editing ? providerDisplayName(editing) : '');
  const [model, setModel] = useState(editing?.model ?? '');
  const [contextWindow, setContextWindow] = useState<number | ''>(
    editing?.context_window_override ?? '',
  );
  const [maxTokens, setMaxTokens] = useState<number | ''>(
    editing?.max_tokens ?? 65536,
  );
  const [supportsVision, setSupportsVision] = useState(Boolean(editing?.supports_vision));
  const [reasoningModel, setReasoningModel] = useState(Boolean(editing?.reasoning_model));
  const [reasoningEffort, setReasoningEffort] = useState(editing?.reasoning_effort ?? '');
  const [useFullReasoningLevels, setUseFullReasoningLevels] = useState(false);
  const [budgetEnabled, setBudgetEnabled] = useState(
    Boolean(editing?.thinking_budget && editing.thinking_budget > 0),
  );
  const [thinkingBudget, setThinkingBudget] = useState<number | ''>(
    editing?.thinking_budget ?? '',
  );
  const [budgetEditing, setBudgetEditing] = useState(false);
  const [budgetDraft, setBudgetDraft] = useState(() =>
    editing?.thinking_budget ? String(editing.thinking_budget) : '',
  );
  const budgetInputRef = useRef<HTMLInputElement | null>(null);
  const budgetEditPrevRef = useRef<{ enabled: boolean; value: number | '' }>({
    enabled: false,
    value: '',
  });
  const budgetCancelRef = useRef(false);
  const [reasoningHistory, setReasoningHistory] = useState(
    editing?.reasoning_history ?? 'exclude',
  );
  const [setDefault, setSetDefault] = useState(editing?.is_default ?? false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ctrlSaveActionRef = useRef<() => void>(() => {});

  const [candidates, setCandidates] = useState<UpstreamModel[]>([]);
  const [fetching, setFetching] = useState(false);
  const [fetchStatus, setFetchStatus] = useState<string | null>(null);
  const [capabilities, setCapabilities] = useState<ModelCapabilities | null>(null);
  const capabilityMemoRef = useRef(new Map<string, ModelCapabilities>());
  const capabilityRequestRef = useRef(0);
  const touchedRef = useRef({
    contextWindow: false,
    maxTokens: false,
    supportsVision: false,
    reasoningModel: false,
    reasoningHistory: false,
  });
  const [modelMenuOpen, setModelMenuOpen] = useState(false);

  useEffect(() => {
    if (!budgetEditing) return;
    const input = budgetInputRef.current;
    if (!input) return;
    input.focus();
    input.select();
  }, [budgetEditing]);

  // 推荐档位到达后即时替换下拉选项（按全局档位权重排序，不写入配置，保存时才落库）；
  // 默认展示云端推荐档位，也可在卡片内切换为软件内置全量档位；无推荐时回退已配置档位或全量档位。
  const recommendedReasoningLevels = useMemo(
    () => cleanReasoningLevels(capabilities?.reasoning_levels),
    [capabilities?.reasoning_levels],
  );
  const configuredReasoningLevels = useMemo(
    () => (isEdit && model.trim() === editing?.model.trim()
      ? cleanReasoningLevels(editing?.reasoning_levels)
      : null),
    [isEdit, editing?.model, editing?.reasoning_levels, model],
  );
  useEffect(() => {
    setUseFullReasoningLevels(false);
  }, [capabilities?.reasoning_levels, model]);
  const effectiveReasoningLevels = useMemo(() => {
    if (useFullReasoningLevels) return STANDARD_REASONING_LEVELS;
    return recommendedReasoningLevels ?? configuredReasoningLevels ?? STANDARD_REASONING_LEVELS;
  }, [recommendedReasoningLevels, configuredReasoningLevels, useFullReasoningLevels]);

  const reasoningEffortOptions = useMemo<SelectOption<string>[]>(() => {
    const options: SelectOption<string>[] = [
      { value: '', label: t('settings.effortDefault') },
    ];
    for (const level of effectiveReasoningLevels) {
      const key = `effort.${level}` as MsgKey;
      let label = level;
      try {
        const translated = t(key);
        if (translated && translated !== key) label = translated;
      } catch {
        label = level;
      }
      options.push({ value: level, label });
    }
    return options;
  }, [effectiveReasoningLevels, t]);

  useEffect(() => {
    if (!reasoningEffort) return;
    if (!effectiveReasoningLevels.includes(reasoningEffort.toLowerCase())) {
      setReasoningEffort('');
    }
  }, [effectiveReasoningLevels, reasoningEffort]);

  // 探活：用当前账号 key/url 按协议发一次极小「Hi」，展示 OK+延迟 / Failed。
  const [probing, setProbing] = useState(false);
  const [probeResult, setProbeResult] = useState<{
    ok: boolean;
    latencyMs: number;
    error?: string;
  } | null>(null);
  const [highlight, setHighlight] = useState(0);
  const modelWrapRef = useRef<HTMLDivElement | null>(null);

  const accountOptions = useMemo(
    () =>
      accounts.map((a) => ({
        value: a.id,
        label: a.base_url ? `${a.id} · ${a.protocol ?? a.type}` : `${a.id} (${a.protocol ?? a.type})`,
      })),
    [accounts],
  );
  const endpointOptions = useMemo<SelectOption<string>[]>(() => [
    { value: '', label: t('settings.accountDefaultEndpoint') },
    ...endpoints.filter((entry) => entry.account === account).map((entry) => ({
      value: entry.id,
      label: entry.base_url,
      selectedLabel: entry.base_url,
      title: `${entry.protocol} · ${entry.account}`,
    })),
  ], [account, endpoints, t]);
  const selectedEndpoint = endpoints.find((entry) => entry.id === endpoint && entry.account === account);

  const filtered = useMemo(() => {
    const q = model.trim().toLowerCase();
    if (!q) return candidates;
    return candidates.filter((entry) => entry.id.toLowerCase().includes(q));
  }, [candidates, model]);

  useEffect(() => {
    setHighlight(0);
  }, [model, candidates]);

  useEffect(() => {
    if (!modelMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (modelWrapRef.current && !modelWrapRef.current.contains(e.target as Node)) {
        setModelMenuOpen(false);
      }
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, [modelMenuOpen]);

  const applyCapabilities = (next: ModelCapabilities, force = false) => {
    // 未触碰上下文时保持“自动”，避免把推荐值显示成已显式覆盖。
    if (force && next.context_window !== null) setContextWindow(next.context_window);
    if (force || !touchedRef.current.maxTokens) {
      if (next.max_output_tokens !== null) setMaxTokens(next.max_output_tokens);
    }
    if (force || !touchedRef.current.supportsVision) {
      if (next.supports_vision !== null) setSupportsVision(next.supports_vision);
    }
    if (force || !touchedRef.current.reasoningModel) {
      if (next.reasoning_model !== null) setReasoningModel(next.reasoning_model);
    }
  };

  const queryCapabilities = async (
    modelId: string,
    options: { accountId?: string; endpointId?: string; force?: boolean } = {},
  ): Promise<ModelCapabilities | null> => {
    const id = modelId.trim();
    const accountId = options.accountId ?? selectedAccount?.id;
    if (!id || !accountId) return null;
    const accountInfo = accounts.find((entry) => entry.id === accountId);
    const endpointId = Object.prototype.hasOwnProperty.call(options, 'endpointId')
      ? options.endpointId
      : endpoint;
    const key = `${accountId}\n${endpointId ?? ''}\n${accountInfo?.protocol ?? accountInfo?.type ?? ''}\n${id}`;
    const requestId = ++capabilityRequestRef.current;
    if (!options.force) {
      const cached = capabilityMemoRef.current.get(key);
      if (cached) {
        setCapabilities(cached);
        if (!isEdit) applyCapabilities(cached);
        return cached;
      }
    }
    try {
      const next = await fetchModelCapabilities({
        account: accountId,
        endpoint: endpointId || undefined,
        provider_name: isEdit ? name : undefined,
        skip_tls_verify: accountInfo?.skip_tls_verify,
        model: id,
      });
      if (requestId !== capabilityRequestRef.current) return null;
      capabilityMemoRef.current.set(key, next);
      setCapabilities(next);
      if (!isEdit) applyCapabilities(next);
      return next;
    } catch {
      if (requestId === capabilityRequestRef.current) setCapabilities(null);
      return null;
    }
  };

  useEffect(() => {
    if (isEdit && model.trim() && selectedAccount) {
      void queryCapabilities(model, { accountId: selectedAccount.id });
    }
    // 编辑已有模型时打开弹窗即拉取本地推荐，便于下拉框直接展示推荐档位。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const adoptRecommendations = () => {
    if (!capabilities) return;
    applyCapabilities(capabilities, true);
    touchedRef.current = {
      contextWindow: capabilities.context_window !== null,
      maxTokens: capabilities.max_output_tokens !== null,
      supportsVision: capabilities.supports_vision !== null,
      reasoningModel: capabilities.reasoning_model !== null,
      reasoningHistory: false,
    };
  };

  const refreshUpstream = async () => {
    if (!selectedAccount) {
      setFetchStatus(t('settings.needAccountFirst'));
      return;
    }
    setFetching(true);
    setFetchStatus(t('settings.upstreamFetching'));
    setModelMenuOpen(true);
    try {
      const models = await fetchUpstreamModels({
        account: selectedAccount.id,
        endpoint: selectedEndpoint?.id,
        provider_name: isEdit ? name : undefined,
        skip_tls_verify: selectedAccount.skip_tls_verify,
      });
      setCandidates(models);
      capabilityMemoRef.current.clear();
      setCapabilities(null);
      setFetchStatus(
        models.length
          ? t('settings.upstreamLoaded', { n: models.length })
          : t('settings.upstreamEmpty'),
      );
      if (model.trim()) {
        void queryCapabilities(model, { accountId: selectedAccount.id, force: true });
      }
    } catch (e: unknown) {
      setCandidates([]);
      capabilityMemoRef.current.clear();
      setCapabilities(null);
      setFetchStatus(
        `${t('settings.upstreamFailed')}: ${e instanceof Error ? e.message : String(e)}`,
      );
    } finally {
      setFetching(false);
    }
  };

  const runProbe = async () => {
    if (!selectedAccount) {
      setFetchStatus(t('settings.needAccountFirst'));
      return;
    }
    const id = model.trim();
    if (!id) {
      setFetchStatus(t('settings.allRequired'));
      return;
    }
    setProbing(true);
    setProbeResult(null);
    try {
      const res = await probeUpstreamModel({
        account: selectedAccount.id,
        endpoint: selectedEndpoint?.id,
        provider_name: isEdit ? name : undefined,
        skip_tls_verify: selectedAccount.skip_tls_verify,
        model: id,
      });
      setProbeResult({ ok: res.ok, latencyMs: res.latency_ms, error: res.error });
    } catch (e: unknown) {
      setProbeResult({ ok: false, latencyMs: 0, error: e instanceof Error ? e.message : String(e) });
    } finally {
      setProbing(false);
    }
  };

  const pickModel = (id: string) => {
    setModel(id);
    if (!nameInput.trim()) {
      setNameInput(id);
    }
    setModelMenuOpen(false);
    void queryCapabilities(id);
  };

  const startBudgetEdit = () => {
    if (reasoningEffort === 'off') return;
    const prevValue = typeof thinkingBudget === 'number' && thinkingBudget > 0 ? thinkingBudget : '';
    budgetEditPrevRef.current = { enabled: budgetEnabled, value: prevValue };
    budgetCancelRef.current = false;
    const initial = budgetEnabled && prevValue !== ''
      ? prevValue
      : (DEFAULT_THINKING_BUDGETS[reasoningEffort] || 16384);
    setBudgetEnabled(true);
    setThinkingBudget(initial);
    setBudgetDraft(String(initial));
    setBudgetEditing(true);
  };

  const commitBudgetEdit = () => {
    if (budgetCancelRef.current) {
      budgetCancelRef.current = false;
      return;
    }
    const digits = budgetDraft.replace(/[^\d]/g, '');
    const parsed = digits ? parseInt(digits, 10) : NaN;
    if (Number.isFinite(parsed) && parsed > 0) {
      const normalized = Math.max(1024, parsed);
      setThinkingBudget(normalized);
      setBudgetDraft(String(normalized));
      setBudgetEnabled(true);
    } else {
      const prev = budgetEditPrevRef.current;
      const restoreValue = typeof prev.value === 'number' && prev.value > 0 ? prev.value : '';
      setBudgetEnabled(prev.enabled && restoreValue !== '');
      setThinkingBudget(restoreValue);
      setBudgetDraft(restoreValue === '' ? '' : String(restoreValue));
    }
    setBudgetEditing(false);
  };

  const cancelBudgetEdit = () => {
    budgetCancelRef.current = true;
    const prev = budgetEditPrevRef.current;
    const restoreValue = typeof prev.value === 'number' && prev.value > 0 ? prev.value : '';
    setBudgetEnabled(prev.enabled && restoreValue !== '');
    setThinkingBudget(restoreValue);
    setBudgetDraft(restoreValue === '' ? '' : String(restoreValue));
    setBudgetEditing(false);
  };

  const handleSave = async () => {
    const newName = nameInput.trim();
    if (!selectedAccount) {
      setError(t('settings.needAccountFirst'));
      return;
    }
    if (!newName || !model.trim()) {
      setError(t('settings.allRequired'));
      return;
    }
    setSaving(true);
    setError(null);
    const recommended = await queryCapabilities(model, { accountId: selectedAccount.id });
    const finalSupportsVision =
      !isEdit && !touchedRef.current.supportsVision && recommended?.supports_vision != null
        ? (recommended?.supports_vision ?? supportsVision)
        : supportsVision;
    const finalReasoningModel =
      !isEdit && !touchedRef.current.reasoningModel && recommended?.reasoning_model != null
        ? (recommended?.reasoning_model ?? reasoningModel)
        : reasoningModel;
    const isOff = reasoningEffort === 'off';
    const draftDigits = budgetDraft.replace(/[^\d]/g, '');
    const draftParsed = draftDigits ? parseInt(draftDigits, 10) : NaN;
    const effectiveBudget = budgetEditing && Number.isFinite(draftParsed) && draftParsed > 0
      ? Math.max(1024, draftParsed)
      : thinkingBudget;
    const advanced = {
      supports_vision: finalSupportsVision,
      reasoning_model: finalReasoningModel,
      reasoning_effort: finalReasoningModel && reasoningEffort ? reasoningEffort : null,
      reasoning_levels: finalReasoningModel
        ? (recommendedReasoningLevels
            ? (useFullReasoningLevels ? [...STANDARD_REASONING_LEVELS] : recommendedReasoningLevels)
            : configuredReasoningLevels)
        : null,
      reasoning_history: finalReasoningModel
        ? (isEdit && !touchedRef.current.reasoningHistory && !editing?.reasoning_history
            ? null
            : reasoningHistory)
        : null,
      thinking_enabled: finalReasoningModel ? !isOff : (isEdit ? null : undefined),
      // Only write an explicit disabled marker. "enabled" is protocol-specific
      // (Claude legacy budget, Kimi K2, ...), so the adapters decide the mode
      // from the model generation instead of this dialog forcing one.
      // On edit, explicitly send `null` when not off so a prior "disabled" marker clears.
      thinking_type: isOff ? 'disabled' : (isEdit ? null : undefined),
      thinking_budget: isOff
        ? 0
        : (finalReasoningModel && budgetEnabled && effectiveBudget !== ''
            ? Math.max(1024, Number(effectiveBudget))
            : null),
    };
    const resolvedContextWindow = touchedRef.current.contextWindow ? contextWindow : '';
    const resolvedMaxTokens =
      !isEdit && !touchedRef.current.maxTokens && recommended?.max_output_tokens != null
        ? recommended.max_output_tokens
        : maxTokens;
    const cwVal = resolvedContextWindow !== '' && Number(resolvedContextWindow) > 0
      ? Number(resolvedContextWindow)
      : undefined;
    const maxTokensVal = resolvedMaxTokens !== '' && Number(resolvedMaxTokens) > 0
      ? Number(resolvedMaxTokens)
      : null;
    const accountType = normalizeProviderType(
      selectedEndpoint?.protocol ?? selectedAccount.protocol ?? selectedAccount.type,
    );
    try {
      if (isEdit) {
        const updated = await updateProvider(name, {
          name: newName,
          allow_duplicate: true,
          model: model.trim(),
          account: selectedAccount.id,
          endpoint: selectedEndpoint?.id ?? null,
          context_window: cwVal,
          clear_context_window: touchedRef.current.contextWindow && cwVal === undefined,
          max_tokens: maxTokensVal,
          clear_max_tokens: maxTokensVal === null,
          ...advanced,
        });
        if (setDefault && !editing?.is_default) {
          await setDefaultProvider(updated.name || name);
        }
      } else {
        await createProvider({
          name: newName,
          allow_duplicate: true,
          type: accountType,
          model: model.trim(),
          account: selectedAccount.id,
          endpoint: selectedEndpoint?.id,
          context_window: cwVal,
          max_tokens: maxTokensVal,
          set_default: setDefault || undefined,
          ...advanced,
        });
      }
      onSaved(selectedAccount.id);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  ctrlSaveActionRef.current = () => {
    if (saving || accounts.length === 0) return;
    void handleSave();
  };

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      if (e.key.toLowerCase() !== 's') return;
      e.preventDefault();
      e.stopPropagation();
      ctrlSaveActionRef.current();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  // 上游/本地推荐可用时才展示「采用推荐设置」：它会一次性覆盖上下文、输出与能力开关。
  const hasRecommendations = Boolean(
    capabilities && (
      capabilities.context_window != null
      || capabilities.max_output_tokens != null
      || capabilities.supports_vision != null
      || capabilities.reasoning_model != null
    ),
  );

  return (
    <SettingsModal
      title={isEdit ? t('settings.editModel') : t('settings.addModel')}
      large
      cardClass="provider-form-card"
      onClose={onClose}
      footer={
        <>
          {hasRecommendations && (
            <button
              type="button"
              class="btn btn-ghost provider-form-adopt-btn"
              onClick={adoptRecommendations}
            >
              <SparkleGlyph />
              <span>{t('settings.adoptRecommendations')}</span>
            </button>
          )}
          <button class="btn provider-form-cancel-btn" type="button" onClick={onClose} disabled={saving}>
            {t('settings.close')}
          </button>
          <button
            class="btn btn-primary settings-save-shortcut-btn provider-form-save-btn"
            type="button"
            disabled={saving || accounts.length === 0}
            onClick={() => void handleSave()}
          >
            <span>
              {isEdit
                ? saving
                  ? t('settings.saving')
                  : t('settings.save')
                : saving
                  ? t('settings.adding')
                  : t('settings.add')}
            </span>
            <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
              Ctrl + S
            </span>
          </button>
        </>
      }
    >
      <div class="provider-form">
        {/* 基础信息：沿用系统设置的 ds-setting-row 单行结构（标题在左、控件在右），展开后也不变形 */}
        <section class="provider-form-section">
          <div class="provider-form-section-title">{t('settings.modelFormBasics')}</div>
          <div class="ds-settings-list">
            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.accountSelect')}</span>
              </div>
              <div class="ds-setting-control" title={t('settings.inheritAccountCreds')}>
                {accounts.length === 0 ? (
                  <span class="field-hint">{t('settings.needAccountFirst')}</span>
                ) : (
                  <Select
                    portal
                    ariaLabel={t('settings.accountSelect')}
                    value={account}
                    options={accountOptions}
                    onChange={(v) => {
                      setAccount(v);
                      setEndpoint('');
                      capabilityRequestRef.current += 1;
                      setCandidates([]);
                      capabilityMemoRef.current.clear();
                      setCapabilities(null);
                      setFetchStatus(null);
                      setProbeResult(null);
                      if (model.trim()) {
                        void queryCapabilities(model, { accountId: v, endpointId: undefined, force: true });
                      }
                    }}
                  />
                )}
              </div>
            </div>

            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.endpoint')}</span>
              </div>
              <div class="ds-setting-control">
                <Select
                  portal
                  ariaLabel={t('settings.endpoint')}
                  value={endpoint}
                  options={endpointOptions}
                  onChange={(value) => {
                    setEndpoint(value);
                    capabilityRequestRef.current += 1;
                    setCandidates([]);
                    capabilityMemoRef.current.clear();
                    setCapabilities(null);
                    if (model.trim()) {
                      void queryCapabilities(model, { endpointId: value || undefined, force: true });
                    }
                  }}
                />
              </div>
            </div>

            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.providerName')}</span>
              </div>
              <div class="ds-setting-control">
                <input
                  id={aliasInputId}
                  class="menu-input"
                  type="text"
                  aria-label={t('settings.providerName')}
                  placeholder="my-deepseek"
                  value={nameInput}
                  onInput={(e) => setNameInput((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="ds-setting-row provider-form-row-stack">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.modelId')}</span>
              </div>
              <div class="ds-setting-control provider-form-control-stack">
                {/* 候选下拉锚在输入框上：宽度跟随输入框，展开时覆盖下方内容，不把后面的行顶走 */}
                <div class="provider-form-combobox" ref={modelWrapRef}>
                  <div class="provider-form-model-row">
                    <div class="provider-form-model-field">
                      <input
                        id={modelInputId}
                        class="menu-input provider-form-model-input"
                        type="text"
                        aria-label={t('settings.modelId')}
                        placeholder={t('settings.modelIdPlaceholder')}
                        value={model}
                        onFocus={() => setModelMenuOpen(true)}
                        onInput={(e) => {
                          setModel((e.target as HTMLInputElement).value);
                          setModelMenuOpen(true);
                          setProbeResult(null);
                          capabilityRequestRef.current += 1;
                          setCapabilities(null);
                        }}
                        onBlur={() => {
                          if (model.trim()) void queryCapabilities(model);
                        }}
                        onKeyDown={(e) => {
                          if (!modelMenuOpen || filtered.length === 0) return;
                          if (e.key === 'ArrowDown') {
                            e.preventDefault();
                            setHighlight((h) => Math.min(h + 1, filtered.length - 1));
                          } else if (e.key === 'ArrowUp') {
                            e.preventDefault();
                            setHighlight((h) => Math.max(h - 1, 0));
                          } else if (e.key === 'Enter' && filtered[highlight]) {
                            e.preventDefault();
                            pickModel(filtered[highlight]!.id);
                          } else if (e.key === 'Escape') {
                            setModelMenuOpen(false);
                          }
                        }}
                      />
                      {modelMenuOpen && filtered.length > 0 && (
                        <div class="provider-form-model-menu" role="listbox" aria-label={t('settings.modelId')}>
                          {filtered.slice(0, 80).map((entry, i) => (
                            <button
                              key={entry.id}
                              type="button"
                              role="option"
                              aria-selected={entry.id === model}
                              class={'provider-form-model-option' + (i === highlight ? ' active' : '')}
                              onMouseDown={(e) => {
                                e.preventDefault();
                                pickModel(entry.id);
                              }}
                              onMouseEnter={() => setHighlight(i)}
                            >
                              <span class="provider-form-model-option-id">{entry.id}</span>
                              {entry.id === model && <CheckGlyph />}
                            </button>
                          ))}
                        </div>
                      )}
                    </div>
                    <button
                      type="button"
                      class="btn provider-form-icon-btn"
                      disabled={fetching || !selectedAccount}
                      title={t('settings.upstreamRefresh')}
                      aria-label={t('settings.upstreamRefresh')}
                      onClick={() => void refreshUpstream()}
                    >
                      {fetching ? '…' : <RefreshGlyph />}
                    </button>
                    <button
                      type="button"
                      class="btn provider-form-probe-btn"
                      disabled={probing || !selectedAccount || !model.trim()}
                      title={t('settings.probeHint')}
                      onClick={() => void runProbe()}
                    >
                      {probing ? '…' : t('settings.probe')}
                    </button>
                  </div>
                </div>
                {(fetchStatus || probeResult) && (
                  <div class="provider-form-status">
                    {fetchStatus && <span class="field-hint">{fetchStatus}</span>}
                    {probeResult && (
                      <span
                        class={'provider-form-probe-status ' + (probeResult.ok ? 'ok' : 'bad')}
                        title={probeResult.error || ''}
                      >
                        {probeResult.ok ? `OK  ${probeResult.latencyMs} ms` : t('settings.probeFailedShort')}
                      </span>
                    )}
                  </div>
                )}
              </div>
            </div>

            {/* 输入与输出限制（均支持标准计算机 K/M 预设档位与自由自定义输入） */}
            <div class="ds-setting-row provider-form-row-stack">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.contextWindowInput')}</span>
              </div>
              <div class="ds-setting-control">
                <ContextWindowControl
                  value={contextWindow}
                  allowAuto
                  onChange={(value) => {
                    touchedRef.current.contextWindow = true;
                    setContextWindow(value);
                  }}
                />
              </div>
            </div>

            <div class="ds-setting-row provider-form-row-stack">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.maxTokensOutput')}</span>
              </div>
              <div class="ds-setting-control">
                <div class="provider-form-token-select">
                  <Select
                    portal
                    ariaLabel={t('settings.maxTokensOutput')}
                    value={
                      maxTokens === ''
                        ? 'custom'
                        : MAX_OUTPUT_PRESETS.includes(Number(maxTokens))
                          ? String(maxTokens)
                          : 'custom'
                    }
                    options={[
                      ...MAX_OUTPUT_PRESETS.map((v) => ({
                        value: String(v),
                        label: fmtMaxTokens(v),
                      })),
                      { value: 'custom', label: t('settings.customTokens') },
                    ]}
                    onChange={(v) => {
                      touchedRef.current.maxTokens = true;
                      if (v === 'custom') {
                        if (maxTokens === '' || MAX_OUTPUT_PRESETS.includes(Number(maxTokens))) {
                          setMaxTokens(65536);
                        }
                      } else {
                        setMaxTokens(Number(v));
                      }
                    }}
                  />
                </div>
                <input
                  type="number"
                  class="menu-input provider-form-token-input"
                  aria-label={t('settings.customTokens')}
                  min="1"
                  step="1"
                  placeholder="Tokens"
                  value={maxTokens}
                  onInput={(e) => {
                    touchedRef.current.maxTokens = true;
                    const val = parseInt((e.target as HTMLInputElement).value, 10);
                    setMaxTokens(isNaN(val) || val <= 0 ? '' : val);
                  }}
                />
              </div>
            </div>
          </div>
        </section>

        {/* 能力与思考：布尔项统一用系统设置的 ds-switch，思考参数缩进挂在「思考模型」下 */}
        <section class="provider-form-section">
          <div class="provider-form-section-title">{t('settings.modelFormCapabilities')}</div>
          <div class="ds-settings-list">
            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.setAsDefault')}</span>
              </div>
              <div class="ds-setting-control">
                <label class="ds-switch">
                  <input
                    type="checkbox"
                    class="ds-switch-input"
                    aria-label={t('settings.setAsDefault')}
                    checked={setDefault}
                    disabled={editing?.is_default}
                    onChange={(e) => setSetDefault((e.target as HTMLInputElement).checked)}
                  />
                  <span class="ds-switch-track" aria-hidden="true">
                    <span class="ds-switch-thumb" />
                  </span>
                </label>
              </div>
            </div>

            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.supportsVision')}</span>
              </div>
              <div class="ds-setting-control">
                <label class="ds-switch">
                  <input
                    type="checkbox"
                    class="ds-switch-input"
                    aria-label={t('settings.supportsVision')}
                    checked={supportsVision}
                    onChange={(e) => {
                      touchedRef.current.supportsVision = true;
                      setSupportsVision((e.target as HTMLInputElement).checked);
                    }}
                  />
                  <span class="ds-switch-track" aria-hidden="true">
                    <span class="ds-switch-thumb" />
                  </span>
                </label>
              </div>
            </div>

            <div class="ds-setting-row">
              <div class="ds-setting-info">
                <span class="ds-setting-title">{t('settings.reasoningModel')}</span>
              </div>
              <div class="ds-setting-control">
                <label class="ds-switch">
                  <input
                    type="checkbox"
                    class="ds-switch-input"
                    aria-label={t('settings.reasoningModel')}
                    checked={reasoningModel}
                    onChange={(e) => {
                      touchedRef.current.reasoningModel = true;
                      const next = (e.target as HTMLInputElement).checked;
                      setReasoningModel(next);
                      if (next && !touchedRef.current.reasoningHistory) {
                        setReasoningHistory('exclude');
                      }
                    }}
                  />
                  <span class="ds-switch-track" aria-hidden="true">
                    <span class="ds-switch-thumb" />
                  </span>
                </label>
              </div>
            </div>

            {reasoningModel && (
              <>
                <div class="ds-setting-row provider-form-subrow">
                  <div class="ds-setting-info">
                    <span class="ds-setting-title">{t('settings.reasoningEffort')}</span>
                  </div>
                  <div class="ds-setting-control">
                    <div class="provider-form-effort-select">
                      <Select
                        portal
                        ariaLabel={t('settings.reasoningEffort')}
                        value={reasoningEffort}
                        options={reasoningEffortOptions}
                        onChange={(v) => {
                          setReasoningEffort(v);
                          if (v === 'off') {
                            setBudgetEnabled(false);
                            setThinkingBudget('');
                            setBudgetDraft('');
                            setBudgetEditing(false);
                          } else if (budgetEnabled) {
                            const nextBudget = DEFAULT_THINKING_BUDGETS[v] || 16384;
                            setThinkingBudget(nextBudget);
                            setBudgetDraft(String(nextBudget));
                            setBudgetEditing(false);
                          }
                        }}
                      />
                    </div>
                    {reasoningEffort && reasoningEffort !== 'off' && (
                      budgetEditing ? (
                        <span class="reasoning-budget-editing">
                          <input
                            ref={budgetInputRef}
                            type="text"
                            inputMode="numeric"
                            class="reasoning-budget-inline-input"
                            aria-label={t('settings.customBudget')}
                            placeholder="16384"
                            value={budgetDraft}
                            onInput={(e) =>
                              setBudgetDraft(
                                (e.target as HTMLInputElement).value.replace(/[^\d]/g, '').slice(0, 7),
                              )
                            }
                            onKeyDown={(e) => {
                              if (e.key === 'Enter') {
                                e.preventDefault();
                                commitBudgetEdit();
                              } else if (e.key === 'Escape') {
                                e.preventDefault();
                                e.stopPropagation();
                                cancelBudgetEdit();
                              }
                            }}
                            onBlur={commitBudgetEdit}
                          />
                          <span class="reasoning-budget-unit" aria-hidden="true">tokens</span>
                        </span>
                      ) : budgetEnabled && typeof thinkingBudget === 'number' && thinkingBudget > 0 ? (
                        <button
                          type="button"
                          class="effort-budget-capsule-btn is-custom-value"
                          onClick={startBudgetEdit}
                          title={t('settings.customBudget')}
                        >
                          <span class="budget-btn-check">✓</span>
                          <span class="reasoning-budget-value">{thinkingBudget.toLocaleString()}</span>
                        </button>
                      ) : (
                        <button
                          type="button"
                          class="effort-budget-capsule-btn"
                          onClick={startBudgetEdit}
                        >
                          <span class="budget-btn-check">+</span>
                          <span>{t('settings.customBudget')}</span>
                        </button>
                      )
                    )}
                  </div>
                </div>

                <div class="ds-setting-row provider-form-subrow">
                  <div class="ds-setting-info">
                    <span class="ds-setting-title">{t('settings.historyInclude')}</span>
                  </div>
                  <div class="ds-setting-control">
                    <label class="ds-switch">
                      <input
                        type="checkbox"
                        class="ds-switch-input"
                        aria-label={t('settings.historyInclude')}
                        checked={reasoningHistory === 'include'}
                        onChange={(e) => {
                          setReasoningHistory((e.target as HTMLInputElement).checked ? 'include' : 'exclude');
                          touchedRef.current.reasoningHistory = true;
                        }}
                      />
                      <span class="ds-switch-track" aria-hidden="true">
                        <span class="ds-switch-thumb" />
                      </span>
                    </label>
                  </div>
                </div>

                {recommendedReasoningLevels && (
                  <div class="ds-setting-row provider-form-subrow provider-form-hint-row">
                    <div class="ds-setting-info">
                      <span class="ds-setting-desc">
                        {useFullReasoningLevels
                          ? t('settings.reasoningLevelsBuiltinHint')
                          : t('settings.reasoningLevelsRecommendedHint')}
                      </span>
                    </div>
                    <div class="ds-setting-control">
                      <button
                        type="button"
                        class="reasoning-levels-tag-btn"
                        onClick={() => setUseFullReasoningLevels((v) => !v)}
                      >
                        {useFullReasoningLevels
                          ? t('settings.useRecommendedReasoningLevels')
                          : t('settings.useFullReasoningLevels')}
                      </button>
                    </div>
                  </div>
                )}
              </>
            )}
          </div>
        </section>

        {error && (
          <div class="modal-error">
            {(isEdit ? t('settings.updateFailed') : t('settings.addFailed'))}: {error}
          </div>
        )}
      </div>
    </SettingsModal>
  );
}

function Row({ label, value, mono }: { label: string; value: string; mono?: boolean }) {
  return (
    <div class="config-row">
      <span class="config-key">{label}</span>
      <span class={'config-val' + (mono ? ' mono' : '')}>{value}</span>
    </div>
  );
}
