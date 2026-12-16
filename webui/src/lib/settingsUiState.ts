/**
 * 系统设置弹窗的记忆状态持久化（复用浏览器 localStorage，风格与左侧会话栏折叠记忆一致）。
 * 打开设置弹窗、切换内部页签、全局/工作区作用域、工作区选择、Visual/JSON 视图及卡片折叠状态均可记忆。
 */

export type SystemSettingsTabKey =
  | 'models'
  | 'processes'
  | 'mcp_skills'
  | 'prompts'
  | 'context'
  | 'desktop'
  | 'network'
  | 'terminal'
  | 'about';
export type SettingsScopeKey = 'global' | 'workspace';
export type McpSubKindKey = 'mcp' | 'skills';
export type SettingsViewMode = 'visual' | 'json';
export type PromptsSubTabKey = 'prompts' | 'hub';

export interface SettingsUiState {
  activeTab?: SystemSettingsTabKey;
  mcpSkills?: {
    subKind?: McpSubKindKey;
    scope?: SettingsScopeKey;
    selectedCwd?: string;
    mcpMode?: SettingsViewMode;
    skillsMode?: SettingsViewMode;
    expandedMcpByScope?: Record<string, string[]>;
  };
  prompts?: {
    subTab?: PromptsSubTabKey;
    scope?: SettingsScopeKey;
    selectedCwd?: string;
    expandedIdsByScope?: Record<string, string[]>;
  };
  models?: {
    collapsedAccounts?: Record<string, boolean>;
  };
}

export const SYSTEM_SETTINGS_UI_STATE_KEY = 'jeikcode:system-settings-ui';

const VALID_TABS = new Set<SystemSettingsTabKey>([
  'models',
  'processes',
  'mcp_skills',
  'prompts',
  'context',
  'desktop',
  'network',
  'terminal',
  'about',
]);

/** 生成全局/工作区折叠记忆的规范化作用域键。 */
export function settingsScopeKey(scope: SettingsScopeKey, cwd?: string): string {
  if (scope === 'global') return 'global';
  const norm = (cwd || '').trim().replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
  return `workspace:${norm}`;
}

export function loadSettingsUiState(): SettingsUiState {
  if (typeof localStorage === 'undefined') return {};
  try {
    const raw = localStorage.getItem(SYSTEM_SETTINGS_UI_STATE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return {};
    const out: SettingsUiState = {};
    if (typeof parsed.activeTab === 'string' && VALID_TABS.has(parsed.activeTab as SystemSettingsTabKey)) {
      out.activeTab = parsed.activeTab as SystemSettingsTabKey;
    }
    if (parsed.mcpSkills && typeof parsed.mcpSkills === 'object') {
      out.mcpSkills = { ...parsed.mcpSkills };
    }
    if (parsed.prompts && typeof parsed.prompts === 'object') {
      out.prompts = { ...parsed.prompts };
    }
    if (parsed.models && typeof parsed.models === 'object') {
      out.models = { ...parsed.models };
    }
    return out;
  } catch {
    return {};
  }
}

export function patchSettingsUiState(patch: SettingsUiState): SettingsUiState {
  const prev = loadSettingsUiState();
  const next: SettingsUiState = {
    ...prev,
    ...(patch.activeTab ? { activeTab: patch.activeTab } : {}),
    mcpSkills: patch.mcpSkills
      ? {
          ...(prev.mcpSkills || {}),
          ...patch.mcpSkills,
          ...(patch.mcpSkills.expandedMcpByScope
            ? {
                expandedMcpByScope: {
                  ...(prev.mcpSkills?.expandedMcpByScope || {}),
                  ...patch.mcpSkills.expandedMcpByScope,
                },
              }
            : {}),
        }
      : prev.mcpSkills,
    prompts: patch.prompts
      ? {
          ...(prev.prompts || {}),
          ...patch.prompts,
          ...(patch.prompts.expandedIdsByScope
            ? {
                expandedIdsByScope: {
                  ...(prev.prompts?.expandedIdsByScope || {}),
                  ...patch.prompts.expandedIdsByScope,
                },
              }
            : {}),
        }
      : prev.prompts,
    models: patch.models
      ? {
          ...(prev.models || {}),
          ...patch.models,
        }
      : prev.models,
  };
  if (typeof localStorage !== 'undefined') {
    try {
      localStorage.setItem(SYSTEM_SETTINGS_UI_STATE_KEY, JSON.stringify(next));
    } catch {
      /* ignore quota / private-mode storage errors */
    }
  }
  return next;
}
