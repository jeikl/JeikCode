import { useCallback, useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { Check, ChevronDown, X } from 'lucide-react';
import {
  DEFAULT_NETWORK_SETTINGS,
  getNetworkSecurity,
  getNetworkSettings,
  postNetworkSecurity,
  postNetworkSettings,
  type NetworkSecurityConfig,
  type NetworkSecurityMode,
  type NetworkSettingsConfig,
  type ProxyMode,
} from '../api';
import {
  applySecurityPresetMode,
  canSyncNetworkSecurity,
  clonePolicyShape,
  normalizeWhitelistEntry,
} from '../lib/networkSecurityState';
import {
  DEFAULT_WEBUI_TOKEN_TTL_SECS,
  TOKEN_TTL_UNITS,
  ttlPartsToSecs,
  ttlSecsToParts,
  type TokenTtlUnit,
} from '../lib/cidrHost';
import { useSettings } from '../settings';
import { getPageZoom } from '../lib/pageZoom';
import { SettingsPaneHeader } from './SettingsPaneHeader';

export interface NetworkSettingsPaneProps {
  onRegisterDirtyCheck?: (fn: () => boolean) => void;
}

type SecurityScenario = 'web_fetch' | 'upstream_models';

const DEFAULT_SECURITY: NetworkSecurityConfig = {
  web_fetch: {
    mode: 'strict',
    allow_loopback: false,
    allow_private: false,
    allow_link_local: false,
    allow_cgnat: false,
    allow_whitelist: false,
    whitelist: [],
    require_intranet_https: false,
    require_public_https: false,
  },
  upstream_models: {
    mode: 'local',
    allow_loopback: true,
    allow_private: true,
    allow_link_local: false,
    allow_cgnat: true,
    allow_whitelist: false,
    whitelist: [],
    require_intranet_https: false,
    require_public_https: false,
  },
  webui_token_ttl_secs: DEFAULT_WEBUI_TOKEN_TTL_SECS,
};

function cloneNetwork(src: NetworkSettingsConfig): NetworkSettingsConfig {
  return {
    proxy: { ...src.proxy },
  };
}

function cloneSecurity(src: NetworkSecurityConfig): NetworkSecurityConfig {
  return {
    web_fetch: clonePolicyShape(src.web_fetch, DEFAULT_SECURITY.web_fetch),
    upstream_models: clonePolicyShape(src.upstream_models, DEFAULT_SECURITY.upstream_models),
    webui_token_ttl_secs:
      typeof src.webui_token_ttl_secs === 'number' && Number.isFinite(src.webui_token_ttl_secs)
        ? Math.max(0, Math.round(src.webui_token_ttl_secs))
        : DEFAULT_WEBUI_TOKEN_TTL_SECS,
  };
}

function networkEqual(a: NetworkSettingsConfig, b: NetworkSettingsConfig): boolean {
  return (
    a.proxy.mode === b.proxy.mode &&
    a.proxy.http === b.proxy.http &&
    a.proxy.https === b.proxy.https &&
    a.proxy.all === b.proxy.all &&
    a.proxy.no_proxy === b.proxy.no_proxy
  );
}

function securityEqual(a: NetworkSecurityConfig, b: NetworkSecurityConfig): boolean {
  const ttlA = a.webui_token_ttl_secs ?? DEFAULT_WEBUI_TOKEN_TTL_SECS;
  const ttlB = b.webui_token_ttl_secs ?? DEFAULT_WEBUI_TOKEN_TTL_SECS;
  if (ttlA !== ttlB) return false;
  return (['web_fetch', 'upstream_models'] as const).every(
    (k) =>
      a[k].mode === b[k].mode &&
      a[k].allow_loopback === b[k].allow_loopback &&
      a[k].allow_private === b[k].allow_private &&
      a[k].allow_link_local === b[k].allow_link_local &&
      a[k].allow_cgnat === b[k].allow_cgnat &&
      a[k].allow_whitelist === b[k].allow_whitelist &&
      a[k].require_intranet_https === b[k].require_intranet_https &&
      a[k].require_public_https === b[k].require_public_https &&
      a[k].whitelist.length === b[k].whitelist.length &&
      a[k].whitelist.every((entry, idx) => entry === b[k].whitelist[idx]),
  );
}

export function NetworkSettingsPane({ onRegisterDirtyCheck }: NetworkSettingsPaneProps) {
  const { t } = useSettings();
  const [netDraft, setNetDraft] = useState<NetworkSettingsConfig>(() =>
    cloneNetwork(DEFAULT_NETWORK_SETTINGS),
  );
  const [netBaseline, setNetBaseline] = useState<NetworkSettingsConfig>(() =>
    cloneNetwork(DEFAULT_NETWORK_SETTINGS),
  );
  const [secDraft, setSecDraft] = useState<NetworkSecurityConfig>(() =>
    cloneSecurity(DEFAULT_SECURITY),
  );
  const [secBaseline, setSecBaseline] = useState<NetworkSecurityConfig>(() =>
    cloneSecurity(DEFAULT_SECURITY),
  );
  const [whitelistInputs, setWhitelistInputs] = useState<Record<SecurityScenario, string>>({
    web_fetch: '',
    upstream_models: '',
  });
  const [whitelistErrors, setWhitelistErrors] = useState<Record<SecurityScenario, string | null>>({
    web_fetch: null,
    upstream_models: null,
  });
  const whitelistInputRefs = useRef<Record<SecurityScenario, HTMLInputElement | null>>({
    web_fetch: null,
    upstream_models: null,
  });
  const [ttlEditing, setTtlEditing] = useState(false);
  const [ttlDraftText, setTtlDraftText] = useState('7');
  const [ttlUnit, setTtlUnit] = useState<TokenTtlUnit>('d');
  const [ttlAmount, setTtlAmount] = useState(7);
  const [unitMenuOpen, setUnitMenuOpen] = useState(false);
  const [unitMenuPos, setUnitMenuPos] = useState<{
    top: number;
    right: number;
    minWidth: number;
    openUp: boolean;
  } | null>(null);
  const ttlInputRef = useRef<HTMLInputElement | null>(null);
  const ttlPillRef = useRef<HTMLSpanElement | null>(null);
  const unitBtnRef = useRef<HTMLButtonElement | null>(null);
  const unitMenuRef = useRef<HTMLDivElement | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [savedSuccess, setSavedSuccess] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

  const netDirty = useMemo(() => !networkEqual(netDraft, netBaseline), [netDraft, netBaseline]);
  const secDirty = useMemo(() => !securityEqual(secDraft, secBaseline), [secDraft, secBaseline]);
  const dirty = netDirty || secDirty;
  const dirtyRef = useRef(false);
  const secDirtyRef = useRef(false);
  const savingRef = useRef(false);
  dirtyRef.current = dirty;
  secDirtyRef.current = secDirty;
  savingRef.current = saving;

  useEffect(() => {
    onRegisterDirtyCheck?.(() => dirtyRef.current);
  }, [onRegisterDirtyCheck]);

  useEffect(() => {
    let cancelled = false;
    const loadAll = () => {
      Promise.all([
        getNetworkSettings().catch(() => null),
        getNetworkSecurity().catch(() => null),
      ])
        .then(([netRes, secRes]) => {
          if (cancelled) return;
          if (netRes && !dirtyRef.current) {
            setNetDraft(cloneNetwork(netRes));
            setNetBaseline(cloneNetwork(netRes));
          }
          if (secRes && canSyncNetworkSecurity(secDirtyRef.current, savingRef.current)) {
            const cloned = cloneSecurity(secRes);
            const parts = ttlSecsToParts(cloned.webui_token_ttl_secs ?? DEFAULT_WEBUI_TOKEN_TTL_SECS);
            setTtlAmount(parts.amount);
            setTtlUnit(parts.unit);
            setTtlDraftText(String(parts.amount));
            setSecDraft(cloned);
            setSecBaseline(cloned);
          }
        })
        .finally(() => {
          if (!cancelled) setLoading(false);
        });
    };
    loadAll();
    window.addEventListener('jeikcode:config-reloaded', loadAll);
    return () => {
      cancelled = true;
      window.removeEventListener('jeikcode:config-reloaded', loadAll);
    };
  }, []);

  const isAtDefaults = useMemo(
    () =>
      networkEqual(netDraft, DEFAULT_NETWORK_SETTINGS) && securityEqual(secDraft, DEFAULT_SECURITY),
    [netDraft, secDraft],
  );

  const handleResetDefaults = useCallback(() => {
    setNetDraft(cloneNetwork(DEFAULT_NETWORK_SETTINGS));
    setSecDraft(cloneSecurity(DEFAULT_SECURITY));
    setTtlAmount(7);
    setTtlUnit('d');
    setTtlDraftText('7');
    setTtlEditing(false);
    setUnitMenuOpen(false);
    setWhitelistInputs({ web_fetch: '', upstream_models: '' });
    setWhitelistErrors({ web_fetch: null, upstream_models: null });
    setSavedSuccess(false);
    setSaveError(null);
  }, []);

  const handleSave = useCallback(async () => {
    if (saving) return;
    setSaving(true);
    savingRef.current = true;
    setSavedSuccess(false);
    setSaveError(null);
    try {
      const [savedNet, savedSec] = await Promise.all([
        postNetworkSettings(netDraft),
        postNetworkSecurity(secDraft),
      ]);
      setNetDraft(cloneNetwork(savedNet));
      setNetBaseline(cloneNetwork(savedNet));
      setSecDraft(cloneSecurity(savedSec));
      setSecBaseline(cloneSecurity(savedSec));
      setSavedSuccess(true);
      window.setTimeout(() => setSavedSuccess(false), 2000);
    } catch (err) {
      setSaveError(err instanceof Error ? err.message : String(err));
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }, [saving, netDraft, secDraft]);

  const applySecurityMode = (scenario: SecurityScenario, mode: NetworkSecurityMode) => {
    setWhitelistErrors((prev) => ({ ...prev, [scenario]: null }));
    setSecDraft((prev) => ({
      ...prev,
      [scenario]: applySecurityPresetMode(prev[scenario], mode),
    }));
  };

  const toggleSecurityFlag = (
    scenario: SecurityScenario,
    key:
      | 'allow_loopback'
      | 'allow_private'
      | 'allow_cgnat'
      | 'allow_link_local'
      | 'allow_whitelist'
      | 'require_intranet_https'
      | 'require_public_https',
    checked: boolean,
  ) => {
    if (key === 'allow_whitelist') {
      setWhitelistErrors((prev) => ({ ...prev, [scenario]: null }));
    }
    setSecDraft((prev) => ({
      ...prev,
      [scenario]: {
        ...prev[scenario],
        mode: 'custom',
        [key]: checked,
      },
    }));
    if (key === 'allow_whitelist' && checked) {
      window.requestAnimationFrame(() => {
        whitelistInputRefs.current[scenario]?.focus();
      });
    }
  };

  const commitWhitelistEntry = (scenario: SecurityScenario) => {
    const raw = whitelistInputs[scenario];
    if (!raw.trim()) return;
    const normalized = normalizeWhitelistEntry(raw);
    if (!normalized) {
      setWhitelistErrors((prev) => ({
        ...prev,
        [scenario]: t('settings.netSecWhitelistInvalid'),
      }));
      return;
    }
    setWhitelistErrors((prev) => ({ ...prev, [scenario]: null }));
    setWhitelistInputs((prev) => ({ ...prev, [scenario]: '' }));
    setSecDraft((prev) => {
      const current = prev[scenario];
      if (current.whitelist.includes(normalized)) return prev;
      return {
        ...prev,
        [scenario]: {
          ...current,
          mode: 'custom',
          allow_whitelist: true,
          whitelist: [...current.whitelist, normalized],
        },
      };
    });
  };

  const removeWhitelistEntry = (scenario: SecurityScenario, entry: string) => {
    setSecDraft((prev) => ({
      ...prev,
      [scenario]: {
        ...prev[scenario],
        whitelist: prev[scenario].whitelist.filter((item) => item !== entry),
      },
    }));
  };

  const commitTtlDraft = () => {
    const num = Number(ttlDraftText.replace(/[^\d]/g, ''));
    const nextAmount = Number.isFinite(num) && num >= 1 ? Math.min(9999, Math.round(num)) : ttlAmount;
    setTtlAmount(nextAmount);
    setTtlDraftText(String(nextAmount));
    setSecDraft((prev) => ({
      ...prev,
      webui_token_ttl_secs: ttlPartsToSecs(nextAmount, ttlUnit),
    }));
    setTtlEditing(false);
  };

  useEffect(() => {
    if (ttlEditing) {
      ttlInputRef.current?.focus();
      ttlInputRef.current?.select();
    }
  }, [ttlEditing]);

  const updateUnitMenuPos = useCallback(() => {
    const el = ttlPillRef.current ?? unitBtnRef.current;
    if (!el) return;
    const zoom = getPageZoom() || 1.0;
    const vv = window.visualViewport;
    const vpWidth = (vv?.width ?? window.innerWidth) / zoom;
    const vpHeight = (vv?.height ?? window.innerHeight) / zoom;
    const vpTop = (vv?.offsetTop ?? 0) / zoom;
    const vpLeft = (vv?.offsetLeft ?? 0) / zoom;
    const rect = el.getBoundingClientRect();
    const boxTop = rect.top / zoom;
    const boxBottom = rect.bottom / zoom;
    const boxRight = rect.right / zoom;
    const boxWidth = rect.width / zoom;
    const estimatedHeight = TOKEN_TTL_UNITS.length * 25 + 8;
    const spaceBelow = vpTop + vpHeight - boxBottom;
    const openUp = spaceBelow < estimatedHeight + 12 && boxTop - vpTop > estimatedHeight + 12;
    setUnitMenuPos({
      top: Math.round(openUp ? boxTop - 5 : boxBottom + 5),
      right: Math.round(Math.max(8, vpLeft + vpWidth - boxRight)),
      minWidth: Math.round(Math.max(66, Math.ceil(boxWidth))),
      openUp,
    });
  }, []);

  useEffect(() => {
    if (!unitMenuOpen) return;
    updateUnitMenuPos();
    const handlePointerDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (
        (unitBtnRef.current && target && unitBtnRef.current.contains(target)) ||
        (unitMenuRef.current && target && unitMenuRef.current.contains(target))
      ) {
        return;
      }
      setUnitMenuOpen(false);
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setUnitMenuOpen(false);
      }
    };
    const handleScroll = (e: Event) => {
      const target = e.target as Node | null;
      if (unitMenuRef.current && target && unitMenuRef.current.contains(target)) return;
      setUnitMenuOpen(false);
    };
    const handleResize = () => updateUnitMenuPos();
    const vv = window.visualViewport;
    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown, true);
    window.addEventListener('scroll', handleScroll, true);
    window.addEventListener('resize', handleResize);
    window.addEventListener('jeikcode:zoom_change', handleResize);
    vv?.addEventListener('resize', handleResize);
    vv?.addEventListener('scroll', handleResize);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown, true);
      window.removeEventListener('scroll', handleScroll, true);
      window.removeEventListener('resize', handleResize);
      window.removeEventListener('jeikcode:zoom_change', handleResize);
      vv?.removeEventListener('resize', handleResize);
      vv?.removeEventListener('scroll', handleResize);
    };
  }, [unitMenuOpen, updateUnitMenuPos]);

  const tokenTtlSecs = secDraft.webui_token_ttl_secs ?? DEFAULT_WEBUI_TOKEN_TTL_SECS;
  const tokenCacheEnabled = tokenTtlSecs > 0;
  const ttlUnitLabel = (unit: TokenTtlUnit) =>
    t(
      unit === 's'
        ? 'settings.netTokenTtlUnitS'
        : unit === 'm'
          ? 'settings.netTokenTtlUnitM'
          : unit === 'h'
            ? 'settings.netTokenTtlUnitH'
            : unit === 'd'
              ? 'settings.netTokenTtlUnitD'
              : unit === 'mo'
                ? 'settings.netTokenTtlUnitMo'
                : 'settings.netTokenTtlUnitY',
    );

  const handleSelectTtlUnit = (nextUnit: TokenTtlUnit) => {
    setTtlUnit(nextUnit);
    setUnitMenuOpen(false);
    const rawNum = ttlEditing ? Number(ttlDraftText.replace(/[^\d]/g, '')) : NaN;
    const effAmount =
      Number.isFinite(rawNum) && rawNum >= 1
        ? Math.min(9999, Math.round(rawNum))
        : tokenCacheEnabled
          ? ttlAmount
          : 7;
    setTtlAmount(effAmount);
    if (!ttlEditing) setTtlDraftText(String(effAmount));
    setSecDraft((prev) => ({
      ...prev,
      webui_token_ttl_secs: ttlPartsToSecs(effAmount, nextUnit),
    }));
    if (ttlEditing) {
      window.requestAnimationFrame(() => ttlInputRef.current?.focus());
    }
  };

  const ttlUnitTrigger = (
    <button
      ref={unitBtnRef}
      type="button"
      class={'ra-ttl-unit-btn' + (unitMenuOpen ? ' open' : '')}
      disabled={saving}
      aria-label={t('settings.netTokenTtlUnitAria')}
      aria-haspopup="listbox"
      aria-expanded={unitMenuOpen}
      onMouseDown={(e) => {
        if (ttlEditing) e.preventDefault();
      }}
      onClick={(e) => {
        e.stopPropagation();
        if (saving) return;
        setUnitMenuOpen((prev) => !prev);
      }}
    >
      <span>{ttlUnitLabel(ttlUnit)}</span>
      <ChevronDown size={10} strokeWidth={2.2} class="ra-ttl-unit-chevron" aria-hidden="true" />
    </button>
  );

  return (
    <div class="system-settings-pane ds-settings-pane cc-settings-pane">
      <SettingsPaneHeader
        title={t('settings.tabNetwork')}
        loading={loading}
        saving={saving}
        savedSuccess={savedSuccess}
        saveError={saveError}
        dirty={dirty}
        isAtDefaults={isAtDefaults}
        onResetDefaults={handleResetDefaults}
        onSave={handleSave}
      />

      <div class="cc-section-head">
        <span class="cc-section-title">{t('settings.netSectionProxy')}</span>
      </div>
      <div class="ds-settings-list">
        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.netProxyModeTitle')}</span>
            <span class="ds-setting-desc">{t('settings.netProxyModeDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <div class="ds-seg-group" role="radiogroup" aria-label={t('settings.netProxyModeTitle')}>
              {(
                [
                  ['follow_system', 'settings.netProxyFollowSystem'],
                  ['default_proxy', 'settings.netProxyCustom'],
                  ['no_proxy', 'settings.netProxyDirect'],
                ] as const
              ).map(([mode, labelKey]) => {
                const active = netDraft.proxy.mode === mode;
                return (
                  <label key={mode} class={'ds-seg-item' + (active ? ' active' : '')}>
                    <input
                      type="radio"
                      class="ds-sr-only"
                      name="network_proxy_mode"
                      value={mode}
                      checked={active}
                      onChange={() =>
                        setNetDraft((prev) => ({
                          ...prev,
                          proxy: { ...prev.proxy, mode: mode as ProxyMode },
                        }))
                      }
                    />
                    <span>{t(labelKey)}</span>
                  </label>
                );
              })}
            </div>
          </div>
        </div>

        {netDraft.proxy.mode === 'default_proxy' && (
          <div class="cfg-proxy-grid">
            {(
              [
                ['http', 'HTTP Proxy', 'http://127.0.0.1:7890'],
                ['https', 'HTTPS Proxy', 'http://127.0.0.1:7890'],
                ['all', 'ALL Proxy', 'socks5://127.0.0.1:7891'],
                ['no_proxy', 'NO_PROXY', 'localhost,127.0.0.1,.internal'],
              ] as const
            ).map(([field, label, placeholder]) => (
              <label key={field} class="cfg-grid-field">
                <span class="cfg-grid-label">{label}</span>
                <input
                  type="text"
                  class="cfg-text-input"
                  placeholder={placeholder}
                  value={netDraft.proxy[field]}
                  onInput={(e) => {
                    const val = (e.target as HTMLInputElement).value;
                    setNetDraft((prev) => ({
                      ...prev,
                      proxy: { ...prev.proxy, [field]: val },
                    }));
                  }}
                />
              </label>
            ))}
          </div>
        )}
      </div>

      <div class="cc-section-head">
        <span class="cc-section-title">{t('settings.netTokenTtlSection')}</span>
      </div>
      <div class="ds-settings-list">
        <div class="ds-setting-row">
          <div class="ds-setting-info">
            <span class="ds-setting-title">{t('settings.netTokenTtlTitle')}</span>
            <span class="ds-setting-desc">{t('settings.netTokenTtlDesc')}</span>
          </div>
          <div class="ds-setting-control">
            <div class="ds-seg-group" role="radiogroup" aria-label={t('settings.netTokenTtlTitle')}>
              <label class={'ds-seg-item' + (!tokenCacheEnabled ? ' active' : '')}>
                <input
                  type="radio"
                  class="ds-sr-only"
                  name="webui_token_ttl_mode"
                  disabled={saving}
                  checked={!tokenCacheEnabled}
                  onChange={() => {
                    setTtlEditing(false);
                    setUnitMenuOpen(false);
                    setSecDraft((prev) => ({ ...prev, webui_token_ttl_secs: 0 }));
                  }}
                />
                <span>{t('settings.netTokenTtlNoCache')}</span>
              </label>

              {tokenCacheEnabled && ttlEditing ? (
                <span ref={ttlPillRef} class="ds-seg-item active cc-seg-custom-editing ra-ttl-editing">
                  <input
                    ref={ttlInputRef}
                    type="text"
                    inputMode="numeric"
                    class="cc-seg-inline-input ra-ttl-inline-input"
                    style={{ width: `${Math.max(1.2, ttlDraftText.length + 0.4)}ch` }}
                    disabled={saving}
                    aria-label={t('settings.netTokenTtlAmountAria')}
                    value={ttlDraftText}
                    onInput={(e) =>
                      setTtlDraftText((e.target as HTMLInputElement).value.replace(/[^\d]/g, '').slice(0, 4))
                    }
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        setUnitMenuOpen(false);
                        commitTtlDraft();
                      } else if (e.key === 'Escape') {
                        e.preventDefault();
                        e.stopPropagation();
                        if (unitMenuOpen) {
                          setUnitMenuOpen(false);
                          return;
                        }
                        setTtlDraftText(String(ttlAmount));
                        setTtlEditing(false);
                      }
                    }}
                    onBlur={commitTtlDraft}
                  />
                  {ttlUnitTrigger}
                </span>
              ) : (
                <span
                  ref={ttlPillRef}
                  class={
                    'ds-seg-item cc-seg-custom-btn ra-ttl-pill' +
                    (tokenCacheEnabled ? ' active is-custom-value' : '')
                  }
                >
                  <button
                    type="button"
                    class="cc-seg-custom-btn ra-ttl-num-btn"
                    disabled={saving}
                    onClick={() => {
                      setUnitMenuOpen(false);
                      const nextAmount = tokenCacheEnabled ? ttlAmount : 7;
                      const nextUnit = tokenCacheEnabled ? ttlUnit : 'd';
                      setTtlAmount(nextAmount);
                      setTtlUnit(nextUnit);
                      setTtlDraftText(String(nextAmount));
                      setSecDraft((prev) => ({
                        ...prev,
                        webui_token_ttl_secs: ttlPartsToSecs(nextAmount, nextUnit),
                      }));
                      setTtlEditing(true);
                    }}
                    title={t('settings.netTokenTtlCustomTitle')}
                  >
                    <span class="cc-seg-custom-label">{ttlAmount}</span>
                  </button>
                  {ttlUnitTrigger}
                </span>
              )}
            </div>
          </div>
        </div>
      </div>

      {unitMenuOpen &&
        unitMenuPos &&
        typeof document !== 'undefined' &&
        createPortal(
          <div
            ref={unitMenuRef}
            class={'ra-ttl-unit-menu' + (unitMenuPos.openUp ? ' is-up' : '')}
            role="listbox"
            aria-label={t('settings.netTokenTtlUnitAria')}
            style={{
              top: `${unitMenuPos.top}px`,
              right: `${unitMenuPos.right}px`,
              minWidth: `${unitMenuPos.minWidth}px`,
            }}
          >
            {TOKEN_TTL_UNITS.map((u) => {
              const selected = u.unit === ttlUnit;
              return (
                <button
                  key={u.unit}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  class={'ra-ttl-unit-option' + (selected ? ' selected' : '')}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => handleSelectTtlUnit(u.unit)}
                >
                  <span>{ttlUnitLabel(u.unit)}</span>
                  {selected && <Check size={11} strokeWidth={2.5} aria-hidden="true" />}
                </button>
              );
            })}
          </div>,
          document.body,
        )}

      <div class="cc-section-head">
        <span class="cc-section-title">{t('settings.netSecTitle')}</span>
      </div>
      <div class="ds-settings-list">
        {(['web_fetch', 'upstream_models'] as const).map((scenario) => {
          const policy = secDraft[scenario];
          const titleKey =
            scenario === 'web_fetch'
              ? 'settings.netSecWebFetchTitle'
              : 'settings.netSecUpstreamTitle';
          const descKey =
            scenario === 'web_fetch'
              ? 'settings.netSecWebFetchDesc'
              : 'settings.netSecUpstreamDesc';
          return (
            <div key={scenario} class="ds-setting-row cfg-stacked-row">
              <div class="cfg-row-head">
                <div class="ds-setting-info">
                  <span class="ds-setting-title">{t(titleKey)}</span>
                  <span class="ds-setting-desc">{t(descKey)}</span>
                </div>
                <div class="ds-setting-control">
                  <div class="ds-seg-group" role="radiogroup" aria-label={t(titleKey)}>
                    {(['local', 'intranet_https', 'strict', 'custom'] as const).map((mode) => (
                      <label key={mode} class={'ds-seg-item' + (policy.mode === mode ? ' active' : '')}>
                        <input
                          type="radio"
                          disabled={saving}
                          class="ds-sr-only"
                          name={`netsec_${scenario}`}
                          value={mode}
                          checked={policy.mode === mode}
                          onChange={() => applySecurityMode(scenario, mode)}
                        />
                        <span>
                          {t(
                            mode === 'local'
                              ? 'settings.netSecModeLocal'
                              : mode === 'intranet_https'
                                ? 'settings.netSecModeIntranetHttps'
                                : mode === 'strict'
                                  ? 'settings.netSecModeStrict'
                                  : 'settings.netSecModeCustom',
                          )}
                        </span>
                      </label>
                    ))}
                  </div>
                </div>
              </div>

              {policy.mode === 'custom' && (
                <div class="ds-netsec-custom-body">
                  <div class="ds-netsec-checks">
                    {(
                      [
                        ['allow_loopback', 'settings.netSecAllowLoopback'],
                        ['allow_private', 'settings.netSecAllowPrivate'],
                        ['allow_cgnat', 'settings.netSecAllowCgnat'],
                        ['allow_link_local', 'settings.netSecAllowLinkLocal'],
                        ['allow_whitelist', 'settings.netSecAllowWhitelist'],
                        ['require_intranet_https', 'settings.netSecRequireIntranetHttps'],
                        ['require_public_https', 'settings.netSecRequirePublicHttps'],
                      ] as const
                    ).map(([flag, flagLabelKey]) => (
                      <label key={flag} class="ds-netsec-check">
                        <input
                          type="checkbox"
                          disabled={saving}
                          checked={policy[flag]}
                          onChange={(e) =>
                            toggleSecurityFlag(
                              scenario,
                              flag,
                              (e.target as HTMLInputElement).checked,
                            )
                          }
                        />
                        <span>{t(flagLabelKey)}</span>
                      </label>
                    ))}
                  </div>

                  {policy.allow_whitelist && (
                    <div class="ds-netsec-whitelist-box">
                      {policy.whitelist.length > 0 && (
                        <div class="cfg-chips-wrap">
                          {policy.whitelist.map((entry) => (
                            <span key={entry} class="cfg-chip">
                              <span>{entry}</span>
                              <button
                                type="button"
                                class="cfg-chip-remove"
                                disabled={saving}
                                aria-label={entry}
                                onClick={() => removeWhitelistEntry(scenario, entry)}
                              >
                                <X size={11} strokeWidth={2.1} aria-hidden="true" />
                              </button>
                            </span>
                          ))}
                        </div>
                      )}
                      <div class="cfg-chip-input-row">
                        <input
                          ref={(el) => {
                            whitelistInputRefs.current[scenario] = el;
                          }}
                          type="text"
                          class="cfg-text-input cfg-chip-input"
                          disabled={saving}
                          aria-label={t('settings.netSecAllowWhitelist')}
                          placeholder={t('settings.netSecWhitelistPlaceholder')}
                          value={whitelistInputs[scenario]}
                          onInput={(e) => {
                            const val = (e.target as HTMLInputElement).value;
                            setWhitelistInputs((prev) => ({ ...prev, [scenario]: val }));
                            if (whitelistErrors[scenario]) {
                              setWhitelistErrors((prev) => ({ ...prev, [scenario]: null }));
                            }
                          }}
                          onKeyDown={(e) => {
                            if (e.key === 'Enter') {
                              e.preventDefault();
                              commitWhitelistEntry(scenario);
                            }
                          }}
                        />
                        <button
                          type="button"
                          class="btn btn-ghost cfg-chip-add-btn"
                          disabled={saving}
                          onClick={() => commitWhitelistEntry(scenario)}
                        >
                          {t('settings.cfgAdd')}
                        </button>
                      </div>
                      {whitelistErrors[scenario] && (
                        <span class="ds-netsec-whitelist-error">{whitelistErrors[scenario]}</span>
                      )}
                    </div>
                  )}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
