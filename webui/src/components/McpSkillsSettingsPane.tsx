import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { onGlobalEvent } from '../lib/globalEvents';
import {
  deleteSkillFile,
  getMcpConfig,
  getMcpStamp,
  getMcpStatus,
  saveMcpConfig,
  getSkillsConfig,
  getSkillsStamp,
  saveSkillsConfig,
  saveSkillMarkdown,
  importSkillPackage,
  openFileWithOs,
  pickDirectoryWithFallback,
  postLiveMcpTrust,
  postMcpReload,
  revealInFileExplorer,
  revealInFileExplorerWithFallback,
  type McpConfigResponse,
  type McpServerConfigEntry,
  type ProjectInfo,
  type SettingsConfigScope,
  type SkillFileInfo,
  type SkillsConfigResponse,
} from '../api';
import { stripJsonComments } from '../lib/codeHighlight';
import { isLoopbackHost, stripExtendedPathPrefix, toWorkspaceDisplayPath } from '../lib/displayPath';
import {
  effectiveProjectDisabled,
  hasConnectingMcpServer,
  isSkillDisabledId,
  normalizeCapabilityDir,
  toMcpStatusMap,
  toggleSkillDisabledList,
} from '../lib/capabilityState';
import {
  diffDeletedNames,
  runCapabilityBatchStreaming,
  sortCapabilities,
} from '../lib/capabilityBatch';
import { createActiveStampWatcher } from '../lib/promptsSync';
import {
  loadSettingsUiState,
  patchSettingsUiState,
  settingsScopeKey,
} from '../lib/settingsUiState';
import { useT } from '../settings';
import { CwdPicker } from './CwdPicker';
import { ConfirmDialog } from './ConfirmDialog';
import { PromptCodeEditor } from './PromptCodeEditor';
import { Select } from './Select';
import { WorkspaceSelector } from './WorkspaceSelector';
import { showToast } from './Toast';

type SubKind = 'mcp' | 'skills';
type EditMode = 'visual' | 'json';

/** 计算紧凑数值输入框文案的视觉等宽字符数（宽字符按 1.75ch 估算），用于不支持 field-sizing 时的宽度兜底。 */
function measureCompactInputCh(text: string): number {
  let units = 0;
  for (const ch of text) {
    units += ch.charCodeAt(0) > 0x7f ? 1.75 : 1;
  }
  return Math.ceil(units * 10) / 10;
}

function RefreshGlyph({ spinning = false }: { spinning?: boolean }) {
  return (
    <svg class={spinning ? 'spinning' : ''} width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M21 12a9 9 0 1 1-2.64-6.36" />
      <polyline points="21 3 21 9 15 9" />
    </svg>
  );
}

function PlusGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
      <path d="M8 3v10M3 8h10" />
    </svg>
  );
}

function TrashGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M2.5 4.5h11M6 4.5V2.8h4v1.7M4.2 4.5v8.2c0 .7.5 1.3 1.2 1.3h5.2c.7 0 1.2-.6 1.2-1.3V4.5" />
    </svg>
  );
}

function EditGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" aria-hidden="true">
      <path d="M10.8 2.6l2.6 2.6-7.3 7.3-3 .7.7-3z" />
    </svg>
  );
}

function FolderGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
    </svg>
  );
}

function ChevronGlyph({ open }: { open: boolean }) {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d={open ? 'M4 6l4 4 4-4' : 'M6 4l4 4-4 4'} />
    </svg>
  );
}

function VisualModeGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="3" width="7" height="7" rx="1" />
      <rect x="14" y="3" width="7" height="7" rx="1" />
      <rect x="3" y="14" width="7" height="7" rx="1" />
      <rect x="14" y="14" width="7" height="7" rx="1" />
    </svg>
  );
}

function CodeModeGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <polyline points="16 18 22 12 16 6" />
      <polyline points="8 6 2 12 8 18" />
    </svg>
  );
}

const KNOWN_MCP_KEYS = new Set([
  'command',
  'args',
  'env',
  'url',
  'headers',
  'auth',
  'disabled',
  'trust',
  'autoApprove',
  'auto_approve',
  'maxConcurrentCalls',
  'max_concurrent_calls',
  'scope',
  'timeout_ms',
  'description',
  'addedAt',
  'added_at',
]);

function serializeServersToJson(
  servers: McpServerConfigEntry[],
  defaultScope: 'global' | 'project' = 'project',
): string {
  const mcpServers: Record<string, Record<string, any>> = {};
  for (const s of servers) {
    const key = s.name.trim() || 'unnamed';
    const obj: Record<string, any> = {};
    if (s.extra && typeof s.extra === 'object') {
      for (const [ek, ev] of Object.entries(s.extra)) {
        if (!KNOWN_MCP_KEYS.has(ek)) obj[ek] = ev;
      }
    }
    if (s.transport === 'http') {
      obj.url = s.url || '';
      if (s.headers && Object.keys(s.headers).length > 0) obj.headers = s.headers;
      if (s.auth !== undefined && s.auth !== null) obj.auth = s.auth;
    } else {
      obj.command = s.command || '';
      if (s.args && s.args.length > 0) obj.args = s.args;
      if (s.env && Object.keys(s.env).length > 0) obj.env = s.env;
    }
    if (s.scope && s.scope !== defaultScope) obj.scope = s.scope;
    if (typeof s.maxConcurrentCalls === 'number' && s.maxConcurrentCalls > 0) {
      obj.maxConcurrentCalls = s.maxConcurrentCalls;
    }
    if (typeof s.timeout_ms === 'number' && s.timeout_ms > 0) obj.timeout_ms = s.timeout_ms;
    if (s.description && s.description.trim()) obj.description = s.description.trim();
    if (typeof s.addedAt === 'number' && Number.isFinite(s.addedAt) && s.addedAt > 0) {
      obj.addedAt = s.addedAt;
    }
    if (s.trust) obj.trust = true;
    if (s.autoApprove && s.autoApprove.length > 0) obj.autoApprove = s.autoApprove;
    if (s.disabled) obj.disabled = true;
    mcpServers[key] = obj;
  }
  return JSON.stringify({ mcpServers }, null, 2) + '\n';
}

function parseJsoncToServers(
  raw: string,
  defaultScope: 'global' | 'project' = 'project',
): { servers: McpServerConfigEntry[]; error?: string } {
  try {
    const cleanRaw = (raw || '{}').replace(/^\uFEFF/, '');
    const parsed = JSON.parse(stripJsonComments(cleanRaw));
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { servers: [], error: 'JSON root must be an object' };
    }
    for (const key of ['mcpServers', 'servers']) {
      if (key in parsed && (!parsed[key] || typeof parsed[key] !== 'object' || Array.isArray(parsed[key]))) {
        return { servers: [], error: `"${key}" must be an object` };
      }
    }
    const map = { ...(parsed.servers ?? {}), ...(parsed.mcpServers ?? {}) };
    const servers: McpServerConfigEntry[] = [];
    for (const [name, entry] of Object.entries<any>(map)) {
      if (!entry || typeof entry !== 'object') continue;
      // 与 Rust `entry_value_to_dto` 对齐：只要定义了 command（包括空串），仍判定为 stdio。
      const hasCommand = typeof entry.command === 'string';
      const isHttp = Boolean(entry.url && !hasCommand);
      const extra: Record<string, unknown> = {};
      for (const [ek, ev] of Object.entries(entry)) {
        if (!KNOWN_MCP_KEYS.has(ek)) extra[ek] = ev;
      }
      const maxCalls = entry.maxConcurrentCalls ?? entry.max_concurrent_calls;
      const autoApprove = entry.autoApprove ?? entry.auto_approve;
      const rawAddedAt = entry.addedAt ?? entry.added_at;
      const addedAt =
        typeof rawAddedAt === 'number' && Number.isFinite(rawAddedAt) && rawAddedAt > 0
          ? rawAddedAt
          : undefined;
      servers.push({
        name,
        transport: isHttp ? 'http' : 'stdio',
        command: entry.command ? String(entry.command) : '',
        args: Array.isArray(entry.args) ? entry.args.map(String) : [],
        env: entry.env && typeof entry.env === 'object' ? { ...entry.env } : {},
        url: entry.url ? String(entry.url) : '',
        headers: entry.headers && typeof entry.headers === 'object' ? { ...entry.headers } : {},
        ...(entry.auth !== undefined ? { auth: entry.auth } : {}),
        disabled: Boolean(entry.disabled),
        trust: Boolean(entry.trust),
        autoApprove: Array.isArray(autoApprove) ? autoApprove.map(String) : [],
        maxConcurrentCalls: typeof maxCalls === 'number' ? maxCalls : undefined,
        scope:
          entry.scope === 'global' || entry.scope === 'session' || entry.scope === 'project'
            ? entry.scope
            : defaultScope,
        timeout_ms: typeof entry.timeout_ms === 'number' ? entry.timeout_ms : undefined,
        description: typeof entry.description === 'string' ? entry.description : '',
        ...(addedAt !== undefined ? { addedAt } : {}),
        ...(Object.keys(extra).length > 0 ? { extra } : {}),
      });
    }
    return { servers };
  } catch (err: any) {
    return { servers: [], error: err?.message || 'Invalid JSON' };
  }
}

function KeyValueEditor({
  title,
  entries,
  onChange,
  addLabel,
  keyPlaceholder,
  valuePlaceholder,
}: {
  title: string;
  entries: Record<string, string>;
  onChange: (next: Record<string, string>) => void;
  addLabel: string;
  keyPlaceholder: string;
  valuePlaceholder: string;
}) {
  const pairs = Object.entries(entries);
  return (
    <div class="mcp-kv-box">
      <div class="mcp-kv-head">
        <span>{title}</span>
        <button
          type="button"
          class="prompt-icon-btn"
          title={addLabel}
          aria-label={addLabel}
          onClick={() => {
            let idx = 1;
            let key = 'KEY';
            while (key in entries) {
              idx++;
              key = `KEY_${idx}`;
            }
            onChange({ ...entries, [key]: '' });
          }}
        >
          <PlusGlyph />
        </button>
      </div>
      {pairs.map(([k, v], i) => (
        <div key={i} class="mcp-kv-row">
          <input
            type="text"
            class="mcp-field-input is-mono"
            spellcheck={false}
            value={k}
            placeholder={keyPlaceholder}
            onInput={(e) => {
              const newKey = (e.target as HTMLInputElement).value;
              const next: Record<string, string> = {};
              pairs.forEach(([pk, pv], pi) => {
                next[pi === i ? newKey : pk] = pv;
              });
              onChange(next);
            }}
          />
          <input
            type="text"
            class="mcp-field-input is-mono"
            spellcheck={false}
            value={v}
            placeholder={valuePlaceholder}
            onInput={(e) => {
              const newVal = (e.target as HTMLInputElement).value;
              onChange({ ...entries, [k]: newVal });
            }}
          />
          <button
            type="button"
            class="prompt-icon-btn is-danger"
            onClick={() => {
              const next = { ...entries };
              delete next[k];
              onChange(next);
            }}
          >
            <TrashGlyph />
          </button>
        </div>
      ))}
    </div>
  );
}

export interface McpSkillsSettingsPaneProps {
  projects: ProjectInfo[];
  currentCwd: string;
  onRegisterDirtyCheck?: (fn: () => boolean) => void;
}

export function McpSkillsSettingsPane({
  projects,
  currentCwd,
  onRegisterDirtyCheck,
}: McpSkillsSettingsPaneProps) {
  const t = useT();
  const initialUi = useMemo(() => loadSettingsUiState().mcpSkills || {}, []);
  const [subKind, setSubKind] = useState<SubKind>(() =>
    initialUi.subKind === 'skills' ? 'skills' : 'mcp',
  );
  const [scope, setScope] = useState<SettingsConfigScope>(() =>
    initialUi.scope === 'workspace' ? 'workspace' : 'global',
  );
  const defaultWorkspace = useMemo(
    () => stripExtendedPathPrefix(currentCwd?.trim() || projects[0]?.working_dir || ''),
    [currentCwd, projects],
  );
  const [selectedCwd, setSelectedCwd] = useState<string>(
    () => stripExtendedPathPrefix(currentCwd?.trim() || initialUi.selectedCwd || defaultWorkspace),
  );
  const prevCurrentCwdRef = useRef(stripExtendedPathPrefix((currentCwd || '').trim()));

  // MCP 状态
  const [mcpMode, setMcpMode] = useState<EditMode>(() =>
    initialUi.mcpMode === 'json' ? 'json' : 'visual',
  );
  const [mcpData, setMcpData] = useState<McpConfigResponse | null>(null);
  const [mcpServers, setMcpServers] = useState<McpServerConfigEntry[]>([]);
  const [mcpRawJson, setMcpRawJson] = useState<string>('{\n  "mcpServers": {}\n}\n');
  const [expandedMcp, setExpandedMcp] = useState<Set<string>>(() => {
    const sk = settingsScopeKey(
      initialUi.scope === 'workspace' ? 'workspace' : 'global',
      initialUi.selectedCwd || defaultWorkspace,
    );
    return new Set(initialUi.expandedMcpByScope?.[sk] || []);
  });
  const [mcpDirty, setMcpDirty] = useState(false);

  // Skills 状态
  const [skillsMode, setSkillsMode] = useState<EditMode>(() =>
    initialUi.skillsMode === 'json' ? 'json' : 'visual',
  );
  const [skillsData, setSkillsData] = useState<SkillsConfigResponse | null>(null);
  const [skillsDisabled, setSkillsDisabled] = useState<string[]>([]);
  const [skillsEnabled, setSkillsEnabled] = useState<string[]>([]);
  const [pendingDeletedSkillIds, setPendingDeletedSkillIds] = useState<Set<string>>(new Set());
  const [skillsRawJson, setSkillsRawJson] = useState<string>('{\n  "disabled": []\n}\n');
  const [skillsDirty, setSkillsDirty] = useState(false);
  const [editingSkill, setEditingSkill] = useState<{
    create: boolean;
    id?: string;
    name: string;
    content: string;
  } | null>(null);

  const [loading, setLoading] = useState(true);
  const [hasLoaded, setHasLoaded] = useState(false);
  const [saving, setSaving] = useState(false);
  const [reloading, setReloading] = useState(false);
  const [resettingDefaults, setResettingDefaults] = useState(false);
  const [trusting, setTrusting] = useState(false);
  const [undoSnapshot, setUndoSnapshot] = useState<{
    subKind: SubKind;
    mcpServers?: McpServerConfigEntry[];
    mcpRawJson?: string;
    mcpDirty?: boolean;
    skillsDisabled?: string[];
    skillsEnabled?: string[];
    skillsRawJson?: string;
    skillsDirty?: boolean;
  } | null>(null);
  const [pendingSaveDelete, setPendingSaveDelete] = useState<{
    kind: 'mcp' | 'skill';
    names: string[];
  } | null>(null);
  const [mcpSearch, setMcpSearch] = useState('');
  const [skillsSearch, setSkillsSearch] = useState('');
  const [pickingSkillDir, setPickingSkillDir] = useState(false);
  const [skillWebPickerOpen, setSkillWebPickerOpen] = useState(false);
  const [diskConflict, setDiskConflict] = useState(false);
  const [pendingSwitchAction, setPendingSwitchAction] = useState<(() => void) | null>(null);
  const skillPickPendingRef = useRef(false);
  const loadSeqRef = useRef(0);
  const mcpPollAttemptsRef = useRef(0);
  const baselineStampRef = useRef('');
  const pendingDiskStampRef = useRef('');
  const savingRef = useRef(false);
  const dirtyRef = useRef(false);
  const ctrlSaveActionRef = useRef<(target: EventTarget | null) => void>(() => {});

  const editingSkillDirty = useMemo(() => {
    if (!editingSkill) return false;
    if (editingSkill.create) {
      return editingSkill.content.trim().length > 0 || editingSkill.name.trim().length > 0;
    }
    const orig = (skillsData?.skills || []).find((s) => s.id === editingSkill.id);
    return Boolean(orig && editingSkill.content !== orig.content);
  }, [editingSkill, skillsData]);

  const isDirty = subKind === 'mcp' ? mcpDirty : skillsDirty || editingSkillDirty;

  useEffect(() => {
    dirtyRef.current = isDirty;
  }, [isDirty]);

  useEffect(() => {
    onRegisterDirtyCheck?.(() => dirtyRef.current);
  }, [onRegisterDirtyCheck]);

  const confirmSwitch = (action: () => void) => {
    if (!dirtyRef.current) {
      action();
      return;
    }
    setPendingSwitchAction(() => action);
  };

  useEffect(() => {
    const nextCurrent = (currentCwd || '').trim();
    if (nextCurrent && nextCurrent !== prevCurrentCwdRef.current) {
      prevCurrentCwdRef.current = nextCurrent;
      setSelectedCwd(nextCurrent);
    } else if (!selectedCwd && defaultWorkspace) {
      setSelectedCwd(defaultWorkspace);
    }
  }, [currentCwd, defaultWorkspace, selectedCwd]);

  useEffect(() => {
    patchSettingsUiState({
      mcpSkills: {
        subKind,
        scope,
        ...(selectedCwd ? { selectedCwd } : {}),
        mcpMode,
        skillsMode,
      },
    });
  }, [subKind, scope, selectedCwd, mcpMode, skillsMode]);

  const persistExpandedMcp = (next: Set<string>, s = scope, cwd = selectedCwd) => {
    const sk = settingsScopeKey(s, s === 'workspace' ? cwd : undefined);
    patchSettingsUiState({
      mcpSkills: {
        expandedMcpByScope: { [sk]: Array.from(next) },
      },
    });
  };

  const loadData = async () => {
    const reqSeq = ++loadSeqRef.current;
    baselineStampRef.current = '';
    pendingDiskStampRef.current = '';
    setLoading(true);
    setEditingSkill(null);
    setUndoSnapshot(null);
    setPendingDeletedSkillIds(new Set());
    setPendingSaveDelete(null);
    // 切换作用域/工作区时清空旧路径，避免短暂出现新工作区名称配旧文件路径的错位
    if (subKind === 'mcp') {
      mcpPollAttemptsRef.current = 0;
      setMcpData(null);
      setMcpServers([]);
    } else {
      setSkillsData(null);
    }
    try {
      const wd = scope === 'workspace' ? selectedCwd : undefined;
      if (subKind === 'mcp') {
        const res = await getMcpConfig(scope, wd);
        if (reqSeq !== loadSeqRef.current) return;
        baselineStampRef.current = res.stamp || '';
        setMcpData(res);
        setMcpServers(res.servers || []);
        setMcpRawJson(res.raw_json || serializeServersToJson(res.servers || [], scope === 'global' ? 'global' : 'project'));
        setMcpDirty(false);
        const sk = settingsScopeKey(scope, wd);
        const savedMap = loadSettingsUiState().mcpSkills?.expandedMcpByScope;
        if (savedMap && Object.prototype.hasOwnProperty.call(savedMap, sk)) {
          setExpandedMcp(new Set(savedMap[sk] || []));
        } else {
          setExpandedMcp(
            res.servers?.length ? new Set([res.servers[0]!.name]) : new Set(),
          );
        }
      } else {
        const res = await getSkillsConfig(scope, wd);
        if (reqSeq !== loadSeqRef.current) return;
        baselineStampRef.current = res.stamp || '';
        setSkillsData(res);
        setSkillsDisabled(res.disabled || []);
        setSkillsEnabled(res.enabled || []);
        setSkillsRawJson(
          res.raw_json ||
            JSON.stringify(
              {
                disabled: res.disabled || [],
                ...(res.enabled?.length ? { enabled: res.enabled } : {}),
              },
              null,
              2,
            ) + '\n',
        );
        setSkillsDirty(false);
      }
      setDiskConflict(false);
      setHasLoaded(true);
    } catch (err: any) {
      if (reqSeq !== loadSeqRef.current) return;
      showToast(err?.message || t('common.loadError'), 'error');
    } finally {
      if (reqSeq === loadSeqRef.current) {
        setLoading(false);
      }
    }
  };

  useEffect(() => {
    void loadData();
  }, [subKind, scope, selectedCwd]);

  useEffect(() => {
    const wd = scope === 'workspace' ? selectedCwd : undefined;
    const watcher = createActiveStampWatcher({
      isVisible: () => typeof document === 'undefined' || document.visibilityState === 'visible',
      getBaselineStamp: () => baselineStampRef.current,
      fetchStamp: () =>
        (subKind === 'mcp' ? getMcpStamp(scope, wd) : getSkillsStamp(scope, wd)).then((r) => r.stamp),
      matchesEvent: (ev) => {
        if (ev.type === 'config_reloaded') return true;
        if (ev.type !== 'capabilities_changed') return false;
        if (scope === 'global') {
          return !ev.working_dir || !ev.working_dir.trim();
        }
        if (ev.working_dir && selectedCwd) {
          return normalizeCapabilityDir(ev.working_dir) === normalizeCapabilityDir(selectedCwd);
        }
        return true;
      },
      onDiskStampChanged: (nextStamp) => {
        if (savingRef.current) return;
        if (!dirtyRef.current) {
          void loadData();
        } else {
          pendingDiskStampRef.current = nextStamp;
          setDiskConflict(true);
        }
      },
      subscribeGlobalEvent: (cb) => onGlobalEvent(cb as any),
    });
    return () => watcher.stop();
  }, [subKind, scope, selectedCwd]);

  const needsMcpStatusPoll =
    subKind === 'mcp' && hasConnectingMcpServer(mcpData?.servers || [], mcpData?.statuses);

  // 若存在处于 connecting 的已启用 MCP（如首次冷启动探测或全局同步），
  // 定时拉取轻量的 `/mcp/status` 并只局部更新指示灯，不覆盖尚未保存的表单或 JSON 编辑态。
  useEffect(() => {
    if (!needsMcpStatusPoll) return;
    if (mcpPollAttemptsRef.current >= 20) return;
    const expectedSeq = loadSeqRef.current;
    const expectedScope = scope;
    const expectedWd = scope === 'workspace' ? selectedCwd : undefined;
    let cancelled = false;
    const timer = window.setTimeout(async () => {
      if (cancelled || expectedSeq !== loadSeqRef.current) return;
      mcpPollAttemptsRef.current += 1;
      try {
        const info = await getMcpStatus(expectedWd, expectedScope);
        if (cancelled || expectedSeq !== loadSeqRef.current) return;
        const nextStatuses = toMcpStatusMap(info);
        setMcpData((prev) => {
          if (!prev || prev.scope !== expectedScope) return prev;
          if (expectedScope === 'workspace' && prev.working_dir && expectedWd) {
            if (normalizeCapabilityDir(prev.working_dir) !== normalizeCapabilityDir(expectedWd)) {
              return prev;
            }
          }
          return { ...prev, statuses: nextStatuses };
        });
      } catch {
        // 瞬时失败交由后续周期继续重试，直至达到轮询上限
      }
    }, 1500);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [needsMcpStatusPoll, mcpData?.statuses, scope, selectedCwd]);

  const switchMcpMode = (next: EditMode) => {
    if (next === mcpMode) return;
    if (next === 'visual') {
      const parsed = parseJsoncToServers(mcpRawJson, scope === 'global' ? 'global' : 'project');
      if (parsed.error) {
        showToast(parsed.error, 'error');
        return;
      }
      setMcpServers(parsed.servers);
    }
    setMcpMode(next);
  };

  const updateMcpServers = (updater: (prev: McpServerConfigEntry[]) => McpServerConfigEntry[]) => {
    setMcpServers((prev) => {
      const next = updater(prev);
      setMcpRawJson(serializeServersToJson(next, scope === 'global' ? 'global' : 'project'));
      setMcpDirty(true);
      return next;
    });
  };

  const handleAddMcpServer = () => {
    let n = 1;
    let name = `mcp-server-${n}`;
    while (mcpServers.some((s) => s.name === name)) {
      n++;
      name = `mcp-server-${n}`;
    }
    const created: McpServerConfigEntry = {
      name,
      transport: 'stdio',
      command: 'npx',
      args: ['-y', '@modelcontextprotocol/server-everything'],
      env: {},
      scope: scope === 'global' ? 'global' : 'project',
      maxConcurrentCalls: 8,
    };
    updateMcpServers((prev) => [...prev, created]);
    setExpandedMcp((prev) => {
      const next = new Set([...prev, name]);
      persistExpandedMcp(next);
      return next;
    });
    if (mcpMode === 'json') setMcpMode('visual');
  };

  const switchSkillsMode = (next: EditMode) => {
    if (next === skillsMode) return;
    if (next === 'visual') {
      try {
        const parsed = JSON.parse(stripJsonComments(skillsRawJson || '{}'));
        if (!Array.isArray(parsed.disabled)) {
          showToast(t('settings.skillsDisabledArrayInvalid'), 'error');
          return;
        }
        setSkillsDisabled(parsed.disabled.map(String));
        setSkillsEnabled(Array.isArray(parsed.enabled) ? parsed.enabled.map(String) : []);
      } catch (err: any) {
        showToast(err?.message || t('settings.invalidJson'), 'error');
        return;
      }
    }
    setSkillsMode(next);
  };

  const formatSkillsJson = (disabled: string[], enabled: string[]) =>
    JSON.stringify(
      { disabled, ...(enabled.length > 0 ? { enabled } : {}) },
      null,
      2,
    ) + '\n';

  const isSkillEffectiveDisabledHere = (sk: SkillFileInfo): boolean => {
    if (scope === 'workspace' && !skillsData?.project_scope_shared) {
      const projectOverride = isSkillDisabledId(skillsDisabled, sk.id)
        ? true
        : isSkillDisabledId(skillsEnabled, sk.id)
          ? false
          : null;
      return effectiveProjectDisabled({
        global_disabled: sk.global_disabled,
        project_disabled: projectOverride === true,
        project_override: projectOverride,
      });
    }
    return isSkillDisabledId(skillsDisabled, sk.id);
  };

  const toggleSkillDisabled = (skillId: string, sk?: SkillFileInfo) => {
    if (scope === 'workspace' && sk && !skillsData?.project_scope_shared) {
      const wasDisabled = isSkillEffectiveDisabledHere(sk);
      const nextDisabledSet = new Set(skillsDisabled);
      const nextEnabledSet = new Set(skillsEnabled);
      const removeWithAlias = (set: Set<string>, id: string) => {
        set.delete(id);
        if (id.startsWith('skills:')) set.delete(id.slice('skills:'.length));
        else if (!id.includes(':')) set.delete(`skills:${id}`);
      };
      if (wasDisabled) {
        removeWithAlias(nextDisabledSet, skillId);
        if (sk.global_disabled) nextEnabledSet.add(skillId);
        else removeWithAlias(nextEnabledSet, skillId);
      } else {
        nextDisabledSet.add(skillId);
        removeWithAlias(nextEnabledSet, skillId);
      }
      const nextDisabled = Array.from(nextDisabledSet).sort();
      const nextEnabled = Array.from(nextEnabledSet).sort();
      setSkillsDisabled(nextDisabled);
      setSkillsEnabled(nextEnabled);
      setSkillsRawJson(formatSkillsJson(nextDisabled, nextEnabled));
      setSkillsDirty(true);
      return;
    }
    const nextDisabled = toggleSkillDisabledList(skillsDisabled, skillId);
    const nextEnabled = skillsEnabled.filter((id) => !isSkillDisabledId(nextDisabled, id));
    setSkillsDisabled(nextDisabled);
    setSkillsEnabled(nextEnabled);
    setSkillsRawJson(formatSkillsJson(nextDisabled, nextEnabled));
    setSkillsDirty(true);
  };

  const handleNewSkill = () => {
    const existing = new Set((skillsData?.skills || []).map((s) => s.name.toLowerCase()));
    let n = 1;
    let folder = 'my-skill';
    while (existing.has(folder)) {
      n++;
      folder = `my-skill-${n}`;
    }
    if (skillsMode === 'json') setSkillsMode('visual');
    setEditingSkill({
      create: true,
      name: folder,
      content: `---\nname: ${folder}\ndescription: \n---\n\n# ${folder}\n`,
    });
  };

  const executeSave = async () => {
    if (saving) return;
    setSaving(true);
    savingRef.current = true;
    try {
      const wd = scope === 'workspace' ? selectedCwd : undefined;
      if (subKind === 'mcp') {
        const payload = mcpMode === 'json' ? { raw_json: mcpRawJson } : { servers: mcpServers };
        const res = await saveMcpConfig(scope, payload, wd);
        mcpPollAttemptsRef.current = 0;
        if (res.config) {
          baselineStampRef.current = res.config.stamp || '';
          setMcpData(res.config);
          setMcpServers(res.config.servers || []);
          setMcpRawJson(res.config.raw_json);
        }
        setMcpDirty(false);
      } else {
        const toDelete = Array.from(pendingDeletedSkillIds);
        let nextDisabled = skillsDisabled;
        let nextEnabled = skillsEnabled;
        const stillPending = new Set<string>();
        if (toDelete.length > 0) {
          const { succeeded, failed } = await runCapabilityBatchStreaming(
            toDelete,
            async (id) => {
              await deleteSkillFile({ scope, id, working_dir: wd });
            },
            () => {},
          );
          const deletedSet = new Set(succeeded);
          if (deletedSet.size > 0) {
            nextDisabled = nextDisabled.filter((id) => !deletedSet.has(id));
            nextEnabled = nextEnabled.filter((id) => !deletedSet.has(id));
            setSkillsDisabled(nextDisabled);
            setSkillsEnabled(nextEnabled);
            setSkillsRawJson(formatSkillsJson(nextDisabled, nextEnabled));
          }
          for (const f of failed) stillPending.add(f.item);
          setPendingDeletedSkillIds(stillPending);
          if (failed.length > 0) {
            showToast(t('cap.batchDeleteFailed', { count: failed.length }), 'error');
          }
        }
        const payload =
          skillsMode === 'json'
            ? { raw_json: skillsRawJson }
            : { disabled: nextDisabled, enabled: nextEnabled };
        const res = await saveSkillsConfig(scope, payload, wd);
        if (res.config) {
          baselineStampRef.current = res.config.stamp || '';
          setSkillsData(res.config);
          setSkillsDisabled(res.config.disabled || []);
          setSkillsEnabled(res.config.enabled || []);
          setSkillsRawJson(res.config.raw_json);
        }
        if (stillPending.size === 0) {
          setSkillsDirty(false);
        }
      }
      pendingDiskStampRef.current = '';
      setDiskConflict(false);
      setUndoSnapshot(null);
      showToast(t('settings.savedSuccess'), 'success');
    } catch (err: any) {
      showToast(err?.message || t('settings.updateFailed'), 'error');
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  const handleSave = async () => {
    if (saving) return;
    if (subKind === 'mcp') {
      if (mcpMode === 'visual') {
        for (const s of mcpServers) {
          if (
            s.maxConcurrentCalls !== undefined &&
            (!Number.isInteger(s.maxConcurrentCalls) || s.maxConcurrentCalls < 1 || s.maxConcurrentCalls > 64)
          ) {
            showToast(t('settings.mcpMaxConcurrentRange'), 'error');
            return;
          }
        }
      }
      const baselineNames = (mcpData?.servers || []).map((s) => s.name);
      let nextNames: string[] | null = null;
      if (mcpMode === 'visual') {
        nextNames = mcpServers.map((s) => s.name);
      } else {
        const parsed = parseJsoncToServers(mcpRawJson, scope === 'global' ? 'global' : 'project');
        if (!parsed.error) nextNames = parsed.servers.map((s) => s.name);
      }
      if (nextNames) {
        const deleted = diffDeletedNames(baselineNames, nextNames);
        if (deleted.length > 0) {
          setPendingSaveDelete({ kind: 'mcp', names: deleted });
          return;
        }
      }
    } else if (pendingDeletedSkillIds.size > 0) {
      const names = (skillsData?.skills || [])
        .filter((s) => pendingDeletedSkillIds.has(s.id))
        .map((s) => s.name);
      setPendingSaveDelete({
        kind: 'skill',
        names: names.length > 0 ? names : Array.from(pendingDeletedSkillIds),
      });
      return;
    }
    await executeSave();
  };

  const runReload = async () => {
    if (reloading) return;
    setReloading(true);
    savingRef.current = true;
    try {
      await postMcpReload(scope === 'workspace' ? selectedCwd : undefined);
      await loadData();
      showToast(t('sidebar.mcpReloaded'), 'success');
    } catch (err: any) {
      showToast(err?.message || t('settings.updateFailed'), 'error');
    } finally {
      savingRef.current = false;
      setReloading(false);
    }
  };

  const handleReload = () => {
    confirmSwitch(() => {
      void runReload();
    });
  };

  const handleResetDefaults = async () => {
    if (resettingDefaults || loading || saving) return;
    setResettingDefaults(true);
    try {
      const wd = scope === 'workspace' ? selectedCwd : undefined;
      if (subKind === 'mcp') {
        const snapshot = {
          subKind: 'mcp' as const,
          mcpServers: mcpServers.map((s) => ({ ...s })),
          mcpRawJson,
          mcpDirty,
        };
        const res = await getMcpConfig(scope, wd, { defaults: true });
        setUndoSnapshot(snapshot);
        setMcpServers(res.servers || []);
        setMcpRawJson(res.raw_json || '{\n  "mcpServers": {}\n}\n');
        setMcpDirty(true);
      } else {
        const snapshot = {
          subKind: 'skills' as const,
          skillsDisabled: [...skillsDisabled],
          skillsEnabled: [...skillsEnabled],
          skillsRawJson,
          skillsDirty,
        };
        const res = await getSkillsConfig(scope, wd, { defaults: true });
        setUndoSnapshot(snapshot);
        setSkillsDisabled(res.disabled || []);
        setSkillsEnabled(res.enabled || []);
        setSkillsRawJson(res.raw_json || '{\n  "disabled": []\n}\n');
        setSkillsDirty(true);
      }
    } catch (err: any) {
      showToast(err?.message || t('common.loadError'), 'error');
    } finally {
      setResettingDefaults(false);
    }
  };

  const handleUndoReset = () => {
    if (!undoSnapshot || undoSnapshot.subKind !== subKind) return;
    if (undoSnapshot.subKind === 'mcp') {
      setMcpServers(undoSnapshot.mcpServers || []);
      setMcpRawJson(undoSnapshot.mcpRawJson || '{\n  "mcpServers": {}\n}\n');
      setMcpDirty(Boolean(undoSnapshot.mcpDirty));
    } else {
      setSkillsDisabled(undoSnapshot.skillsDisabled || []);
      setSkillsEnabled(undoSnapshot.skillsEnabled || []);
      setSkillsRawJson(undoSnapshot.skillsRawJson || '{\n  "disabled": []\n}\n');
      setSkillsDirty(Boolean(undoSnapshot.skillsDirty));
    }
    setUndoSnapshot(null);
  };

  const handleTrustWorkspace = async () => {
    if (trusting || scope !== 'workspace' || !selectedCwd) return;
    setTrusting(true);
    savingRef.current = true;
    try {
      await postLiveMcpTrust(selectedCwd);
      await loadData();
      showToast(t('sidebar.mcpReloaded'), 'success');
    } catch (err: any) {
      showToast(err?.message || t('settings.updateFailed'), 'error');
    } finally {
      savingRef.current = false;
      setTrusting(false);
    }
  };

  const handleSaveSkillMd = async () => {
    if (!editingSkill) return;
    savingRef.current = true;
    try {
      const wd = scope === 'workspace' ? selectedCwd : undefined;
      const res = await saveSkillMarkdown({
        scope,
        id: editingSkill.id,
        name: editingSkill.name,
        content: editingSkill.content,
        working_dir: wd,
        create: editingSkill.create,
      });
      if (res.config) {
        baselineStampRef.current = res.config.stamp || '';
        setSkillsData(res.config);
        setSkillsDisabled(res.config.disabled || []);
        setSkillsEnabled(res.config.enabled || []);
        setSkillsRawJson(res.config.raw_json);
      }
      setEditingSkill(null);
      pendingDiskStampRef.current = '';
      setDiskConflict(false);
      showToast(t('settings.savedSuccess'), 'success');
    } catch (err: any) {
      showToast(err?.message || t('settings.updateFailed'), 'error');
    } finally {
      savingRef.current = false;
    }
  };

  const previewDeleteSkill = (target: SkillFileInfo) => {
    setPendingDeletedSkillIds((prev) => {
      const next = new Set(prev);
      next.add(target.id);
      return next;
    });
    if (!editingSkill?.create && editingSkill?.id === target.id) {
      setEditingSkill(null);
    }
    setSkillsDirty(true);
  };

  const runImportSkill = async (sourceDir: string) => {
    if (!sourceDir.trim()) return;
    savingRef.current = true;
    try {
      const wd = scope === 'workspace' ? selectedCwd : undefined;
      const res = await importSkillPackage({
        source_dir: sourceDir,
        scope,
        working_dir: wd,
      });
      if (res.config) {
        baselineStampRef.current = res.config.stamp || '';
        setSkillsData(res.config);
        setSkillsDisabled(res.config.disabled || []);
        setSkillsRawJson(res.config.raw_json);
      }
      pendingDiskStampRef.current = '';
      setDiskConflict(false);
      showToast(
        t(
          scope === 'workspace' ? 'settings.importSkillWorkspaceDone' : 'settings.importSkillDone',
          { name: res.imported_name || '' },
        ),
        'success',
      );
    } catch (err: any) {
      showToast(err?.message || t('settings.updateFailed'), 'error');
    } finally {
      savingRef.current = false;
    }
  };

  const handleImportSkill = async () => {
    if (skillPickPendingRef.current) return;
    setPickingSkillDir(true);
    try {
      await pickDirectoryWithFallback({
        isLoopback: isLoopbackHost(window.location.hostname),
        inFlightRef: skillPickPendingRef,
        onPicked: (path) => runImportSkill(path),
        onFallback: () => setSkillWebPickerOpen(true),
      });
    } finally {
      setPickingSkillDir(false);
    }
  };

  const activePath = subKind === 'mcp' ? mcpData?.path : skillsData?.path;
  const displayActivePath = activePath
    ? toWorkspaceDisplayPath(activePath, scope === 'workspace' ? selectedCwd : undefined)
    : '';

  ctrlSaveActionRef.current = (target) => {
    if (skillWebPickerOpen || pendingSwitchAction) return;
    const el = target instanceof Element ? target : null;
    if (subKind === 'skills' && editingSkill && el?.closest('.skill-inline-preview')) {
      const targetSkill = (skillsData?.skills || []).find((s) => !editingSkill.create && s.id === editingSkill.id);
      if (targetSkill?.editable) {
        void handleSaveSkillMd();
        return;
      }
    }
    if (saving || loading) return;
    void handleSave();
  };

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      if (e.key.toLowerCase() !== 's') return;
      e.preventDefault();
      ctrlSaveActionRef.current(e.target);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const autoSetupHint = t(
    subKind === 'mcp' ? 'settings.mcpAutoSetupHint' : 'settings.skillsAutoSetupHint',
  );

  return (
    <div class="settings-v2-pane">
      {/* 顶栏：MCP/Skills 切换 + 配置文件路径胶囊 + 全局/工作区作用域 + 重载 + 保存 */}
      <div class="settings-v2-toolbar">
        <div class="settings-v2-seg-group" role="tablist">
          <button
            type="button"
            role="tab"
            aria-selected={subKind === 'mcp'}
            class={'settings-v2-seg-btn' + (subKind === 'mcp' ? ' active' : '')}
            onClick={() => subKind !== 'mcp' && confirmSwitch(() => setSubKind('mcp'))}
          >
            MCP
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subKind === 'skills'}
            class={'settings-v2-seg-btn' + (subKind === 'skills' ? ' active' : '')}
            onClick={() => subKind !== 'skills' && confirmSwitch(() => setSubKind('skills'))}
          >
            Skills
          </button>
        </div>

        {displayActivePath && activePath && (
          <button
            type="button"
            class="settings-v2-path-pill is-clickable"
            title={activePath}
            onClick={(e) => {
              const wd = scope === 'workspace' ? selectedCwd : undefined;
              const isLocalEnv = isLoopbackHost(window.location.hostname);
              const openJsonFallback = () => {
                if (subKind === 'mcp') void switchMcpMode('json');
                else void switchSkillsMode('json');
              };
              if (e.ctrlKey || e.metaKey) {
                void revealInFileExplorerWithFallback({
                  isLoopback: isLocalEnv,
                  path: activePath,
                  cwd: wd,
                  onRevealed: () => {
                    showToast(t('preview.revealDirSuccess', { path: displayActivePath }), 'success');
                  },
                  onFallback: openJsonFallback,
                  onError: (err) => {
                    showToast(t('preview.revealDirFailed', { error: String(err) }), 'error');
                  },
                });
                return;
              }
              if (!isLocalEnv) {
                openJsonFallback();
                return;
              }
              void openFileWithOs(activePath, wd)
                .then(() => {
                  showToast(t('preview.openWithDefaultAppSuccess', { path: displayActivePath }), 'success');
                })
                .catch(openJsonFallback);
            }}
          >
            {displayActivePath}
          </button>
        )}

        <div class="settings-v2-toolbar-right">
          <div class="settings-v2-seg-group">
            <button
              type="button"
              class={'settings-v2-seg-btn' + (scope === 'global' ? ' active' : '')}
              onClick={() => scope !== 'global' && confirmSwitch(() => setScope('global'))}
            >
              {t('cap.global')}
            </button>
            <button
              type="button"
              class={'settings-v2-seg-btn' + (scope === 'workspace' ? ' active' : '')}
              onClick={() => scope !== 'workspace' && confirmSwitch(() => setScope('workspace'))}
            >
              {t('settings.scopeWorkspace')}
            </button>
          </div>

          <button
            type="button"
            class="prompt-icon-btn"
            onClick={handleReload}
            disabled={reloading}
            title={t('settings.reloadMcp')}
            aria-label={t('settings.reloadMcp')}
          >
            <RefreshGlyph spinning={reloading} />
          </button>

          <button
            type="button"
            class="btn btn-primary settings-v2-save-btn"
            disabled={saving || loading}
            onClick={handleSave}
          >
            <span>{saving ? t('settings.saving') : t('settings.save')}</span>
            <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
              Ctrl + S
            </span>
            {isDirty && <span class="settings-v2-dirty-dot" />}
          </button>
        </div>
      </div>

      {diskConflict && (
        <div class="editor-disk-conflict" role="alert">
          <div class="editor-disk-conflict-text">
            <span class="editor-disk-conflict-title">{t('editor.diskUpdated')}</span>
            <span class="editor-disk-conflict-desc">{t('editor.diskUpdatedDesc')}</span>
          </div>
          <div class="editor-disk-conflict-actions">
            <button
              type="button"
              class="editor-disk-conflict-btn"
              onClick={() => {
                if (pendingDiskStampRef.current) {
                  baselineStampRef.current = pendingDiskStampRef.current;
                  pendingDiskStampRef.current = '';
                }
                setDiskConflict(false);
              }}
            >
              {t('editor.keepLocalDraft')}
            </button>
            <button
              type="button"
              class="editor-disk-conflict-btn is-primary"
              onClick={() => {
                setDiskConflict(false);
                void loadData();
              }}
            >
              {t('editor.reloadFromDisk')}
            </button>
          </div>
        </div>
      )}

      {subKind === 'mcp' &&
        scope === 'workspace' &&
        mcpData &&
        mcpData.trusted === false &&
        (mcpData.blocked?.length || 0) > 0 && (
          <div class="editor-disk-conflict" role="status">
            <div class="editor-disk-conflict-text">
              <span class="editor-disk-conflict-title">
                {t('mcp.blockedUntrusted', { n: mcpData.blocked!.length })}
              </span>
              <span class="editor-disk-conflict-desc notranslate" translate={false}>
                {mcpData.blocked!.join(', ')}
              </span>
            </div>
            <div class="editor-disk-conflict-actions">
              <button
                type="button"
                class="editor-disk-conflict-btn is-primary"
                disabled={trusting}
                onClick={() => void handleTrustWorkspace()}
              >
                {t('settings.mcpTrustWorkspace')}
              </button>
            </div>
          </div>
        )}

      {subKind === 'skills' && scope === 'workspace' && skillsData?.project_scope_shared && (
        <div class="editor-disk-conflict" role="status">
          <div class="editor-disk-conflict-text">
            <span class="editor-disk-conflict-desc">{t('settings.skillsSharedScopeHint')}</span>
          </div>
        </div>
      )}

      {/* 工作区选择器 */}
      {scope === 'workspace' && (
        <div class="settings-v2-scope-bar">
          <div class="settings-v2-ws-wrap">
            <WorkspaceSelector
              projects={projects}
              value={selectedCwd}
              defaultFallback={defaultWorkspace}
              onChange={(cwd) => cwd !== selectedCwd && confirmSwitch(() => setSelectedCwd(cwd))}
            />
          </div>
        </div>
      )}

      {/* 自动配置说明（独占一行，不换行） */}
      <div class="settings-v2-auto-setup-hint" title={autoSetupHint}>
        {autoSetupHint}
      </div>

      {/* MCP 主体 */}
      {subKind === 'mcp' && (
        <div class="settings-v2-section">
          <div class="skills-search-row">
            {mcpMode === 'visual' ? (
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
                  placeholder={t('settings.searchMcpPlaceholder')}
                  value={mcpSearch}
                  onInput={(e) => setMcpSearch((e.target as HTMLInputElement).value)}
                />
                {mcpSearch && (
                  <button
                    class="model-config-search-clear"
                    type="button"
                    onClick={() => setMcpSearch('')}
                    title={t('common.clear')}
                    aria-label={t('common.clear')}
                  >
                    ×
                  </button>
                )}
              </div>
            ) : (
              <span class="mcp-toolbar-spacer" />
            )}

            <div class="settings-v2-seg-group">
              <button
                type="button"
                class={'settings-v2-seg-btn' + (mcpMode === 'visual' ? ' active' : '')}
                title={t('settings.visualMode')}
                aria-label={t('settings.visualMode')}
                onClick={() => switchMcpMode('visual')}
              >
                <VisualModeGlyph />
              </button>
              <button
                type="button"
                class={'settings-v2-seg-btn' + (mcpMode === 'json' ? ' active' : '')}
                title="JSON"
                aria-label="JSON"
                onClick={() => switchMcpMode('json')}
              >
                <CodeModeGlyph />
              </button>
            </div>

            <button
              type="button"
              class="prompt-icon-btn"
              title={t('settings.addMcp')}
              aria-label={t('settings.addMcp')}
              onClick={handleAddMcpServer}
            >
              <PlusGlyph />
            </button>
          </div>

          {mcpMode === 'json' ? (
            <PromptCodeEditor
              mode="json"
              value={mcpRawJson}
              onChange={(next) => {
                setMcpRawJson(next);
                setMcpDirty(true);
              }}
              minHeight={360}
              maxHeight={640}
              title={displayActivePath || 'mcp.json'}
            />
          ) : (
            (() => {
              const q = mcpSearch.trim().toLowerCase();
              const orderedMcp = sortCapabilities(mcpServers.map((srv, idx) => ({ ...srv, __idx: idx })));
              const filteredMcp = orderedMcp
                .map((entry) => ({ srv: entry, idx: entry.__idx }))
                .filter(({ srv }) => {
                  if (!q) return true;
                  return (
                    srv.name.toLowerCase().includes(q) ||
                    (srv.description && srv.description.toLowerCase().includes(q)) ||
                    srv.transport.toLowerCase().includes(q) ||
                    (srv.command && srv.command.toLowerCase().includes(q)) ||
                    (srv.url && srv.url.toLowerCase().includes(q)) ||
                    (srv.scope && srv.scope.toLowerCase().includes(q)) ||
                    (srv.args && srv.args.join(' ').toLowerCase().includes(q))
                  );
                });
              return (
                <>
                  <div class="mcp-cards-list">
                    {mcpServers.length === 0 && !loading && hasLoaded && (
                      <div class="settings-v2-empty">{t('settings.noMcpServers')}</div>
                    )}
                    {mcpServers.length > 0 && filteredMcp.length === 0 && (
                      <div class="model-config-empty">
                        <span>{t('settings.noMatchingResults')}</span>
                        <button
                          class="provider-group-btn"
                          type="button"
                          onClick={() => setMcpSearch('')}
                          style={{ marginTop: '6px' }}
                        >
                          {t('settings.resetSearch')}
                        </button>
                      </div>
                    )}
                    {filteredMcp.map(({ srv, idx }) => {
                const isOpen = expandedMcp.has(srv.name);
                const live = mcpData?.statuses?.[srv.name];
                const status = srv.disabled ? 'disconnected' : (live?.status || 'disconnected');
                const timeoutSec =
                  typeof srv.timeout_ms === 'number' && srv.timeout_ms > 0
                    ? Math.round((srv.timeout_ms / 1000) * 10) / 10
                    : undefined;
                return (
                  <div key={`${srv.name}-${idx}`} class={'mcp-config-card' + (srv.disabled ? ' is-disabled' : '')}>
                    <div
                      class="mcp-config-card-head"
                      onClick={() =>
                        setExpandedMcp((prev) => {
                          const next = new Set(prev);
                          if (next.has(srv.name)) next.delete(srv.name);
                          else next.add(srv.name);
                          persistExpandedMcp(next);
                          return next;
                        })
                      }
                    >
                      <div class="mcp-config-card-title">
                        <span class={'mcp-status-dot ' + status} />
                        <strong class="notranslate" translate={false}>{srv.name}</strong>
                        <span class="settings-v2-tag">{srv.transport}</span>
                        <span class="settings-v2-tag is-subtle">
                          {(srv.scope || (scope === 'global' ? 'global' : 'project')) === 'global'
                            ? t('settings.mcpScopeGlobal')
                            : (srv.scope || (scope === 'global' ? 'global' : 'project')) === 'session'
                              ? t('settings.mcpScopeSession')
                              : t('settings.mcpScopeProject')}
                        </span>
                        {!srv.disabled && status === 'connected' && live?.tool_count != null && (
                          <span
                            class="settings-v2-tag is-ok is-compact-num"
                            title={t('sidebar.mcpTools', { n: live.tool_count })}
                          >
                            {live.tool_count}
                          </span>
                        )}
                        {!srv.disabled && (status === 'error' || Boolean(live?.error)) && (
                          <span
                            class="settings-v2-tag is-error is-compact-num"
                            title={live?.error || status}
                            aria-label={live?.error || status}
                          >
                            !
                          </span>
                        )}
                      </div>

                      <div class="mcp-config-card-actions" onClick={(e) => e.stopPropagation()}>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={!srv.disabled}
                          class={'settings-toggle' + (!srv.disabled ? ' on' : '')}
                          title={t('settings.enableToggle')}
                          aria-label={t('settings.enableToggle')}
                          onClick={() =>
                            updateMcpServers((prev) =>
                              prev.map((item, i) => (i === idx ? { ...item, disabled: !item.disabled } : item)),
                            )
                          }
                        />
                        <button
                          type="button"
                          class="prompt-icon-btn is-danger"
                          title={t('settings.delete')}
                          aria-label={t('settings.delete')}
                          onClick={() => updateMcpServers((prev) => prev.filter((_, i) => i !== idx))}
                        >
                          <TrashGlyph />
                        </button>
                        <span class="mcp-chevron">
                          <ChevronGlyph open={isOpen} />
                        </span>
                      </div>
                    </div>

                    {isOpen && (
                      <div class="mcp-config-card-body">
                        <div class="mcp-form-grid">
                          <label class="mcp-field is-inline-row">
                            <span>{t('settings.mcpName')}</span>
                            <input
                              type="text"
                              class="mcp-field-input is-mono"
                              spellcheck={false}
                              value={srv.name}
                              onInput={(e) => {
                                const val = (e.target as HTMLInputElement).value;
                                updateMcpServers((prev) =>
                                  prev.map((item, i) => (i === idx ? { ...item, name: val } : item)),
                                );
                              }}
                            />
                          </label>

                          {srv.transport === 'stdio' ? (
                            <>
                              <label class="mcp-field is-inline-row">
                                <span>{t('settings.mcpCommand')}</span>
                                <input
                                  type="text"
                                  class="mcp-field-input is-mono"
                                  spellcheck={false}
                                  value={srv.command || ''}
                                  onInput={(e) => {
                                    const val = (e.target as HTMLInputElement).value;
                                    updateMcpServers((prev) =>
                                      prev.map((item, i) => (i === idx ? { ...item, command: val } : item)),
                                    );
                                  }}
                                />
                              </label>
                              <label class="mcp-field is-inline-row is-span-2">
                                <span>{t('settings.mcpArgs')}</span>
                                <input
                                  type="text"
                                  class="mcp-field-input is-mono"
                                  spellcheck={false}
                                  value={(srv.args || []).join(' ')}
                                  onInput={(e) => {
                                    const raw = (e.target as HTMLInputElement).value;
                                    const args = raw.trim() ? raw.trim().split(/\s+/) : [];
                                    updateMcpServers((prev) =>
                                      prev.map((item, i) => (i === idx ? { ...item, args } : item)),
                                    );
                                  }}
                                />
                              </label>
                            </>
                          ) : (
                            <label class="mcp-field is-inline-row">
                              <span>{t('settings.mcpUrl')}</span>
                              <input
                                type="text"
                                class="mcp-field-input is-mono"
                                spellcheck={false}
                                value={srv.url || ''}
                                onInput={(e) => {
                                  const val = (e.target as HTMLInputElement).value;
                                  updateMcpServers((prev) =>
                                    prev.map((item, i) => (i === idx ? { ...item, url: val } : item)),
                                  );
                                }}
                              />
                            </label>
                          )}
                        </div>

                        {/* 单行紧凑描述输入（桌面与手机端均保持单行水平排布） */}
                        <label class="mcp-field is-inline-row">
                          <span>{t('settings.mcpDescription')}</span>
                          <input
                            type="text"
                            class="mcp-field-input"
                            value={srv.description || ''}
                            placeholder={t('settings.mcpDescriptionPlaceholder')}
                            onInput={(e) => {
                              const val = (e.target as HTMLInputElement).value;
                              updateMcpServers((prev) =>
                                prev.map((item, i) => (i === idx ? { ...item, description: val } : item)),
                              );
                            }}
                          />
                        </label>

                        {/* 短选项统一单行紧凑排布 */}
                        <div class="mcp-compact-row">
                          <div class="mcp-field is-compact">
                            <span>{t('settings.mcpTransport')}</span>
                            <Select<'stdio' | 'http'>
                              portal
                              class="mcp-compact-select"
                              ariaLabel={t('settings.mcpTransport')}
                              value={srv.transport}
                              options={[
                                { value: 'stdio', label: 'stdio' },
                                { value: 'http', label: 'http' },
                              ]}
                              onChange={(val) =>
                                updateMcpServers((prev) =>
                                  prev.map((item, i) => (i === idx ? { ...item, transport: val } : item)),
                                )
                              }
                            />
                          </div>

                          <div class="mcp-field is-compact">
                            <span>{t('settings.mcpScope')}</span>
                            <Select<'project' | 'session' | 'global'>
                              portal
                              class="mcp-compact-select"
                              ariaLabel={t('settings.mcpScope')}
                              value={srv.scope || (scope === 'global' ? 'global' : 'project')}
                              options={[
                                { value: 'project', label: t('settings.mcpScopeProject') },
                                { value: 'session', label: t('settings.mcpScopeSession') },
                                { value: 'global', label: t('settings.mcpScopeGlobal') },
                              ]}
                              onChange={(val) =>
                                updateMcpServers((prev) =>
                                  prev.map((item, i) => (i === idx ? { ...item, scope: val } : item)),
                                )
                              }
                            />
                          </div>

                          <label class="mcp-field is-compact">
                            <span>{t('settings.mcpMaxConcurrentCalls')}</span>
                            <input
                              type="number"
                              min={1}
                              max={64}
                              placeholder="8"
                              class="mcp-field-input is-mono is-num-ctrl is-num-short"
                              style={{
                                '--mcp-num-ch': String(
                                  Math.max(
                                    2,
                                    Math.min(
                                      4,
                                      measureCompactInputCh(
                                        srv.maxConcurrentCalls != null ? String(srv.maxConcurrentCalls) : '8',
                                      ),
                                    ),
                                  ),
                                ),
                              } as Record<string, string>}
                              value={srv.maxConcurrentCalls ?? ''}
                              onInput={(e) => {
                                const raw = (e.target as HTMLInputElement).value.trim();
                                if (!raw) {
                                  updateMcpServers((prev) =>
                                    prev.map((item, i) => (i === idx ? { ...item, maxConcurrentCalls: undefined } : item)),
                                  );
                                  return;
                                }
                                const parsed = Number(raw);
                                if (Number.isFinite(parsed)) {
                                  updateMcpServers((prev) =>
                                    prev.map((item, i) =>
                                      i === idx ? { ...item, maxConcurrentCalls: Math.trunc(parsed) } : item,
                                    ),
                                  );
                                }
                              }}
                              onBlur={() => {
                                if (srv.maxConcurrentCalls === undefined) return;
                                const clamped = Math.max(1, Math.min(64, srv.maxConcurrentCalls));
                                if (clamped !== srv.maxConcurrentCalls) {
                                  updateMcpServers((prev) =>
                                    prev.map((item, i) => (i === idx ? { ...item, maxConcurrentCalls: clamped } : item)),
                                  );
                                }
                              }}
                            />
                          </label>

                          <label class="mcp-field is-compact" title={t('settings.mcpTimeoutHint')}>
                            <span>{t('settings.mcpTimeoutMs')}</span>
                            <input
                              type="number"
                              min={1}
                              step={1}
                              placeholder={t('settings.effortDefault')}
                              title={t('settings.mcpTimeoutHint')}
                              class="mcp-field-input is-mono is-num-ctrl is-num-auto"
                              style={{
                                '--mcp-num-ch': String(
                                  Math.max(
                                    3,
                                    Math.min(
                                      10,
                                      measureCompactInputCh(
                                        timeoutSec != null ? String(timeoutSec) : t('settings.effortDefault'),
                                      ),
                                    ),
                                  ),
                                ),
                              } as Record<string, string>}
                              value={timeoutSec ?? ''}
                              onInput={(e) => {
                                const raw = (e.target as HTMLInputElement).value.trim();
                                if (!raw) {
                                  updateMcpServers((prev) =>
                                    prev.map((item, i) => (i === idx ? { ...item, timeout_ms: undefined } : item)),
                                  );
                                  return;
                                }
                                const parsed = Number(raw);
                                if (Number.isFinite(parsed) && parsed > 0) {
                                  updateMcpServers((prev) =>
                                    prev.map((item, i) =>
                                      i === idx ? { ...item, timeout_ms: Math.round(parsed * 1000) } : item,
                                    ),
                                  );
                                }
                              }}
                            />
                          </label>
                        </div>

                        {(srv.auth !== undefined || (srv.extra && Object.keys(srv.extra).length > 0)) && (
                          <div class="mcp-field">
                            <span class="settings-v2-tag is-subtle">{t('settings.mcpJsonOnlyHint')}</span>
                          </div>
                        )}

                        <div class="mcp-field is-inline-row">
                          <span>{t('settings.mcpAutoApprove')}</span>
                          <div class="mcp-approve-row">
                            <input
                              type="text"
                              class="mcp-field-input is-mono"
                              spellcheck={false}
                              disabled={Boolean(srv.trust)}
                              placeholder={srv.trust ? '*' : t('settings.mcpAutoApprovePlaceholder')}
                              value={srv.trust ? '*' : (srv.autoApprove || []).join(', ')}
                              onInput={(e) => {
                                const raw = (e.target as HTMLInputElement).value;
                                const list = raw.split(',').map((s) => s.trim()).filter(Boolean);
                                updateMcpServers((prev) =>
                                  prev.map((item, i) => (i === idx ? { ...item, autoApprove: list } : item)),
                                );
                              }}
                            />
                            <label class="mcp-checkbox-field">
                              <input
                                type="checkbox"
                                checked={Boolean(srv.trust)}
                                onChange={(e) => {
                                  const checked = (e.target as HTMLInputElement).checked;
                                  updateMcpServers((prev) =>
                                    prev.map((item, i) => (i === idx ? { ...item, trust: checked } : item)),
                                  );
                                }}
                              />
                              <span>{t('settings.mcpTrustLabel')}</span>
                            </label>
                          </div>
                        </div>

                        {srv.transport === 'stdio' ? (
                          <KeyValueEditor
                            title={t('settings.mcpEnv')}
                            entries={srv.env || {}}
                            addLabel={t('settings.add')}
                            keyPlaceholder={t('settings.mcpKvKeyPlaceholder')}
                            valuePlaceholder={t('settings.mcpKvValuePlaceholder')}
                            onChange={(env) =>
                              updateMcpServers((prev) =>
                                prev.map((item, i) => (i === idx ? { ...item, env } : item)),
                              )
                            }
                          />
                        ) : (
                          <KeyValueEditor
                            title={t('settings.mcpHeaders')}
                            entries={srv.headers || {}}
                            addLabel={t('settings.add')}
                            keyPlaceholder={t('settings.mcpKvKeyPlaceholder')}
                            valuePlaceholder={t('settings.mcpKvValuePlaceholder')}
                            onChange={(headers) =>
                              updateMcpServers((prev) =>
                                prev.map((item, i) => (i === idx ? { ...item, headers } : item)),
                              )
                            }
                          />
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
                  </div>
                </>
              );
            })()
          )}
        </div>
      )}

      {/* Skills 主体 */}
      {subKind === 'skills' && (
        <div class="settings-v2-section">
          {editingSkill?.create && (
            <div class="skill-editor-card">
              <div class="skill-editor-card-head">
                <input
                  type="text"
                  class="mcp-field-input is-mono"
                  value={editingSkill.name}
                  onInput={(e) =>
                    setEditingSkill((prev) =>
                      prev ? { ...prev, name: (e.target as HTMLInputElement).value } : null,
                    )
                  }
                />
                <div class="skill-editor-card-actions">
                  <button
                    type="button"
                    class="btn btn-ghost"
                    onClick={() => setEditingSkill(null)}
                  >
                    {t('common.cancel')}
                  </button>
                  <button
                    type="button"
                    class="btn btn-primary"
                    onClick={handleSaveSkillMd}
                  >
                    {t('settings.save')}
                  </button>
                </div>
              </div>
              <PromptCodeEditor
                mode="markdown"
                value={editingSkill.content}
                onChange={(content) =>
                  setEditingSkill((prev) => (prev ? { ...prev, content } : null))
                }
                minHeight={260}
                maxHeight={480}
                title={`${editingSkill.name}/SKILL.md`}
              />
            </div>
          )}

          {(() => {
              const allSkills = sortCapabilities(
                (skillsData?.skills || []).filter((sk: SkillFileInfo) => !pendingDeletedSkillIds.has(sk.id)),
              );
              const q = skillsSearch.trim().toLowerCase();
              const filteredSkills = allSkills.filter((sk: SkillFileInfo) => {
                if (!q) return true;
                return (
                  sk.name.toLowerCase().includes(q) ||
                  sk.id.toLowerCase().includes(q) ||
                  (sk.description && sk.description.toLowerCase().includes(q)) ||
                  (sk.source_scope && sk.source_scope.toLowerCase().includes(q))
                );
              });
              const importTitle =
                scope === 'workspace'
                  ? t('settings.importSkillWorkspace')
                  : isLoopbackHost(window.location.hostname)
                  ? t('settings.importSkill')
                  : t('settings.importSkillRemote');
              return (
                <>
                  <div class="skills-search-row">
                    {skillsMode === 'visual' ? (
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
                          placeholder={t('settings.searchSkillsPlaceholder')}
                          value={skillsSearch}
                          onInput={(e) => setSkillsSearch((e.target as HTMLInputElement).value)}
                        />
                        {skillsSearch && (
                          <button
                            class="model-config-search-clear"
                            type="button"
                            onClick={() => setSkillsSearch('')}
                            title={t('common.clear')}
                            aria-label={t('common.clear')}
                          >
                            ×
                          </button>
                        )}
                      </div>
                    ) : (
                      <span class="mcp-toolbar-spacer" />
                    )}
                    <div class="settings-v2-seg-group">
                      <button
                        type="button"
                        class={'settings-v2-seg-btn' + (skillsMode === 'visual' ? ' active' : '')}
                        title={t('settings.visualMode')}
                        aria-label={t('settings.visualMode')}
                        onClick={() => switchSkillsMode('visual')}
                      >
                        <VisualModeGlyph />
                      </button>
                      <button
                        type="button"
                        class={'settings-v2-seg-btn' + (skillsMode === 'json' ? ' active' : '')}
                        title="JSON"
                        aria-label="JSON"
                        onClick={() => switchSkillsMode('json')}
                      >
                        <CodeModeGlyph />
                      </button>
                    </div>
                    <button
                      type="button"
                      class="prompt-icon-btn"
                      title={t('settings.addSkill')}
                      aria-label={t('settings.addSkill')}
                      onClick={handleNewSkill}
                    >
                      <PlusGlyph />
                    </button>
                    <button
                      type="button"
                      class="prompt-icon-btn"
                      disabled={pickingSkillDir}
                      title={importTitle}
                      aria-label={importTitle}
                      onClick={handleImportSkill}
                    >
                      <FolderGlyph />
                    </button>
                  </div>
                  {skillsMode === 'json' ? (
                    <PromptCodeEditor
                      mode="json"
                      value={skillsRawJson}
                      onChange={(next) => {
                        setSkillsRawJson(next);
                        setSkillsDirty(true);
                      }}
                      minHeight={320}
                      maxHeight={640}
                      title={displayActivePath || 'disabled.json'}
                    />
                  ) : (
                  <div class="skills-config-list">
                    {allSkills.length === 0 && !loading && hasLoaded && (
                      <div class="settings-v2-empty">{t('settings.noSkillsFound')}</div>
                    )}
                    {allSkills.length > 0 && filteredSkills.length === 0 && (
                      <div class="model-config-empty">
                        <span>{t('settings.noMatchingResults')}</span>
                        <button
                          class="provider-group-btn"
                          type="button"
                          onClick={() => setSkillsSearch('')}
                          style={{ marginTop: '6px' }}
                        >
                          {t('settings.resetSearch')}
                        </button>
                      </div>
                    )}
                    {filteredSkills.map((sk: SkillFileInfo) => {
                const isDisabledHere = isSkillEffectiveDisabledHere(sk);
                const isExpanded = !editingSkill?.create && editingSkill?.id === sk.id;
                const sourceLabel =
                  sk.source_scope === 'global'
                    ? t('cap.global')
                    : sk.source_scope === 'workspace'
                    ? t('settings.scopeWorkspace')
                    : t('settings.sourcePlugin');
                const togglePreview = () => {
                  if (isExpanded) {
                    setEditingSkill(null);
                  } else {
                    setEditingSkill({
                      create: false,
                      id: sk.id,
                      name: sk.name,
                      content: sk.content,
                    });
                  }
                };
                return (
                  <div key={sk.id} class={'skill-config-card' + (isDisabledHere ? ' is-disabled' : '')}>
                    <div
                      class="skill-config-row is-clickable"
                      onClick={togglePreview}
                    >
                      <div class="skill-config-main">
                        <div class="skill-config-title">
                          <span class="notranslate" translate={false}>{sk.name}</span>
                          <span class="settings-v2-tag">{sourceLabel}</span>
                        </div>
                        {sk.description && (
                          <div class="skill-config-desc notranslate" translate={false}>
                            {sk.description}
                          </div>
                        )}
                      </div>
                      <div class="skill-config-actions">
                        {sk.dir && (
                          <button
                            type="button"
                            class="prompt-icon-btn"
                            title={t('cap.revealFolder')}
                            aria-label={t('cap.revealFolder')}
                            onClick={(e) => {
                              e.stopPropagation();
                              void revealInFileExplorer(sk.dir).catch(() => {});
                            }}
                          >
                            <FolderGlyph />
                          </button>
                        )}
                        {sk.editable && (
                          <button
                            type="button"
                            class="prompt-icon-btn"
                            title={t('settings.edit')}
                            aria-label={t('settings.edit')}
                            onClick={(e) => {
                              e.stopPropagation();
                              togglePreview();
                            }}
                          >
                            <EditGlyph />
                          </button>
                        )}
                        {sk.editable && (
                          <button
                            type="button"
                            class="prompt-icon-btn is-danger"
                            title={t('settings.delete')}
                            aria-label={t('settings.delete')}
                            onClick={(e) => {
                              e.stopPropagation();
                              previewDeleteSkill(sk);
                            }}
                          >
                            <TrashGlyph />
                          </button>
                        )}
                        <button
                          type="button"
                          role="switch"
                          aria-checked={!isDisabledHere}
                          class={'settings-toggle' + (!isDisabledHere ? ' on' : '')}
                          title={t('settings.enableToggle')}
                          aria-label={t('settings.enableToggle')}
                          onClick={(e) => {
                            e.stopPropagation();
                            toggleSkillDisabled(sk.id, sk);
                          }}
                        />
                      </div>
                    </div>
                    {isExpanded && editingSkill && (
                      <div class="skill-inline-preview">
                        <div class="skill-editor-card-head">
                          <strong class="notranslate" translate={false}>{sk.name}/SKILL.md</strong>
                          <div class="skill-editor-card-actions">
                            <button
                              type="button"
                              class="btn btn-ghost"
                              onClick={() => setEditingSkill(null)}
                            >
                              {t('common.cancel')}
                            </button>
                            {sk.editable && (
                              <button
                                type="button"
                                class="btn btn-primary skill-inline-save-btn"
                                onClick={handleSaveSkillMd}
                              >
                                <span>{t('settings.save')}</span>
                                <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
                                  Ctrl + S
                                </span>
                              </button>
                            )}
                          </div>
                        </div>
                        <PromptCodeEditor
                          mode="markdown"
                          value={editingSkill.content}
                          readOnly={!sk.editable}
                          onChange={(content) =>
                            setEditingSkill((prev) => (prev ? { ...prev, content } : null))
                          }
                          minHeight={220}
                          maxHeight={480}
                          title={`${sk.name}/SKILL.md`}
                        />
                      </div>
                    )}
                  </div>
                );
              })}
                  </div>
                  )}
                </>
              );
            })()}
        </div>
      )}
      {skillWebPickerOpen && createPortal(
        <CwdPicker
          current={selectedCwd || '~'}
          title={t('settings.importSkillRemote')}
          subtitle={scope === 'workspace' ? '.jeikcode/skills/' : '~/.jeikcode/skills/'}
          overlayClass="skill-import-picker-overlay"
          skipChangeDir={true}
          includeHidden={true}
          onClose={() => setSkillWebPickerOpen(false)}
          onPick={(path) => {
            void runImportSkill(path);
          }}
        />,
        document.body,
      )}
      {pendingSwitchAction && (
        <ConfirmDialog
          title={t('settings.unsavedTitle')}
          body={t('settings.unsavedDiscardConfirm')}
          confirmLabel={t('settings.discardChanges')}
          cancelLabel={t('common.cancel')}
          danger={true}
          onConfirm={() => {
            const act = pendingSwitchAction;
            setPendingSwitchAction(null);
            setMcpDirty(false);
            setSkillsDirty(false);
            setEditingSkill(null);
            setUndoSnapshot(null);
            setPendingDeletedSkillIds(new Set());
            setDiskConflict(false);
            act();
          }}
          onClose={() => setPendingSwitchAction(null)}
        />
      )}
      {pendingSaveDelete && (
        <ConfirmDialog
          title={t('settings.delete')}
          body={t(
            pendingSaveDelete.kind === 'mcp'
              ? 'settings.saveDeleteMcpConfirm'
              : 'settings.saveDeleteSkillConfirm',
            {
              count: pendingSaveDelete.names.length,
              names: pendingSaveDelete.names.join(', '),
            },
          )}
          confirmLabel={t('settings.save')}
          cancelLabel={t('common.cancel')}
          danger={true}
          onConfirm={() => {
            setPendingSaveDelete(null);
            void executeSave();
          }}
          onClose={() => setPendingSaveDelete(null)}
        />
      )}
      <div class="prompt-footer-actions">
        {isDirty && (
          <button
            type="button"
            class="btn btn-ghost"
            disabled={loading || saving || resettingDefaults}
            onClick={() => confirmSwitch(() => { void loadData(); })}
          >
            {t('settings.discardChanges')}
          </button>
        )}
        <button
          type="button"
          class="btn btn-ghost"
          disabled={loading || saving || resettingDefaults}
          onClick={handleResetDefaults}
        >
          {t('settings.resetPromptsDefault')}
        </button>
        {undoSnapshot && undoSnapshot.subKind === subKind && (
          <button
            type="button"
            class="btn btn-secondary"
            disabled={loading || saving || resettingDefaults}
            onClick={handleUndoReset}
          >
            {t('settings.undoReset')}
          </button>
        )}
      </div>
    </div>
  );
}
