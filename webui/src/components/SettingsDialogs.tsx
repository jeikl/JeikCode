// Individual settings dialogs: theme, language, and (read-only) model config.
// Each is opened on its own from the sidebar settings menu.

import { ComponentChildren } from 'preact';
import { createPortal } from 'preact/compat';
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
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
  cloneAccount,
  deleteAccount,
  updateProvider,
  cloneProvider,
  setDefaultProvider,
  deleteProvider,
  fetchUpstreamModels,
  fetchModelCapabilities,
  getGeneralConfigSettings,
  postGeneralConfigSettings,
  probeUpstreamModel,
  ModelCapabilities,
  ProviderSetupModel,
  UpstreamModel,
} from '../api';
import { useSettings, Theme } from '../settings';
import { languageOptions, Lang, MsgKey } from '../i18n';
import { ConfirmDialog } from './ConfirmDialog';
import { Select, type SelectOption } from './Select';
import { ContextWindowControl, fmtContextWindow } from './ContextWindowControl';
import {
  TextCapabilityIcon,
  ImageCapabilityIcon,
  VideoCapabilityIcon,
  AudioCapabilityIcon,
  RichMediaCapabilityIcon,
  ReasoningCapabilityIcon,
  ReasoningHistoryCapabilityIcon,
} from './ModelCapabilityIcons';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { providerDisplayName } from '../lib/modelLabel';
import { defaultReasoningHistory } from '../lib/reasoningHistory';
import { getPageZoom } from '../lib/pageZoom';
import {
  buildProviderEndpointChoices,
  collectAccountProtocols,
  formatProtocolShortLabel,
  mergeUpstreamModelCandidates,
  computeDuplicateModelBadges,
  providerModelSelectionId,
  resolveModelProtocol,
  resolveProviderEndpointValue,
  type MergedUpstreamModel,
} from '../lib/providerEndpoints';
import { loadSettingsUiState, patchSettingsUiState } from '../lib/settingsUiState';
import { sortModelsForDisplay, sortProviderGroups } from '../lib/modelSort';
import { sortReasoningLevels, STANDARD_REASONING_LEVELS } from '../lib/reasoningLevels';
import {
  normalizeGeminiBaseUrl,
  normalizeProviderType,
  protocolTag,
} from '../lib/providerProtocol';

/** 最大输出预算预设档位（计算机标准二进制 1024 进制）：32K / 64K / 128K / 256K / 384K / 512K + 自定义。
 * 该值作为各协议的 max_tokens / max budget 原样下发。 */
const MAX_OUTPUT_PRESETS = [32768, 65536, 131072, 262144, 393216, 524288];

/** 未匹配到推荐能力时的默认输入/输出上限：256K / 128K。 */
const DEFAULT_CONTEXT_WINDOW = 262144;
const DEFAULT_MAX_OUTPUT_TOKENS = 131072;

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

function CopyGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="5.5" y="5.5" width="7.5" height="7.5" rx="1.5" />
      <path d="M10.5 5.5V4A1.5 1.5 0 0 0 9 2.5H4A1.5 1.5 0 0 0 2.5 4v5A1.5 1.5 0 0 0 4 10.5h1.5" />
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

function CheckGlyph({ size = 12 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M3.2 8.4l3.1 3.1 6.5-6.9" />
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

function ChevronRightGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M6 4l4 4-4 4" />
    </svg>
  );
}

/** 端点协议圆点指示器 */
function ProtocolDot({ protocol }: { protocol?: string }) {
  const tone = protocolTag(protocol)?.tone ?? 'neutral';
  return <span class={`provider-proto-dot proto-${tone}`} aria-hidden="true" />;
}

/** 一体化端点项展示：等宽 URL 在左 + 竖向分隔 + 彩色协议简称在右 */
function EndpointOptionLabel({
  protocol,
  baseUrl,
  align = false,
}: {
  protocol?: string;
  baseUrl: string;
  align?: boolean;
}) {
  const tone = protocolTag(protocol)?.tone ?? 'neutral';
  const shortLabel = formatProtocolShortLabel(protocol);
  return (
    <span class={'provider-endpoint-option' + (align ? ' is-aligned' : '')}>
      <span class="provider-endpoint-url">{baseUrl}</span>
      <span class="provider-endpoint-sep" aria-hidden="true" />
      <span class={`provider-endpoint-proto proto-${tone}`}>
        <span class="provider-endpoint-proto-name">{shortLabel}</span>
      </span>
    </span>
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

function ProbeGlyph() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M2.2 8h3l1.4-4 2.8 8 1.4-4h3" />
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
  zIndex = 99999,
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
  /** 叠加弹窗层级（默认 99999） */
  zIndex?: number;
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
      style={{ zIndex }}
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
interface ProviderBaseUrlRow {
  key: string;
  /** Empty for the account-level compatibility URL until it is materialized. */
  endpointId: string;
  protocol: string;
  value: string;
  fullUrl: boolean;
}

function AccountFormDialog({
  editing,
  catalog,
  endpoints = [],
  zIndex,
  onClose,
  onSaved,
}: {
  editing?: AccountInfo;
  catalog: ProviderCatalog;
  endpoints?: EndpointInfo[];
  zIndex?: number;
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
  const defaultEndpoint = editing?.default_endpoint
    ? endpoints.find((endpoint) => endpoint.id === editing.default_endpoint)
    : endpoints.find((endpoint) => endpoint.account === editing?.id);
  const initialRows: ProviderBaseUrlRow[] = (() => {
    const accountEndpoints = editing
      ? endpoints.filter((endpoint) => endpoint.account === editing.id)
      : [];
    if (accountEndpoints.length > 0) {
      return accountEndpoints.map((endpoint, index) => ({
        key: `base-url-${index}`,
        endpointId: endpoint.id,
        protocol: endpoint.protocol,
        value: endpoint.base_url,
        fullUrl: Boolean(endpoint.full_url),
      }));
    }
    return [{
      key: 'base-url-0',
      endpointId: '',
      protocol: initialProtocol?.id ?? 'chat-completions',
      value: defaultEndpoint?.base_url ?? editing?.base_url ?? initialProvider?.default_base_url ?? '',
      fullUrl: Boolean(defaultEndpoint?.full_url),
    }];
  })();
  const [baseUrlRows, setBaseUrlRows] = useState<ProviderBaseUrlRow[]>(initialRows);
  const baseUrlRowSeq = useRef(baseUrlRows.length);
  const baseUrlInputRefs = useRef(new Map<string, HTMLInputElement>());
  const [focusBaseUrlKey, setFocusBaseUrlKey] = useState<string | null>(null);
  const [apiKey, setApiKey] = useState('');
  const [skipTls, setSkipTls] = useState(Boolean(editing?.skip_tls_verify));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ctrlSaveActionRef = useRef<() => void>(() => {});
  const providerOptions = useMemo<SelectOption<string>[]>(() => catalog.providers.map((entry) => ({
    value: entry.id,
    label: entry.id === 'custom' ? t('settings.customProvider') : entry.display_name,
    searchText: entry.id === 'custom' ? t('settings.customProvider') : `${entry.display_name} ${entry.id}`,
  })), [catalog.providers, t]);
  const protocolOptions = useMemo<SelectOption<string>[]>(() => catalog.protocols.map((entry) => {
    const tone = protocolTag(entry.id)?.tone ?? 'neutral';
    const shortLabel = formatProtocolShortLabel(entry.id);
    const labelNode = (
      <span class={`provider-proto-select-item proto-${tone}`}>
        {shortLabel}
      </span>
    );
    return {
      value: entry.id,
      title: entry.display_name,
      selectedLabel: labelNode,
      label: labelNode,
    };
  }), [catalog.protocols]);

  const handleProviderChange = (nextProvider: string) => {
    setProvider(nextProvider);
    const descriptor = catalog.providers.find((entry) => entry.id === nextProvider);
    if (descriptor) {
      if (!isEdit) {
        if (descriptor.default_endpoints && descriptor.default_endpoints.length > 0) {
          setBaseUrlRows(descriptor.default_endpoints.map((ep) => ({
            key: `base-url-${baseUrlRowSeq.current++}`,
            endpointId: '',
            protocol: ep.protocol,
            value: ep.base_url,
            fullUrl: false,
          })));
        } else {
          setBaseUrlRows((rows) => rows.map((row, index) => index === 0
            ? { ...row, protocol: descriptor.default_protocol, value: descriptor.default_base_url ?? '', fullUrl: false }
            : row));
        }
      }
    }
  };

  const insertBaseUrlRow = (afterIndex: number, focus = true) => {
    const key = `base-url-${baseUrlRowSeq.current++}`;
    const protocol = baseUrlRows[afterIndex]?.protocol
      ?? initialProtocol?.id
      ?? 'chat-completions';
    setBaseUrlRows((rows) => {
      const next = [...rows];
      next.splice(Math.min(afterIndex + 1, next.length), 0, {
        key,
        endpointId: '',
        protocol,
        value: '',
        fullUrl: false,
      });
      return next;
    });
    if (focus) setFocusBaseUrlKey(key);
  };

  const appendBaseUrlRow = (focus = true) => {
    insertBaseUrlRow(baseUrlRows.length - 1, focus);
  };

  const updateBaseUrlRow = (index: number, value: string) => {
    setBaseUrlRows((rows) => rows.map((row, rowIndex) => (
      rowIndex === index ? { ...row, value } : row
    )));
  };

  const removeBaseUrlRow = (index: number) => {
    const current = baseUrlRows[index];
    if (!current || baseUrlRows.length <= 1) return;
    const next = baseUrlRows.filter((_, rowIndex) => rowIndex !== index);
    setBaseUrlRows(next);
    setFocusBaseUrlKey(next[Math.max(0, index - 1)]?.key ?? null);
  };

  useEffect(() => {
    if (!focusBaseUrlKey) return;
    baseUrlInputRefs.current.get(focusBaseUrlKey)?.focus();
    setFocusBaseUrlKey(null);
  }, [focusBaseUrlKey]);

  const handleSave = async () => {
    const trimmedId = id.trim();
    if (!trimmedId) {
      setError(t('settings.nameModelRequired'));
      return;
    }
    const normalizedRows = baseUrlRows
      .map((row) => ({
        ...row,
        value: !row.fullUrl && normalizeProviderType(row.protocol) === 'gemini'
          ? normalizeGeminiBaseUrl(row.value)
          : row.value.trim(),
      }))
      .filter((row) => row.value.trim());
    if (normalizedRows.length === 0) {
      setError(t('settings.allRequired'));
      return;
    }
    const primaryBaseUrl = normalizedRows[0]?.value;
    const primaryProtocol = normalizedRows[0]?.protocol ?? initialProtocol?.id ?? 'chat-completions';
    setSaving(true);
    setError(null);
    try {
      if (isEdit) {
        const shouldMaterializeEndpoints = normalizedRows.some((row) => row.endpointId || row.fullUrl)
          || normalizedRows.length > 1;
        const saved = await createOrUpdateAccount(originalId, {
          id: trimmedId,
          deduplicate: true,
          provider: isEdit && editing?.provider && !catalog.providers.some((entry) => entry.id === editing.provider)
            ? undefined
            : provider,
          protocol: primaryProtocol,
          base_url: shouldMaterializeEndpoints ? undefined : primaryBaseUrl || undefined,
          clear_base_url: !shouldMaterializeEndpoints && !primaryBaseUrl,
          api_key: apiKey.trim() || undefined,
          skip_tls_verify: skipTls,
        });
        const accountId = saved.id;
        const retainedEndpointIds = new Set(
          normalizedRows.map((row) => row.endpointId).filter(Boolean),
        );
        const defaultEndpointId = editing?.default_endpoint
          && retainedEndpointIds.has(editing.default_endpoint)
          ? editing.default_endpoint
          : normalizedRows.find((row) => row.endpointId)?.endpointId ?? '';

        for (let index = 0; index < normalizedRows.length; index += 1) {
          const row = normalizedRows[index]!;
          const endpointId = row.endpointId || `${accountId}-endpoint-${index + 1}`;
          const body = {
            id: endpointId,
            account: accountId,
            protocol: row.protocol,
            base_url: row.value,
            full_url: row.fullUrl,
            set_default: row.endpointId
              ? row.endpointId === defaultEndpointId
              : !defaultEndpointId && index === 0,
          };
          if (row.endpointId) await updateProviderEndpoint(row.endpointId, body);
          else await createProviderEndpoint(body);
        }

        for (const endpoint of endpoints) {
          if (endpoint.account === originalId && !retainedEndpointIds.has(endpoint.id)) {
            await deleteProviderEndpoint(endpoint.id);
          }
        }
        onSaved(accountId);
      } else {
        const result = await setupProvider({
          account: {
            id: trimmedId,
            provider,
            protocol: primaryProtocol,
            api_key: apiKey.trim() || undefined,
            base_url: primaryBaseUrl || undefined,
            skip_tls_verify: skipTls,
          },
          endpoints: normalizedRows.map((row, index) => ({
            id: index === 0 ? `${trimmedId}-default` : `${trimmedId}-endpoint-${index + 1}`,
            account: trimmedId,
            protocol: row.protocol,
            base_url: row.value,
            full_url: row.fullUrl,
          })),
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
      cardClass="provider-form-card provider-form-card--account"
      zIndex={zIndex}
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
      {/* 卡片分区结构：基本信息与凭据在上，多端点列表独立占满整行宽度 */}
      <div class="provider-form provider-form--account">
        <section class="provider-form-section provider-account-card">
          <div class="provider-account-identity-grid">
            <div class="provider-stacked-field">
              <label class="provider-field-label" for="account-form-id">{t('settings.accountName')}</label>
              <input
                id="account-form-id"
                class="menu-input"
                type="text"
                aria-label={t('settings.accountName')}
                placeholder={t('settings.accountNamePlaceholder')}
                value={id}
                onInput={(e) => setId((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="provider-stacked-field">
              <span class="provider-field-label">{t('settings.providerSelect')}</span>
              <Select
                portal
                searchable
                menuMaxHeight={240}
                ariaLabel={t('settings.providerSelect')}
                value={provider}
                options={providerOptions}
                onChange={handleProviderChange}
                disabled={isEdit}
              />
            </div>
          </div>

          <div class="provider-stacked-field">
            <label class="provider-field-label" for="account-form-key">{t('settings.apiKeyInput')}</label>
            <input
              id="account-form-key"
              class="menu-input provider-form-mono-input"
              type="password"
              aria-label={t('settings.apiKeyInput')}
              placeholder={isEdit ? t('settings.apiKeyKeep') : 'sk-…'}
              value={apiKey}
              onInput={(e) => setApiKey((e.target as HTMLInputElement).value)}
            />
          </div>
        </section>

        <section class="provider-form-section provider-endpoints-card">
          <div class="provider-endpoints-header">
            <div class="provider-endpoints-title-group">
              <span class="provider-field-label">{t('settings.endpoints')}</span>
              <span class="provider-endpoints-count">{baseUrlRows.length}</span>
            </div>
            <button
              class="provider-endpoints-add-btn"
              type="button"
              onClick={() => appendBaseUrlRow(true)}
            >
              <PlusGlyph />
              <span>{t('settings.addEndpoint')}</span>
            </button>
          </div>

          <div class="provider-endpoints-list">
            {baseUrlRows.map((row, index) => {
              const normalizedProto = normalizeProviderType(row.protocol);
              const urlPlaceholder = normalizedProto === 'gemini'
                ? 'https://generativelanguage.googleapis.com/v1beta'
                : normalizedProto === 'anthropic'
                  ? 'https://api.anthropic.com'
                  : 'https://api.openai.com/v1';
              return (
                <div class="provider-endpoint-edit-row" key={row.key}>
                  <div class="provider-endpoint-url-wrap">
                    <input
                      ref={(node) => {
                        if (node) baseUrlInputRefs.current.set(row.key, node);
                        else baseUrlInputRefs.current.delete(row.key);
                      }}
                      class="menu-input provider-form-mono-input provider-endpoint-url-input"
                      type="text"
                      aria-label={`${t('settings.baseUrl')} ${index + 1}`}
                      placeholder={urlPlaceholder}
                      value={row.value}
                      onInput={(e) => updateBaseUrlRow(index, (e.target as HTMLInputElement).value)}
                      onKeyDown={(e) => {
                        if (e.key !== 'Enter') return;
                        e.preventDefault();
                        if (index === baseUrlRows.length - 1 && row.value.trim()) {
                          appendBaseUrlRow(true);
                        } else {
                          const next = baseUrlRows[index + 1];
                          if (next) baseUrlInputRefs.current.get(next.key)?.focus();
                        }
                      }}
                      onBlur={() => {
                        if (!row.fullUrl && normalizeProviderType(row.protocol) === 'gemini') {
                          updateBaseUrlRow(index, normalizeGeminiBaseUrl(row.value));
                        }
                      }}
                    />
                    <label
                      class="provider-endpoint-full-url-check"
                      title={t('settings.endpointFullUrlTip')}
                      onMouseDown={(e) => e.stopPropagation()}
                    >
                      <span class="provider-form-budget-check">
                        <input
                          type="checkbox"
                          class="provider-form-budget-checkbox"
                          checked={row.fullUrl}
                          aria-label={`${t('settings.endpointFullUrl')} ${index + 1}`}
                          onChange={(e) => {
                            const checked = (e.target as HTMLInputElement).checked;
                            setBaseUrlRows((rows) => rows.map((entry, rowIndex) => (
                              rowIndex === index ? { ...entry, fullUrl: checked } : entry
                            )));
                          }}
                        />
                        <span class="provider-form-budget-check-box" aria-hidden="true">
                          {row.fullUrl && <CheckGlyph size={10} />}
                        </span>
                      </span>
                      <span class="provider-endpoint-full-url-label">{t('settings.endpointFullUrl')}</span>
                    </label>
                  </div>
                  <Select
                    portal
                    class="provider-endpoint-protocol-select"
                    ariaLabel={`${t('settings.providerType')} ${index + 1}`}
                    value={row.protocol}
                    options={protocolOptions}
                    onChange={(protocol) => {
                      setBaseUrlRows((rows) => rows.map((entry, rowIndex) => (
                        rowIndex === index
                          ? {
                              ...entry,
                              protocol,
                              value: !entry.fullUrl && normalizeProviderType(protocol) === 'gemini'
                                ? normalizeGeminiBaseUrl(entry.value)
                                : entry.value,
                            }
                          : entry
                      )));
                    }}
                  />
                  <button
                    class="provider-endpoint-remove-btn"
                    type="button"
                    disabled={baseUrlRows.length <= 1}
                    title={t('settings.delete')}
                    aria-label={t('settings.delete')}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => removeBaseUrlRow(index)}
                  >
                    <TrashGlyph />
                  </button>
                </div>
              );
            })}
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
  const [cloningAccountId, setCloningAccountId] = useState<string | null>(null);
  const [cloningModelName, setCloningModelName] = useState<string | null>(null);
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

  // 1:1 复制提供商（服务端克隆凭据、端点与模型，并自动生成 `-2` 等后缀）。
  const duplicateAccount = async (accountId: string) => {
    if (cloningAccountId) return;
    setCloningAccountId(accountId);
    setLoadError(null);
    try {
      const cloned = await cloneAccount(accountId);
      setCollapsedAccounts((prev) => {
        if (!prev[cloned.id]) return prev;
        const next = { ...prev };
        delete next[cloned.id];
        return next;
      });
      await reload(true);
    } catch (e: unknown) {
      setLoadError(e instanceof Error ? e.message : String(e));
    } finally {
      setCloningAccountId(null);
    }
  };

  // 1:1 复制模型（服务端克隆全量字段并自动生成 `-2` 等配置键后缀）。
  const duplicateModel = async (name: string) => {
    if (cloningModelName) return;
    setCloningModelName(name);
    setLoadError(null);
    try {
      await cloneProvider(name);
      await reload(true);
    } catch (e: unknown) {
      setLoadError(e instanceof Error ? e.message : String(e));
    } finally {
      setCloningModelName(null);
    }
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
            use_count: p.use_count,
          },
          models: [],
          endpoints: [],
        });
      }
      groupMap.get(accId)!.models.push(p);
    }

    // 统一排序：选中模型的提供商置顶 → 刚好新增（含无模型提供商）→ 使用频次倒序 → 最近活跃倒序 → 最近添加倒序 → 名称序。
    return sortProviderGroups(Array.from(groupMap.values()), (m) => m.name, config.default_provider);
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
                  <div class="model-config-overview-meta">
                    <span
                      class="model-config-meta-default"
                      title={config.default_provider || t('settings.activeDefaultModel')}
                    >
                      <CheckGlyph size={11} />
                      <span>{defaultModelDisplay}</span>
                    </span>
                    <span class="model-config-meta-sep" aria-hidden="true">·</span>
                    <span class="model-config-meta-item">{t('settings.statsProviders', { n: accountGroups.length })}</span>
                    <span class="model-config-meta-sep" aria-hidden="true">·</span>
                    <span class="model-config-meta-item">{t('settings.statsModels', { n: config.providers?.length ?? 0 })}</span>
                    {config.path && (
                      <>
                        <span class="model-config-meta-sep" aria-hidden="true">·</span>
                        <span class="model-config-meta-path" title={config.path}>{config.path}</span>
                      </>
                    )}
                  </div>
                </div>

                <div class="model-config-overview-actions">
                  <button
                    class="model-config-action-btn is-primary"
                    type="button"
                    title={t('settings.addModel')}
                    aria-label={t('settings.addModel')}
                    onClick={() => {
                      setAddModelDefaultAccount(undefined);
                      setShowAddModel(true);
                    }}
                  >
                    <PlusGlyph />
                    <span>{t('settings.model')}</span>
                  </button>
                  <button
                    class="model-config-action-btn is-secondary"
                    type="button"
                    title={t('settings.addAccount')}
                    aria-label={t('settings.addAccount')}
                    onClick={() => setShowAddAccount(true)}
                  >
                    <PlusGlyph />
                    <span>{t('settings.provider')}</span>
                  </button>
                </div>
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

              {filteredAccountGroups.map(({ account, models, endpoints: groupEndpoints }) => {
                const isCollapsed = Boolean(collapsedAccounts[account.id]);
                const protocols = collectAccountProtocols(account, groupEndpoints);
                const endpointSummary = groupEndpoints.length > 0
                  ? groupEndpoints.map((ep) => `${formatProtocolShortLabel(ep.protocol)} · ${ep.base_url}`).join('\n')
                  : account.base_url || account.id;
                const hasDefault = models.some((m) => m.is_default);
                return (
                  <div key={account.id} class="provider-group">
                    <div
                      class="provider-group-header"
                      onClick={() => toggleCollapse(account.id)}
                    >
                      <div class="provider-group-info">
                        <span class={`provider-group-toggle ${!isCollapsed ? 'open' : ''}`}>
                          <ChevronRightGlyph />
                        </span>
                        <span class="provider-group-title" title={endpointSummary}>
                          {account.id}
                        </span>
                        {protocols.length > 0 && (
                          <div class="provider-group-protocols">
                            {protocols.map((proto) => {
                              const tag = protocolTag(proto);
                              if (!tag) return null;
                              const protoUrls = groupEndpoints
                                .filter((ep) => normalizeProviderType(ep.protocol) === proto)
                                .map((ep) => ep.base_url)
                                .join('\n');
                              return (
                                <span
                                  key={proto}
                                  class={`provider-proto-dot provider-group-proto-dot proto-${tag.tone}`}
                                  title={`${formatProtocolShortLabel(proto)}${protoUrls ? `\n${protoUrls}` : ''}`}
                                  aria-label={formatProtocolShortLabel(proto)}
                                />
                              );
                            })}
                          </div>
                        )}
                        <span
                          class="provider-group-count"
                          title={t('settings.modelsCount', { n: models.length })}
                          aria-label={t('settings.modelsCount', { n: models.length })}
                        >
                          {models.length}
                        </span>
                        {hasDefault && (
                          <span
                            class="provider-group-default-check"
                            title={t('settings.activeDefaultModel')}
                            aria-label={t('settings.default')}
                          >
                            <CheckGlyph size={11} />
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
                            disabled={cloningAccountId === account.id}
                            onClick={() => void duplicateAccount(account.id)}
                            title={t('settings.duplicateAccount')}
                            aria-label={t('settings.duplicateAccount')}
                          >
                            <CopyGlyph />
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
                        {models.length === 0 ? (
                          <div class="provider-group-empty">
                            <span>{t('settings.noModels')}</span>
                          </div>
                        ) : (
                          (() => {
                            const duplicateBadges = computeDuplicateModelBadges(models);
                            return sortModelsForDisplay(models, (m) => m.name, providerDisplayName, config.default_provider)
                            .map((p) => {
                              const modelTitle = providerDisplayName(p);
                              const modelProto = resolveModelProtocol(p, groupEndpoints);
                              const dupNumber = duplicateBadges.get(p.name);
                              const protoTag = protocolTag(modelProto);
                              const modelProtoTag = protocols.length > 1 ? protoTag : null;
                              return (
                              <div
                                key={p.name}
                                class={'model-row' + (p.is_default ? ' default' : ' is-selectable')}
                                title={p.is_default ? (p.base_url || undefined) : t('settings.setAsDefault')}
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
                                  {p.reasoning_model && p.reasoning_effort && (() => {
                                    const effortKey = `effort.${p.reasoning_effort.toLowerCase()}` as MsgKey;
                                    const translated = t(effortKey);
                                    const displayEffort = translated && translated !== effortKey ? translated : p.reasoning_effort;
                                    return (
                                      <span class="model-row-effort-inline" title={`${t('settings.reasoningEffort')}: ${displayEffort}`}>
                                        <span class="model-row-effort-dot" aria-hidden="true">·</span>
                                        <span class="model-row-effort-val">{displayEffort}</span>
                                      </span>
                                    );
                                  })()}
                                  {p.context_window && (
                                    <span
                                      class="model-row-ctx-tag"
                                      title={`${t('settings.contextWindow')}: ${p.context_window.toLocaleString()}`}
                                    >
                                      {fmtContextWindow(p.context_window)}
                                    </span>
                                  )}
                                  {p.reasoning_model && !p.reasoning_effort && (
                                    <span class="model-row-cap-icon model-row-info-icon" title={t('settings.reasoningModel')}>
                                      <ReasoningCapabilityIcon size={13} />
                                    </span>
                                  )}
                                  {p.reasoning_model && p.reasoning_history === 'include' && (
                                    <span class="model-row-cap-icon model-row-info-icon" title={t('settings.historyInclude')}>
                                      <ReasoningHistoryCapabilityIcon size={13} />
                                    </span>
                                  )}
                                  {dupNumber !== undefined && protoTag ? (
                                    <span
                                      class={`provider-model-proto-num proto-${protoTag.tone}`}
                                      title={`${formatProtocolShortLabel(modelProto)} · ${p.name}${p.base_url ? `\n${p.base_url}` : ''}`}
                                      aria-label={`${formatProtocolShortLabel(modelProto)} #${dupNumber}`}
                                    >
                                      {dupNumber}
                                    </span>
                                  ) : modelProtoTag ? (
                                    <span
                                      class={`provider-proto-dot provider-model-proto-dot proto-${modelProtoTag.tone}`}
                                      title={`${formatProtocolShortLabel(modelProto)}${p.base_url ? ` · ${p.base_url}` : ''}`}
                                      aria-label={formatProtocolShortLabel(modelProto)}
                                    />
                                  ) : null}
                                  {p.is_default && (
                                    <span class="model-row-default-check" title={t('settings.default')} aria-label={t('settings.default')}>
                                      <CheckGlyph size={13} />
                                    </span>
                                  )}
                                  {p.model && p.model !== modelTitle && (
                                    <span class="model-row-id" title={p.model}>{p.model}</span>
                                  )}
                                </div>
                                <div class="model-row-side">
                                  <div class="model-row-caps">
                                    <span class="model-row-cap-icon" title={t('sidebar.chats')}>
                                      <TextCapabilityIcon size={13} />
                                    </span>
                                    {p.supports_vision && (
                                      <span class="model-row-cap-icon" title={t('settings.supportsVision')}>
                                        <ImageCapabilityIcon size={13} />
                                      </span>
                                    )}
                                    {p.supports_video && (
                                      <span class="model-row-cap-icon" title={t('settings.supportsVideo')}>
                                        <VideoCapabilityIcon size={13} />
                                      </span>
                                    )}
                                    {p.supports_audio && (
                                      <span class="model-row-cap-icon" title={t('settings.supportsAudio')}>
                                        <AudioCapabilityIcon size={13} />
                                      </span>
                                    )}
                                    {p.supports_rich_media && (
                                      <span class="model-row-cap-icon" title={t('settings.supportsRichMedia')}>
                                        <RichMediaCapabilityIcon size={13} />
                                      </span>
                                    )}
                                  </div>
                                  <span class="model-row-side-divider" aria-hidden="true" />
                                  <div class="model-row-actions" onClick={(e) => e.stopPropagation()}>
                                    <button
                                      class="model-row-icon-btn"
                                      type="button"
                                      disabled={cloningModelName === p.name}
                                      onClick={() => void duplicateModel(p.name)}
                                      title={t('settings.duplicateModel')}
                                      aria-label={t('settings.duplicateModel')}
                                    >
                                      <CopyGlyph />
                                    </button>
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
                            });
                          })()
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
        catalog={catalog}
        onConfigUpdated={async (savedAccountId) => {
          if (savedAccountId) {
            setCollapsedAccounts((prev) => ({ ...prev, [savedAccountId]: false }));
          }
          await reload(true);
        }}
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
        catalog={catalog}
        onConfigUpdated={async (savedAccountId) => {
          if (savedAccountId) {
            setCollapsedAccounts((prev) => ({ ...prev, [savedAccountId]: false }));
          }
          await reload(true);
        }}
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
 * 账号与协议/Base URL 端点在提供商阶段配置；这里选择模型 ID 与端点，
 * 并设置上下文、输出和能力参数。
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
  catalog = { providers: [], protocols: [] },
  onConfigUpdated,
  onClose,
  onSaved,
}: {
  editing?: ProviderInfo;
  defaultAccount?: string;
  accounts?: AccountInfo[];
  endpoints?: EndpointInfo[];
  catalog?: ProviderCatalog;
  onConfigUpdated?: (savedAccountId?: string) => Promise<void> | void;
  onClose: () => void;
  onSaved: (accountId?: string) => void;
}) {
  const { t } = useSettings();
  const isEdit = !!editing;
  const formId = useId();
  const modelInputId = `${formId}-model`;

  const initialAccount = editing?.account || defaultAccount || accounts[0]?.id || '';
  const [account, setAccount] = useState(initialAccount);
  const [editingAccount, setEditingAccount] = useState<AccountInfo | null>(null);
  const selectedAccount = accounts.find((entry) => entry.id === account);

  interface ModelTag {
    key: string;
    model: string;
    endpoint: string;
    /** Existing selection id; new tags are named account/model on save. */
    selectionName?: string;
  }

  interface ModelDraft {
    contextWindow: number | '';
    maxTokens: number | '';
    supportsVision: boolean;
    supportsVideo: boolean;
    supportsAudio: boolean;
    supportsRichMedia: boolean;
    reasoningModel: boolean;
    reasoningEffort: string;
    useFullReasoningLevels: boolean;
    budgetEnabled: boolean;
    thinkingBudget: number | '';
    reasoningHistory: string;
    setDefault: boolean;
    configuredReasoningLevels: string[] | null;
    touched: {
      contextWindow: boolean;
      maxTokens: boolean;
      supportsVision: boolean;
      supportsVideo: boolean;
      supportsAudio: boolean;
      supportsRichMedia: boolean;
      reasoningModel: boolean;
      reasoningHistory: boolean;
    };
  }

  const makeDraft = (source?: ProviderInfo, candidate?: MergedUpstreamModel): ModelDraft => ({
    contextWindow: source
      ? (source.context_window_override ?? source.context_window ?? DEFAULT_CONTEXT_WINDOW)
      : (candidate?.context_window && candidate.context_window > 0
          ? candidate.context_window
          : DEFAULT_CONTEXT_WINDOW),
    maxTokens: source
      ? (source.max_tokens ?? DEFAULT_MAX_OUTPUT_TOKENS)
      : (candidate?.max_output_tokens && candidate.max_output_tokens > 0
          ? candidate.max_output_tokens
          : DEFAULT_MAX_OUTPUT_TOKENS),
    supportsVision: source
      ? Boolean(source.supports_vision)
      : Boolean(candidate?.input_modalities?.some((m) => m.toLowerCase() === 'image')),
    supportsVideo: source
      ? Boolean(source.supports_video)
      : Boolean(candidate?.input_modalities?.some((m) => m.toLowerCase() === 'video')),
    supportsAudio: source
      ? Boolean(source.supports_audio)
      : Boolean(candidate?.input_modalities?.some((m) => m.toLowerCase() === 'audio')),
    supportsRichMedia: source
      ? Boolean(source.supports_rich_media)
      : Boolean(candidate?.input_modalities?.some((m) => ['pdf', 'document', 'file'].includes(m.toLowerCase()))),
    reasoningModel: source ? Boolean(source.reasoning_model) : Boolean(candidate?.reasoning_model),
    reasoningEffort: source?.reasoning_effort ?? '',
    useFullReasoningLevels: false,
    budgetEnabled: Boolean(source?.thinking_budget && source.thinking_budget > 0),
    thinkingBudget: source?.thinking_budget ?? '',
    reasoningHistory: defaultReasoningHistory(
      Boolean(source ? source.reasoning_model : candidate?.reasoning_model),
      source?.reasoning_history,
    ),
    setDefault: source?.is_default ?? false,
    configuredReasoningLevels: cleanReasoningLevels(source?.reasoning_levels ?? candidate?.reasoning_levels),
    touched: {
      contextWindow: false,
      maxTokens: false,
      supportsVision: false,
      supportsVideo: false,
      supportsAudio: false,
      supportsRichMedia: false,
      reasoningModel: false,
      reasoningHistory: false,
    },
  });

  const initialTagKey = 'model-tag-0';
  const [tags, setTags] = useState<ModelTag[]>(() => editing ? [{
    key: initialTagKey,
    model: editing.model,
    endpoint: editing.endpoint ?? '',
    selectionName: editing.name,
  }] : []);
  const [activeTagKey, setActiveTagKey] = useState(initialTagKey);
  const activeTagKeyRef = useRef(initialTagKey);
  const tagSeq = useRef(1);
  const [drafts, setDrafts] = useState<Record<string, ModelDraft>>(() => {
    const initial: Record<string, ModelDraft> = {};
    if (editing) initial[initialTagKey] = makeDraft(editing);
    return initial;
  });
  const emptyDraft = useMemo(() => makeDraft(), []);
  const activeTag = tags.find((tag) => tag.key === activeTagKey) ?? tags[0];
  const draft = drafts[activeTag?.key ?? ''] ?? emptyDraft;

  const [model, setModel] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ctrlSaveActionRef = useRef<() => void>(() => {});
  const [candidates, setCandidates] = useState<MergedUpstreamModel[]>([]);
  const [fetching, setFetching] = useState(false);
  const [fetchStatus, setFetchStatus] = useState<string | null>(null);
  const [fetchTone, setFetchTone] = useState<'info' | 'ok' | 'error'>('info');
  const [capabilities, setCapabilities] = useState<ModelCapabilities | null>(null);
  const capabilityMemoRef = useRef(new Map<string, ModelCapabilities>());
  const capabilityRequestRef = useRef(0);
  const [modelMenuOpen, setModelMenuOpen] = useState(false);
  const [modelMenuPos, setModelMenuPos] = useState<{ top: number; left: number; width: number; maxHeight: number } | null>(null);
  const modelMenuRef = useRef<HTMLDivElement | null>(null);
  const modelInputRef = useRef<HTMLInputElement | null>(null);
  const modelRefreshRef = useRef<HTMLButtonElement | null>(null);
  const [highlight, setHighlight] = useState(0);
  const [highlightActive, setHighlightActive] = useState(false);
  const modelWrapRef = useRef<HTMLDivElement | null>(null);
  const budgetInputRef = useRef<HTMLInputElement | null>(null);
  const [probing, setProbing] = useState(false);
  const [probeResults, setProbeResults] = useState<Record<string, {
    ok: boolean;
    latencyMs: number;
    error?: string;
  }>>({});

  const updateDraft = (patch: Partial<ModelDraft>) => {
    if (!activeTag) return;
    const key = activeTag.key;
    setDrafts((previous) => ({
      ...previous,
      [key]: { ...(previous[key] ?? emptyDraft), ...patch },
    }));
  };
  const markTouched = (key: keyof ModelDraft['touched']) => {
    updateDraft({ touched: { ...draft.touched, [key]: true } });
  };
  const setContextWindow = (value: number | '') => updateDraft({ contextWindow: value });
  const setMaxTokens = (value: number | '') => updateDraft({ maxTokens: value });
  const setSupportsVision = (value: boolean) => updateDraft({ supportsVision: value });
  const setSupportsVideo = (value: boolean) => updateDraft({ supportsVideo: value });
  const setSupportsAudio = (value: boolean) => updateDraft({ supportsAudio: value });
  const setSupportsRichMedia = (value: boolean) => updateDraft({ supportsRichMedia: value });
  const setReasoningModel = (value: boolean) => updateDraft({
    reasoningModel: value,
    ...(draft.touched.reasoningHistory ? {} : { reasoningHistory: value ? 'include' : 'exclude' }),
  });
  const setReasoningEffort = (value: string) => updateDraft({ reasoningEffort: value });
  const setUseFullReasoningLevels = (value: boolean) => updateDraft({ useFullReasoningLevels: value });
  const setBudgetEnabled = (value: boolean) => updateDraft({ budgetEnabled: value });
  const setThinkingBudget = (value: number | '') => updateDraft({ thinkingBudget: value });
  const setReasoningHistory = (value: string) => updateDraft({ reasoningHistory: value });
  const setSetDefault = (value: boolean) => updateDraft({ setDefault: value });

  const accountOptions = useMemo<SelectOption<string>[]>(() => accounts.map((entry) => {
    const protos = collectAccountProtocols(entry, endpoints);
    return {
      value: entry.id,
      selectedLabel: entry.id,
      title: entry.id,
      label: (
        <span class="provider-account-option">
          <span class="provider-account-option-name">{entry.id}</span>
          {protos.length > 0 && (
            <span class="provider-account-option-dots" aria-hidden="true">
              {protos.map((proto) => (
                <ProtocolDot key={proto} protocol={proto} />
              ))}
            </span>
          )}
        </span>
      ),
    };
  }), [accounts, endpoints]);

  const accountEndpoints = useMemo(
    () => endpoints.filter((endpoint) => endpoint.account === account),
    [endpoints, account],
  );
  const fallbackEndpoint = useMemo<EndpointInfo | undefined>(() => {
    if (!selectedAccount?.base_url?.trim()) return undefined;
    return {
      id: '',
      account: selectedAccount.id,
      protocol: selectedAccount.protocol ?? selectedAccount.type,
      base_url: selectedAccount.base_url,
    };
  }, [selectedAccount]);
  const refreshTargets = accountEndpoints.length > 0 ? accountEndpoints : fallbackEndpoint ? [fallbackEndpoint] : [];
  const endpointChoices = useMemo(
    () => buildProviderEndpointChoices(selectedAccount, endpoints, editing?.base_url),
    [selectedAccount, endpoints, editing?.base_url],
  );
  const endpointValue = useMemo(
    () => resolveProviderEndpointValue(endpointChoices, activeTag?.endpoint ?? ''),
    [endpointChoices, activeTag?.endpoint],
  );
  const endpointProtocol = endpointChoices.find((entry) => entry.value === endpointValue)?.protocol
    ?? selectedAccount?.protocol
    ?? selectedAccount?.type
    ?? '';
  const unifiedEndpointOptions = useMemo<SelectOption<string>[]>(() => endpointChoices.map((choice) => ({
    value: choice.value,
    title: `${formatProtocolShortLabel(choice.protocol)} · ${choice.label}`,
    selectedLabel: <EndpointOptionLabel protocol={choice.protocol} baseUrl={choice.label} align />,
    label: <EndpointOptionLabel protocol={choice.protocol} baseUrl={choice.label} align />,
  })), [endpointChoices]);

  useEffect(() => {
    if (!activeTag || activeTag.endpoint === endpointValue) return;
    setTags((previous) => previous.map((tag) => (
      tag.key === activeTag.key ? { ...tag, endpoint: endpointValue } : tag
    )));
  }, [activeTag, endpointValue]);

  const recommendedReasoningLevels = useMemo(
    () => cleanReasoningLevels(capabilities?.reasoning_levels),
    [capabilities?.reasoning_levels],
  );
  const configuredReasoningLevels = draft.configuredReasoningLevels;
  useEffect(() => {
    setUseFullReasoningLevels(false);
  }, [capabilities?.reasoning_levels, activeTag?.key]);
  const effectiveReasoningLevels = useMemo(() => {
    if (draft.useFullReasoningLevels) return STANDARD_REASONING_LEVELS;
    return recommendedReasoningLevels ?? configuredReasoningLevels ?? STANDARD_REASONING_LEVELS;
  }, [recommendedReasoningLevels, configuredReasoningLevels, draft.useFullReasoningLevels]);

  const reasoningEffortOptions = useMemo<SelectOption<string>[]>(() => {
    const options: SelectOption<string>[] = [{ value: '', label: t('settings.effortDefault') }];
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
    if (!draft.reasoningEffort) return;
    if (!effectiveReasoningLevels.includes(draft.reasoningEffort.toLowerCase())) {
      setReasoningEffort('');
    }
  }, [effectiveReasoningLevels, draft.reasoningEffort]);

  const filtered = useMemo(() => {
    const query = model.trim().toLowerCase();
    if (!query) return candidates;
    return candidates.filter((entry) => entry.id.toLowerCase().includes(query));
  }, [candidates, model]);

  useEffect(() => {
    setHighlight(0);
    setHighlightActive(false);
  }, [model, candidates]);

  useEffect(() => {
    if (!modelMenuOpen) return;
    const onDown = (event: MouseEvent) => {
      const target = event.target as Node;
      if (!modelWrapRef.current?.contains(target) && !modelMenuRef.current?.contains(target)) {
        setModelMenuOpen(false);
      }
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, [modelMenuOpen]);

  useLayoutEffect(() => {
    if (!modelMenuOpen) {
      setModelMenuPos(null);
      return;
    }
    const place = () => {
      const anchor = modelInputRef.current;
      const menu = modelMenuRef.current;
      if (!anchor || !menu) return;
      const zoom = getPageZoom() || 1;
      const rect = anchor.getBoundingClientRect();
      const refreshRect = modelRefreshRef.current?.getBoundingClientRect();
      const viewport = window.visualViewport;
      const viewLeft = (viewport?.offsetLeft ?? 0) / zoom;
      const viewTop = (viewport?.offsetTop ?? 0) / zoom;
      const viewWidth = (viewport?.width ?? window.innerWidth) / zoom;
      const viewHeight = (viewport?.height ?? window.innerHeight) / zoom;
      const margin = 8;
      const gap = 4;
      const maxWidth = Math.max(0, viewWidth - margin * 2);
      // 先量内容宽度，再以“输入框左边缘到刷新按钮右边缘”的距离为下限。
      const previousWidth = menu.style.width;
      const previousMinWidth = menu.style.minWidth;
      const previousMaxWidth = menu.style.maxWidth;
      menu.style.width = 'max-content';
      menu.style.minWidth = '0';
      menu.style.maxWidth = `${maxWidth}px`;
      const naturalWidth = menu.getBoundingClientRect().width / zoom;
      menu.style.width = previousWidth;
      menu.style.minWidth = previousMinWidth;
      menu.style.maxWidth = previousMaxWidth;
      const minWidth = Math.max(
        rect.width / zoom,
        refreshRect ? (refreshRect.right - rect.left) / zoom : 0,
      );
      const width = Math.max(0, Math.min(Math.max(minWidth, naturalWidth), maxWidth));
      const left = Math.max(viewLeft + margin, Math.min(rect.left / zoom, viewLeft + viewWidth - width - margin));
      const borderHeight = Math.max(0, menu.offsetHeight - menu.clientHeight);
      const naturalHeight = Math.ceil(menu.scrollHeight + borderHeight);
      const spaceBelow = viewTop + viewHeight - rect.bottom / zoom - gap - margin;
      const spaceAbove = rect.top / zoom - viewTop - gap - margin;
      const minUsefulBelow = Math.min(naturalHeight, 240);
      const openBelow = spaceBelow >= minUsefulBelow || spaceBelow >= spaceAbove;
      const maxHeight = Math.max(48, Math.min(naturalHeight, openBelow ? spaceBelow : spaceAbove));
      const top = openBelow
        ? rect.bottom / zoom + gap
        : Math.max(viewTop + margin, rect.top / zoom - gap - maxHeight);
      setModelMenuPos({ top: Math.round(top), left: Math.round(left), width: Math.round(width), maxHeight: Math.round(maxHeight) });
    };
    place();
    const frame = window.requestAnimationFrame(place);
    window.addEventListener('resize', place);
    window.addEventListener('scroll', place, true);
    window.addEventListener('jeikcode:zoom_change', place);
    window.visualViewport?.addEventListener('resize', place);
    window.visualViewport?.addEventListener('scroll', place);
    return () => {
      window.cancelAnimationFrame(frame);
      window.removeEventListener('resize', place);
      window.removeEventListener('scroll', place, true);
      window.removeEventListener('jeikcode:zoom_change', place);
      window.visualViewport?.removeEventListener('resize', place);
      window.visualViewport?.removeEventListener('scroll', place);
    };
  }, [modelMenuOpen, filtered]);

  const applyCapabilitiesToDraft = (tagKey: string, next: ModelCapabilities, force = false) => {
    setDrafts((previous) => {
      const current = previous[tagKey];
      if (!current) return previous;
      const patch: Partial<ModelDraft> = {};
      if (force || !current.touched.contextWindow) {
        if (next.context_window !== null && next.context_window > 0) {
          patch.contextWindow = next.context_window;
        } else if (current.contextWindow === '') {
          patch.contextWindow = DEFAULT_CONTEXT_WINDOW;
        }
      }
      if (force || !current.touched.maxTokens) {
        if (next.max_output_tokens !== null && next.max_output_tokens > 0) {
          patch.maxTokens = next.max_output_tokens;
        } else if (current.maxTokens === '') {
          patch.maxTokens = DEFAULT_MAX_OUTPUT_TOKENS;
        }
      }
      if (force || !current.touched.supportsVision) {
        if (next.supports_vision !== null) patch.supportsVision = next.supports_vision;
      }
      if (force || !current.touched.supportsVideo) {
        if (next.supports_video !== null) patch.supportsVideo = next.supports_video;
      }
      if (force || !current.touched.supportsAudio) {
        if (next.supports_audio !== null) patch.supportsAudio = next.supports_audio;
      }
      if (force || !current.touched.supportsRichMedia) {
        if (next.supports_rich_media !== null) patch.supportsRichMedia = next.supports_rich_media;
      }
      if (force || !current.touched.reasoningModel) {
        if (next.reasoning_model !== null) {
          patch.reasoningModel = next.reasoning_model;
          if (!current.touched.reasoningHistory) {
            patch.reasoningHistory = next.reasoning_model ? 'include' : 'exclude';
          }
        }
      }
      const nextLevels = cleanReasoningLevels(next.reasoning_levels);
      if (nextLevels) {
        patch.configuredReasoningLevels = nextLevels;
      }
      const touched = force ? {
        ...current.touched,
        contextWindow: next.context_window !== null,
        maxTokens: next.max_output_tokens !== null,
        supportsVision: next.supports_vision !== null,
        supportsVideo: next.supports_video !== null,
        supportsAudio: next.supports_audio !== null,
        supportsRichMedia: next.supports_rich_media !== null,
        reasoningModel: next.reasoning_model !== null,
      } : current.touched;
      return { ...previous, [tagKey]: { ...current, ...patch, touched } };
    });
  };

  const capabilityKey = (tag: ModelTag) => `${account}\n${tag.endpoint}\n${tag.model}`;
  const getCapabilitiesForTag = async (tag: ModelTag, force = false): Promise<ModelCapabilities | null> => {
    if (!selectedAccount || !tag.model.trim()) return null;
    const key = capabilityKey(tag);
    if (!force) {
      const cached = capabilityMemoRef.current.get(key);
      if (cached) return cached;
    }
    try {
      const next = await fetchModelCapabilities({
        account,
        endpoint: tag.endpoint || undefined,
        skip_tls_verify: selectedAccount.skip_tls_verify,
        model: tag.model,
      });
      capabilityMemoRef.current.set(key, next);
      return next;
    } catch {
      return null;
    }
  };

  const loadCapabilities = async (tag: ModelTag, force = false) => {
    const requestId = ++capabilityRequestRef.current;
    const next = await getCapabilitiesForTag(tag, force);
    if (!next || requestId !== capabilityRequestRef.current || activeTagKeyRef.current !== tag.key) return;
    setCapabilities(next);
    if (!tag.selectionName) applyCapabilitiesToDraft(tag.key, next);
  };

  const selectTag = (key: string) => {
    const tag = tags.find((entry) => entry.key === key);
    if (!tag) return;
    capabilityRequestRef.current += 1;
    activeTagKeyRef.current = key;
    setActiveTagKey(key);
    setModel('');
    setModelMenuOpen(false);
    setCapabilities(capabilityMemoRef.current.get(capabilityKey(tag)) ?? null);
    if (tag.model) void loadCapabilities(tag);
  };

  const addTag = (modelId: string, endpointId?: string, candidate?: MergedUpstreamModel) => {
    const id = modelId.trim();
    if (!id || !selectedAccount) return;
    const existing = tags.find((tag) => tag.model === id);
    if (existing) {
      selectTag(existing.key);
      return;
    }
    const choices = buildProviderEndpointChoices(selectedAccount, endpoints);
    const endpoint = endpointId && choices.some((choice) => choice.value === endpointId)
      ? endpointId
      : choices[0]?.value ?? '';
    const key = `model-tag-${tagSeq.current++}`;
    const tag: ModelTag = { key, model: id, endpoint };
    const matchedCandidate = candidate ?? candidates.find((entry) => entry.id === id);
    capabilityRequestRef.current += 1;
    activeTagKeyRef.current = key;
    setTags((previous) => [...previous, tag]);
    setDrafts((previous) => ({ ...previous, [key]: makeDraft(undefined, matchedCandidate) }));
    setActiveTagKey(key);
    setModel('');
    setModelMenuOpen(false);
    setCapabilities(null);
    void loadCapabilities(tag, true);
  };

  const removeTag = (key: string) => {
    const index = tags.findIndex((tag) => tag.key === key);
    if (index < 0) return;
    const next = tags.filter((tag) => tag.key !== key);
    setTags(next);
    setDrafts((previous) => {
      const copy = { ...previous };
      delete copy[key];
      return copy;
    });
    if (activeTagKeyRef.current === key) {
      const nextActive = next[Math.min(index, next.length - 1)];
      if (nextActive) selectTag(nextActive.key);
      else {
        activeTagKeyRef.current = '';
        setActiveTagKey('');
        setCapabilities(null);
      }
    }
  };

  const updateTagEndpoint = (key: string, endpoint: string) => {
    const tag = tags.find((entry) => entry.key === key);
    if (tag) capabilityMemoRef.current.delete(capabilityKey(tag));
    setTags((previous) => previous.map((tag) => tag.key === key ? { ...tag, endpoint } : tag));
    if (tag && activeTagKeyRef.current === key) {
      setCapabilities(null);
      void loadCapabilities({ ...tag, endpoint }, true);
    }
  };

  useEffect(() => {
    if (isEdit && activeTag?.model && selectedAccount) {
      void loadCapabilities(activeTag);
    }
    // 编辑已有模型时打开弹窗即拉取本地推荐，便于下拉框直接展示推荐档位。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [account]);

  const adoptRecommendations = () => {
    if (!activeTag || !capabilities) return;
    applyCapabilitiesToDraft(activeTag.key, capabilities, true);
  };

  const refreshUpstream = async () => {
    if (!selectedAccount || refreshTargets.length === 0) {
      setFetchTone('error');
      setFetchStatus(t('settings.needAccountFirst'));
      return;
    }
    setFetching(true);
    setFetchTone('info');
    setFetchStatus(t('settings.upstreamFetching'));
    setModelMenuOpen(true);
    const failures: string[] = [];
    const results = await Promise.all(refreshTargets.map(async (endpoint) => {
      try {
        const models = await fetchUpstreamModels({
          account,
          endpoint: endpoint.id || undefined,
          protocol: endpoint.protocol,
          base_url: endpoint.id ? undefined : endpoint.base_url,
          skip_tls_verify: selectedAccount.skip_tls_verify,
        });
        return { endpoint, models };
      } catch (cause: unknown) {
        failures.push(cause instanceof Error ? cause.message : String(cause));
        return { endpoint, models: [] as UpstreamModel[] };
      }
    }));
    const merged = mergeUpstreamModelCandidates(results);
    setCandidates(merged);
    if (merged.length) {
      setFetchTone('ok');
      setFetchStatus(t('settings.upstreamLoaded', { n: merged.length }));
    } else if (failures.length) {
      setFetchTone('error');
      setFetchStatus(`${t('settings.upstreamFailed')}: ${failures[0]}`);
    } else {
      setFetchTone('info');
      setFetchStatus(t('settings.upstreamEmpty'));
    }
    setFetching(false);
  };

  const runProbe = async () => {
    if (!selectedAccount || !activeTag?.model.trim()) {
      setFetchTone('error');
      setFetchStatus(t('settings.allRequired'));
      return;
    }
    const tag = activeTag;
    setProbing(true);
    setProbeResults((previous) => {
      const copy = { ...previous };
      delete copy[tag.key];
      return copy;
    });
    try {
      const result = await probeUpstreamModel({
        account,
        endpoint: tag.endpoint || undefined,
        skip_tls_verify: selectedAccount.skip_tls_verify,
        model: tag.model,
      });
      setProbeResults((previous) => ({
        ...previous,
        [tag.key]: { ok: result.ok, latencyMs: result.latency_ms, error: result.error },
      }));
    } catch (cause: unknown) {
      setProbeResults((previous) => ({
        ...previous,
        [tag.key]: { ok: false, latencyMs: 0, error: cause instanceof Error ? cause.message : String(cause) },
      }));
    } finally {
      setProbing(false);
    }
  };

  const handleSave = async () => {
    const pendingModelId = tags.length === 0 ? model.trim() : '';
    const effectiveTags: ModelTag[] = pendingModelId && selectedAccount
      ? [{
          key: 'pending-inline-model',
          model: pendingModelId,
          endpoint: resolveProviderEndpointValue(endpointChoices, ''),
        }]
      : tags;
    if (!selectedAccount || effectiveTags.length === 0) {
      setError(t('settings.allRequired'));
      return;
    }
    setSaving(true);
    setError(null);
    const saved: Array<{ name: string; setDefault: boolean }> = [];
    const newTags: Array<{ tag: ModelTag; setDefault: boolean }> = [];
    const newModels: ProviderSetupModel[] = [];
    try {
      for (const tag of effectiveTags) {
        const tagDraft = drafts[tag.key] ?? makeDraft();
        const recommended = await getCapabilitiesForTag(tag);
        const finalSupportsVision = !tag.selectionName && !tagDraft.touched.supportsVision && recommended?.supports_vision != null
          ? recommended.supports_vision
          : tagDraft.supportsVision;
        const finalSupportsVideo = !tag.selectionName && !tagDraft.touched.supportsVideo && recommended?.supports_video != null
          ? recommended.supports_video
          : tagDraft.supportsVideo;
        const finalSupportsAudio = !tag.selectionName && !tagDraft.touched.supportsAudio && recommended?.supports_audio != null
          ? recommended.supports_audio
          : tagDraft.supportsAudio;
        const finalSupportsRichMedia = !tag.selectionName && !tagDraft.touched.supportsRichMedia && recommended?.supports_rich_media != null
          ? recommended.supports_rich_media
          : tagDraft.supportsRichMedia;
        const finalReasoningModel = !tag.selectionName && !tagDraft.touched.reasoningModel && recommended?.reasoning_model != null
          ? recommended.reasoning_model
          : tagDraft.reasoningModel;
        const isOff = tagDraft.reasoningEffort === 'off';
        const effectiveBudget = tagDraft.thinkingBudget;
        const recommendedLevels = cleanReasoningLevels(recommended?.reasoning_levels);
        const advanced = {
          supports_vision: finalSupportsVision,
          supports_video: finalSupportsVideo,
          supports_audio: finalSupportsAudio,
          supports_rich_media: finalSupportsRichMedia,
          reasoning_model: finalReasoningModel,
          reasoning_effort: finalReasoningModel && tagDraft.reasoningEffort ? tagDraft.reasoningEffort : null,
          reasoning_levels: finalReasoningModel
            ? recommendedLevels
              ? (tagDraft.useFullReasoningLevels ? [...STANDARD_REASONING_LEVELS] : recommendedLevels)
              : tagDraft.configuredReasoningLevels
            : null,
          reasoning_history: finalReasoningModel
            ? (tagDraft.touched.reasoningHistory || editing?.reasoning_history
                ? tagDraft.reasoningHistory
                : 'include')
            : null,
          thinking_enabled: finalReasoningModel ? !isOff : (tag.selectionName ? null : undefined),
          thinking_type: isOff ? 'disabled' : (tag.selectionName ? null : undefined),
          thinking_budget: isOff
            ? 0
            : (finalReasoningModel && tagDraft.budgetEnabled && effectiveBudget !== ''
                ? Math.max(1024, Number(effectiveBudget))
                : null),
        };
        const contextWindow = tag.selectionName
          ? (tagDraft.touched.contextWindow && tagDraft.contextWindow !== '' && Number(tagDraft.contextWindow) > 0
              ? Number(tagDraft.contextWindow)
              : undefined)
          : (!tagDraft.touched.contextWindow && recommended?.context_window != null && recommended.context_window > 0
              ? recommended.context_window
              : (tagDraft.contextWindow !== '' && Number(tagDraft.contextWindow) > 0
                  ? Number(tagDraft.contextWindow)
                  : DEFAULT_CONTEXT_WINDOW));
        const maxTokens = !tag.selectionName && !tagDraft.touched.maxTokens && recommended?.max_output_tokens != null && recommended.max_output_tokens > 0
          ? recommended.max_output_tokens
          : tagDraft.maxTokens;
        const maxTokensValue = maxTokens !== '' && Number(maxTokens) > 0
          ? Number(maxTokens)
          : (tag.selectionName ? null : DEFAULT_MAX_OUTPUT_TOKENS);
        const endpoint = endpoints.find((entry) => entry.id === tag.endpoint && entry.account === account);

        if (tag.selectionName) {
          const updated = await updateProvider(tag.selectionName, {
            model: tag.model.trim(),
            account,
            endpoint: endpoint?.id ?? null,
            context_window: contextWindow,
            clear_context_window: tagDraft.touched.contextWindow && contextWindow === undefined,
            max_tokens: maxTokensValue,
            clear_max_tokens: maxTokensValue === null,
            allow_duplicate: true,
            ...advanced,
          });
          saved.push({ name: updated.name || tag.selectionName, setDefault: tagDraft.setDefault });
        } else {
          newTags.push({ tag, setDefault: tagDraft.setDefault });
          const setupModel: ProviderSetupModel = {
            name: providerModelSelectionId(account, tag.model.trim()),
            model: tag.model.trim(),
            account,
            endpoint: endpoint?.id,
            context_window: contextWindow,
            max_tokens: maxTokensValue ?? undefined,
            supports_vision: advanced.supports_vision,
            supports_video: advanced.supports_video,
            supports_audio: advanced.supports_audio,
            supports_rich_media: advanced.supports_rich_media,
            reasoning_model: advanced.reasoning_model,
            reasoning_effort: advanced.reasoning_effort ?? undefined,
            reasoning_levels: advanced.reasoning_levels ?? undefined,
            reasoning_history: advanced.reasoning_history ?? undefined,
            thinking_enabled: advanced.thinking_enabled ?? undefined,
            thinking_budget: advanced.thinking_budget ?? undefined,
          };
          newModels.push(setupModel);
        }
      }

      if (newModels.length > 0) {
        const result = await setupProvider({
          account: { id: account },
          models: newModels,
        });
        result.model_ids.forEach((name, index) => {
          saved.push({ name, setDefault: newTags[index]?.setDefault ?? false });
        });
      }

      if (isEdit && !tags.some((tag) => tag.selectionName === editing?.name)) {
        await deleteProvider(editing!.name);
      }
      const defaultTarget = saved.find((entry) => entry.setDefault);
      if (defaultTarget) await setDefaultProvider(defaultTarget.name);
      else if (isEdit && editing?.is_default && !saved.some((entry) => entry.name === editing.name)) {
        if (saved[0]) await setDefaultProvider(saved[0].name);
      }
      onSaved(account);
    } catch (cause: unknown) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  ctrlSaveActionRef.current = () => {
    if (editingAccount || saving || accounts.length === 0) return;
    void handleSave();
  };

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey) return;
      if (event.key.toLowerCase() !== 's') return;
      event.preventDefault();
      event.stopPropagation();
      ctrlSaveActionRef.current();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const hasRecommendations = Boolean(
    capabilities && (
      capabilities.context_window != null
      || capabilities.max_output_tokens != null
      || capabilities.supports_vision != null
      || capabilities.supports_video != null
      || capabilities.supports_audio != null
      || capabilities.supports_rich_media != null
      || capabilities.reasoning_model != null
    ),
  );
  const activeProbeResult = activeTag ? probeResults[activeTag.key] : undefined;
  useEffect(() => {
    if (!activeProbeResult || !activeTag) return;
    const tagKey = activeTag.key;
    const timer = window.setTimeout(() => {
      setProbeResults((previous) => {
        const copy = { ...previous };
        delete copy[tagKey];
        return copy;
      });
    }, 3000);
    return () => window.clearTimeout(timer);
  }, [activeProbeResult, activeTag?.key]);

  const canSubmit = !saving && accounts.length > 0 && (tags.length > 0 || Boolean(model.trim()));

  return (
    <>
    <SettingsModal
      title={isEdit ? t('settings.editModel') : t('settings.addModel')}
      large
      cardClass="provider-form-card provider-form-card--models"
      onClose={onClose}
      footer={
        <>
          {hasRecommendations && (
            <button type="button" class="btn btn-ghost provider-form-adopt-btn" onClick={adoptRecommendations}>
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
            disabled={!canSubmit}
            onClick={() => void handleSave()}
          >
            <span>
              {isEdit
                ? saving ? t('settings.saving') : t('settings.save')
                : saving ? t('settings.adding') : t('settings.add')}
            </span>
            <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">Ctrl + S</span>
          </button>
        </>
      }
    >
      <div class="provider-form provider-form--models">
        {/* 卡片 1：来源提供商与模型选择区 */}
        <section class="provider-form-section provider-form-picker-card">
          <div class="provider-form-fields-group">
            <div class="provider-form-inline-row">
              <span class="provider-form-field-label">{t('settings.accountSelect')}</span>
              <div class="provider-form-inline-control">
                {accounts.length === 0 ? (
                  <span class="field-hint">{t('settings.needAccountFirst')}</span>
                ) : (
                  <div class="provider-account-picker-wrap">
                    <Select
                      portal
                      searchable
                      ariaLabel={t('settings.accountSelect')}
                      value={account}
                      options={accountOptions}
                      onChange={(value) => {
                        const nextAccount = accounts.find((entry) => entry.id === value);
                        const choices = buildProviderEndpointChoices(nextAccount, endpoints);
                        setAccount(value);
                        setTags((previous) => previous.map((tag) => ({
                          ...tag,
                          endpoint: choices.some((choice) => choice.value === tag.endpoint)
                            ? tag.endpoint
                            : choices[0]?.value ?? '',
                        })));
                        setCandidates([]);
                        setCapabilities(null);
                        setFetchStatus(null);
                        setProbeResults({});
                        setModel('');
                        capabilityMemoRef.current.clear();
                        capabilityRequestRef.current += 1;
                      }}
                    />
                    {selectedAccount && (
                      <button
                        type="button"
                        class="provider-account-edit-btn"
                        title={t('settings.editAccount')}
                        aria-label={t('settings.editAccount')}
                        onMouseDown={(event) => event.stopPropagation()}
                        onClick={(event) => {
                          event.stopPropagation();
                          setEditingAccount(selectedAccount);
                        }}
                      >
                        <PencilGlyph />
                      </button>
                    )}
                  </div>
                )}
              </div>
            </div>

            <div class="provider-form-inline-row provider-form-inline-row--model">
              <label class="provider-form-field-label" for={modelInputId}>{t('settings.modelId')}</label>
              <div class="provider-form-inline-control">
                <div class="provider-form-combobox" ref={modelWrapRef}>
                  <div class="provider-form-model-row">
                    <div class="provider-form-model-input-wrap">
                      <input
                        ref={modelInputRef}
                        id={modelInputId}
                        class={'menu-input provider-form-model-input' + (model.trim() ? ' has-add' : '')}
                        type="text"
                        aria-label={t('settings.modelId')}
                        placeholder={t('settings.modelIdPlaceholder')}
                        value={model}
                        onFocus={() => setModelMenuOpen(true)}
                        onInput={(event) => {
                          setModel((event.target as HTMLInputElement).value);
                          setHighlightActive(false);
                          setModelMenuOpen(true);
                        }}
                        onKeyDown={(event) => {
                          if ((event as KeyboardEvent & { isComposing?: boolean }).isComposing) return;
                          if (event.key === 'ArrowDown' && filtered.length > 0) {
                            event.preventDefault();
                            setModelMenuOpen(true);
                            setHighlight((value) => (highlightActive ? Math.min(value + 1, filtered.length - 1) : 0));
                            setHighlightActive(true);
                          } else if (event.key === 'ArrowUp' && filtered.length > 0) {
                            event.preventDefault();
                            setModelMenuOpen(true);
                            setHighlight((value) => (highlightActive ? Math.max(value - 1, 0) : filtered.length - 1));
                            setHighlightActive(true);
                          } else if (event.key === 'Enter') {
                            event.preventDefault();
                            const typed = model.trim();
                            if (modelMenuOpen && highlightActive && filtered[highlight]) {
                              const candidate = filtered[highlight]!;
                              addTag(candidate.id, candidate.endpoint, candidate);
                            } else if (typed) {
                              const exact = candidates.find((entry) => entry.id.toLowerCase() === typed.toLowerCase());
                              if (exact) addTag(exact.id, exact.endpoint, exact);
                              else addTag(typed);
                            } else if (modelMenuOpen && filtered[highlight]) {
                              const candidate = filtered[highlight]!;
                              addTag(candidate.id, candidate.endpoint, candidate);
                            }
                          } else if (event.key === 'Escape') {
                            setHighlightActive(false);
                            setModelMenuOpen(false);
                          }
                        }}
                      />
                      {model.trim() && (
                        <button
                          type="button"
                          class="provider-form-model-add-inline"
                          title={t('settings.add')}
                          aria-label={t('settings.add')}
                          onMouseDown={(event) => event.preventDefault()}
                          onClick={() => addTag(model)}
                        >
                          <PlusGlyph />
                        </button>
                      )}
                      <button
                        type="button"
                        class="provider-form-model-chevron-btn"
                        aria-label={t('settings.modelId')}
                        aria-expanded={modelMenuOpen && filtered.length > 0}
                        onMouseDown={(event) => event.preventDefault()}
                        onClick={() => {
                          const inputEl = document.getElementById(modelInputId) as HTMLInputElement | null;
                          if (modelMenuOpen && filtered.length > 0) {
                            setModelMenuOpen(false);
                          } else {
                            inputEl?.focus();
                            setModelMenuOpen(true);
                          }
                        }}
                      >
                        <ChevronGlyph up={modelMenuOpen && filtered.length > 0} />
                      </button>
                    </div>
                    <button
                      ref={modelRefreshRef}
                      type="button"
                      class={'btn provider-form-refresh-btn' + (fetching ? ' is-loading' : '')}
                      disabled={fetching || !selectedAccount || refreshTargets.length === 0}
                      title={fetchStatus || t('settings.upstreamRefresh')}
                      aria-label={t('settings.upstreamRefresh')}
                      onClick={() => void refreshUpstream()}
                    >
                      <RefreshGlyph />
                      {candidates.length > 0 && !fetching && (
                        <span class="provider-form-refresh-count">{candidates.length}</span>
                      )}
                    </button>
                  </div>
                  {fetchStatus && (
                    <div
                      class={'provider-form-status' + (fetchTone === 'error' ? ' is-error' : fetchTone === 'ok' ? ' is-ok' : '')}
                      role={fetchTone === 'error' ? 'alert' : 'status'}
                      aria-live={fetchTone === 'error' ? 'assertive' : 'polite'}
                    >
                      {fetchStatus}
                    </div>
                  )}
                  {modelMenuOpen && filtered.length > 0 && typeof document !== 'undefined' && createPortal(
                    <div
                      ref={modelMenuRef}
                      class="provider-form-model-menu"
                      role="listbox"
                      aria-label={t('settings.modelId')}
                      style={modelMenuPos ? {
                        position: 'fixed',
                        top: `${modelMenuPos.top}px`,
                        left: `${modelMenuPos.left}px`,
                        width: `${modelMenuPos.width}px`,
                        minWidth: `${modelMenuPos.width}px`,
                        maxHeight: `${modelMenuPos.maxHeight}px`,
                        visibility: 'visible',
                        zIndex: 2_147_483_647,
                      } : { position: 'fixed', top: '0', left: '0', width: 'max-content', maxWidth: 'calc(100vw - 16px)', visibility: 'hidden', zIndex: 2_147_483_647 }}
                    >
                      {filtered.slice(0, 80).map((entry, index) => {
                        const alreadyAdded = tags.some((tag) => tag.model === entry.id);
                        return (
                          <button
                            key={entry.id}
                            type="button"
                            role="option"
                            aria-selected={alreadyAdded}
                            class={'provider-form-model-option' + (index === highlight ? ' active' : '') + (alreadyAdded ? ' is-added' : '')}
                            onMouseDown={(event) => {
                              event.preventDefault();
                              addTag(entry.id, entry.endpoint, entry);
                            }}
                            onMouseEnter={() => {
                              setHighlight(index);
                              setHighlightActive(true);
                            }}
                          >
                            <span class="provider-form-model-option-main">
                              <span class="provider-form-model-option-id">{entry.id}</span>
                              <span class="provider-form-model-option-endpoint">
                                <span class="provider-form-model-option-url" title={entry.base_url}>{entry.base_url}</span>
                                <span class={`provider-proto-select-item proto-${protocolTag(entry.protocol)?.tone ?? 'neutral'}`}>
                                  {formatProtocolShortLabel(entry.protocol)}
                                </span>
                              </span>
                            </span>
                            <span class="provider-form-model-option-icon">
                              {alreadyAdded ? <CheckGlyph /> : <PlusGlyph />}
                            </span>
                          </button>
                        );
                      })}
                    </div>,
                    document.body,
                  )}
                </div>
              </div>
            </div>
          </div>

          {tags.length > 0 && (
            <div class="provider-form-tag-strip" role="tablist" aria-label={t('settings.modelId')}>
              {tags.map((tag) => {
                const selected = tag.key === activeTag?.key;
                const tagEndpoint = endpointChoices.find((entry) => entry.value === tag.endpoint) ?? endpointChoices[0];
                const tagProto = tagEndpoint?.protocol ?? selectedAccount?.protocol ?? selectedAccount?.type;
                const tagIsDefault = Boolean(drafts[tag.key]?.setDefault);
                return (
                  <div
                    class={'provider-form-model-chip' + (selected ? ' active' : '')}
                    key={tag.key}
                  >
                    <button
                      type="button"
                      role="tab"
                      aria-selected={selected}
                      class="provider-form-model-chip-main"
                      onClick={() => selectTag(tag.key)}
                      title={tag.model}
                    >
                      <ProtocolDot protocol={tagProto} />
                      <span class="provider-form-model-chip-id">{tag.model}</span>
                      {tagIsDefault && (
                        <span class="provider-form-model-chip-star" aria-hidden="true">
                          <CheckGlyph size={11} />
                        </span>
                      )}
                    </button>
                    <button
                      type="button"
                      class="provider-form-model-chip-remove"
                      title={t('settings.delete')}
                      aria-label={t('settings.delete')}
                      onClick={() => removeTag(tag.key)}
                    >
                      ×
                    </button>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* 卡片 2：当前选中模型的详细配置 */}
        {activeTag && (
          <section class="provider-form-section provider-form-config-card">
            <div class="provider-form-config-head">
              <div class="provider-form-config-identity">
                <ProtocolDot protocol={endpointProtocol} />
                <span class="provider-form-config-model-name" title={activeTag.model}>
                  {activeTag.model}
                </span>
              </div>
              <div class="provider-form-config-actions">
                {activeProbeResult && (
                  <span
                    class={'provider-form-probe-pill ' + (activeProbeResult.ok ? 'ok' : 'bad')}
                    title={activeProbeResult.error || (activeProbeResult.ok ? `${activeProbeResult.latencyMs} ms` : undefined)}
                    aria-label={activeProbeResult.ok ? `${activeProbeResult.latencyMs} ms` : t('settings.probeFailedShort')}
                  >
                    {activeProbeResult.ok ? `${activeProbeResult.latencyMs} ms` : t('settings.probeFailedShort')}
                  </span>
                )}
                <button
                  type="button"
                  class="provider-form-probe-trigger"
                  disabled={probing || !selectedAccount || !activeTag.model.trim()}
                  title={t('settings.probeHint')}
                  aria-label={t('settings.probe')}
                  onClick={() => void runProbe()}
                >
                  <ProbeGlyph />
                  <span>{probing ? '…' : t('settings.probe')}</span>
                </button>
              </div>
            </div>

            <div class="provider-form-fields-group">
              {endpointChoices.length > 0 && (
                <div class="provider-form-inline-row">
                  <span class="provider-form-field-label">{t('settings.endpoint')}</span>
                  <div class="provider-form-inline-control">
                    {endpointChoices.length === 1 ? (
                      <div
                        class="provider-endpoint-static"
                        title={`${formatProtocolShortLabel(endpointChoices[0]!.protocol)} · ${endpointChoices[0]!.label}`}
                      >
                        <EndpointOptionLabel
                          protocol={endpointChoices[0]!.protocol}
                          baseUrl={endpointChoices[0]!.label}
                        />
                      </div>
                    ) : (
                      <Select
                        portal
                        searchable
                        class="provider-endpoint-select"
                        ariaLabel={t('settings.endpoint')}
                        value={endpointValue}
                        options={unifiedEndpointOptions}
                        onChange={(value) => updateTagEndpoint(activeTag.key, value)}
                      />
                    )}
                  </div>
                </div>
              )}

              <div class="provider-form-inline-row">
                <span class="provider-form-field-label">{t('settings.contextWindowInput')}</span>
                <div class="provider-form-inline-control">
                  <ContextWindowControl
                    portal
                    searchable
                    value={draft.contextWindow}
                    onChange={(value) => {
                      markTouched('contextWindow');
                      setContextWindow(value);
                    }}
                  />
                </div>
              </div>

              <div class="provider-form-inline-row">
                <span class="provider-form-field-label">{t('settings.maxTokensOutput')}</span>
                <div class="provider-form-inline-control">
                  <div class="provider-form-token-select">
                    <Select
                      portal
                      searchable
                      ariaLabel={t('settings.maxTokensOutput')}
                      value={draft.maxTokens === '' ? 'custom' : MAX_OUTPUT_PRESETS.includes(Number(draft.maxTokens)) ? String(draft.maxTokens) : 'custom'}
                      options={[
                        ...MAX_OUTPUT_PRESETS.map((value) => ({ value: String(value), label: fmtMaxTokens(value) })),
                        { value: 'custom', label: t('settings.customTokens') },
                      ]}
                      onChange={(value) => {
                        markTouched('maxTokens');
                        if (value === 'custom') {
                          if (draft.maxTokens === '') setMaxTokens(DEFAULT_MAX_OUTPUT_TOKENS);
                        } else {
                          setMaxTokens(Number(value));
                        }
                      }}
                    />
                    <input
                      type="number"
                      class="menu-input provider-form-token-input"
                      aria-label={t('settings.customTokens')}
                      min="1"
                      step="1"
                      placeholder="Tokens"
                      value={draft.maxTokens}
                      onInput={(event) => {
                        markTouched('maxTokens');
                        const value = parseInt((event.target as HTMLInputElement).value, 10);
                        setMaxTokens(isNaN(value) || value <= 0 ? '' : value);
                      }}
                    />
                  </div>
                </div>
              </div>
            </div>

            <div class="provider-form-switches-group">
              <label class="provider-form-toggle-row">
                <span class="provider-form-field-label">{t('settings.setAsDefault')}</span>
                <span class="ds-switch">
                  <input
                    type="checkbox"
                    class="ds-switch-input"
                    aria-label={t('settings.setAsDefault')}
                    checked={draft.setDefault}
                    disabled={editing?.is_default && activeTag?.selectionName === editing.name}
                    onChange={(event) => setSetDefault((event.target as HTMLInputElement).checked)}
                  />
                  <span class="ds-switch-track" aria-hidden="true"><span class="ds-switch-thumb" /></span>
                </span>
              </label>

              <div class="provider-form-modality-grid">
                <button
                  type="button"
                  class={`provider-form-modality-chip${draft.supportsVision ? ' is-active' : ''}`}
                  aria-pressed={draft.supportsVision}
                  onClick={() => {
                    markTouched('supportsVision');
                    setSupportsVision(!draft.supportsVision);
                  }}
                >
                  <ImageCapabilityIcon size={14} />
                  <span>{t('settings.supportsVision')}</span>
                </button>
                <button
                  type="button"
                  class={`provider-form-modality-chip${draft.supportsVideo ? ' is-active' : ''}`}
                  aria-pressed={draft.supportsVideo}
                  disabled
                  title={t('settings.supportsVideo')}
                >
                  <VideoCapabilityIcon size={14} />
                  <span>{t('settings.supportsVideo')}</span>
                </button>
                <button
                  type="button"
                  class={`provider-form-modality-chip${draft.supportsAudio ? ' is-active' : ''}`}
                  aria-pressed={draft.supportsAudio}
                  disabled
                  title={t('settings.supportsAudio')}
                >
                  <AudioCapabilityIcon size={14} />
                  <span>{t('settings.supportsAudio')}</span>
                </button>
                <button
                  type="button"
                  class={`provider-form-modality-chip${draft.supportsRichMedia ? ' is-active' : ''}`}
                  aria-pressed={draft.supportsRichMedia}
                  disabled
                  title={t('settings.supportsRichMedia')}
                >
                  <RichMediaCapabilityIcon size={14} />
                  <span>{t('settings.supportsRichMedia')}</span>
                </button>
              </div>

              <label class="provider-form-toggle-row">
                <span class="provider-form-field-label">{t('settings.reasoningModel')}</span>
                <span class="ds-switch">
                  <input
                    type="checkbox"
                    class="ds-switch-input"
                    aria-label={t('settings.reasoningModel')}
                    checked={draft.reasoningModel}
                    onChange={(event) => {
                      markTouched('reasoningModel');
                      const next = (event.target as HTMLInputElement).checked;
                      setReasoningModel(next);
                    }}
                  />
                  <span class="ds-switch-track" aria-hidden="true"><span class="ds-switch-thumb" /></span>
                </span>
              </label>
            </div>

            {draft.reasoningModel && (
              <div class="provider-form-reasoning-panel">
                <div class="provider-form-inline-row">
                  <span class="provider-form-field-label">{t('settings.reasoningEffort')}</span>
                  <div class="provider-form-inline-control provider-form-effort-control">
                    <Select
                      portal
                      searchable
                      ariaLabel={t('settings.reasoningEffort')}
                      value={draft.reasoningEffort}
                      options={reasoningEffortOptions}
                      onChange={(value) => {
                        setReasoningEffort(value);
                        if (value === 'off' || value === 'none') {
                          setBudgetEnabled(false);
                          setThinkingBudget('');
                        } else if (draft.budgetEnabled) {
                          const nextBudget = DEFAULT_THINKING_BUDGETS[value] || 16384;
                          setThinkingBudget(nextBudget);
                        }
                      }}
                    />
                    {draft.reasoningEffort && draft.reasoningEffort !== 'off' && draft.reasoningEffort !== 'none' && (
                      <div
                        class={'provider-form-unit-input provider-form-budget-inline' + (!draft.budgetEnabled ? ' is-disabled' : '')}
                        title={t('settings.reasoningBudget')}
                      >
                        <label class="provider-form-budget-check">
                          <input
                            type="checkbox"
                            class="provider-form-budget-checkbox"
                            aria-label={t('settings.reasoningBudget')}
                            checked={draft.budgetEnabled}
                            onChange={(event) => {
                              const checked = (event.target as HTMLInputElement).checked;
                              if (checked) {
                                const fallback = DEFAULT_THINKING_BUDGETS[draft.reasoningEffort] || 16384;
                                updateDraft({
                                  budgetEnabled: true,
                                  thinkingBudget: draft.thinkingBudget !== '' && Number(draft.thinkingBudget) > 0
                                    ? draft.thinkingBudget
                                    : fallback,
                                });
                                window.requestAnimationFrame(() => budgetInputRef.current?.focus());
                              } else {
                                updateDraft({ budgetEnabled: false, thinkingBudget: '' });
                              }
                            }}
                          />
                          <span class="provider-form-budget-check-box" aria-hidden="true">
                            {draft.budgetEnabled && <CheckGlyph size={10} />}
                          </span>
                        </label>
                        {draft.budgetEnabled ? (
                          <>
                            <input
                              ref={budgetInputRef}
                              type="number"
                              inputMode="numeric"
                              class="provider-form-unit-input-field"
                              aria-label={t('settings.reasoningBudget')}
                              placeholder={String(DEFAULT_THINKING_BUDGETS[draft.reasoningEffort] || 16384)}
                              min="1024"
                              step="1024"
                              value={draft.thinkingBudget}
                              onInput={(event) => {
                                const raw = (event.target as HTMLInputElement).value;
                                const parsed = Number(raw);
                                setThinkingBudget(raw && Number.isFinite(parsed) && parsed > 0 ? Math.floor(parsed) : '');
                              }}
                              onBlur={() => {
                                if (typeof draft.thinkingBudget === 'number' && draft.thinkingBudget > 0) {
                                  setThinkingBudget(Math.max(1024, draft.thinkingBudget));
                                }
                              }}
                            />
                            <span class="provider-form-unit-suffix" aria-hidden="true">tokens</span>
                          </>
                        ) : (
                          <span class="provider-form-budget-placeholder">
                            {t('settings.reasoningBudgetOptional')}
                          </span>
                        )}
                      </div>
                    )}
                    {recommendedReasoningLevels && (
                      <button
                        type="button"
                        class="provider-form-levels-pill"
                        onClick={() => setUseFullReasoningLevels(!draft.useFullReasoningLevels)}
                      >
                        {draft.useFullReasoningLevels
                          ? t('settings.useRecommendedReasoningLevels')
                          : t('settings.useFullReasoningLevels')}
                      </button>
                    )}
                  </div>
                </div>

                <label class="provider-form-toggle-row provider-form-reasoning-toggle">
                  <span class="provider-form-field-label">{t('settings.historyInclude')}</span>
                  <span class="ds-switch">
                    <input
                      type="checkbox"
                      class="ds-switch-input"
                      aria-label={t('settings.historyInclude')}
                      checked={draft.reasoningHistory === 'include'}
                      onChange={(event) => {
                        setReasoningHistory((event.target as HTMLInputElement).checked ? 'include' : 'exclude');
                        markTouched('reasoningHistory');
                      }}
                    />
                    <span class="ds-switch-track" aria-hidden="true"><span class="ds-switch-thumb" /></span>
                  </span>
                </label>
              </div>
            )}
          </section>
        )}

        {error && (
          <div class="modal-error">
            {isEdit ? t('settings.updateFailed') : t('settings.addFailed')}: {error}
          </div>
        )}
      </div>
    </SettingsModal>

    {editingAccount && (
      <AccountFormDialog
        editing={editingAccount}
        catalog={catalog}
        endpoints={endpoints}
        zIndex={100020}
        onClose={() => setEditingAccount(null)}
        onSaved={(savedAccountId) => {
          setEditingAccount(null);
          capabilityMemoRef.current.clear();
          setProbeResults({});
          setFetchStatus(null);
          if (savedAccountId && savedAccountId !== account) {
            setAccount(savedAccountId);
            setCandidates([]);
          }
          void onConfigUpdated?.(savedAccountId);
        }}
      />
    )}
    </>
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
