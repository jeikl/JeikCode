/**
 * Mock 状态仓库：为 Vite mock-server 提供 MCP、Skills、Prompts 与桌面设置的完整可交互内存状态。
 */

import type { ImageCleanScope, ImageCompressionMode } from './src/lib/contextCompaction';

export type SettingsConfigScope = 'global' | 'workspace';

export interface MockMcpServerEntry {
  name: string;
  transport: 'stdio' | 'http';
  command?: string;
  args?: string[];
  env?: Record<string, string>;
  url?: string;
  headers?: Record<string, string>;
  auth?: unknown;
  disabled?: boolean;
  trust?: boolean;
  autoApprove?: string[];
  maxConcurrentCalls?: number;
  scope?: 'project' | 'session' | 'global';
  timeout_ms?: number;
  description?: string;
  addedAt?: number;
  extra?: Record<string, unknown>;
}

interface MockMcpScopeDoc {
  path: string;
  exists?: boolean;
  raw_json: string;
  servers: MockMcpServerEntry[];
}

export interface MockSkillEntry {
  id: string;
  name: string;
  description: string;
  dir: string;
  skill_file: string;
  source_scope: 'global' | 'workspace' | 'plugin';
  editable: boolean;
  updated_at?: number;
  content: string;
}

export interface MockPromptBlock {
  id: string;
  label: string;
  tag?: string;
  role: 'system' | 'user';
  kind: 'core_locked' | 'core_editable' | 'context_file' | 'runtime_readonly' | 'custom';
  source: 'builtin' | 'global' | 'workspace' | 'runtime';
  file_path?: string;
  readonly: boolean;
  deletable: boolean;
  resettable?: boolean;
  enabled: boolean;
  content: string;
  default_content?: string;
}

export interface MockFirstUserQueryTemplate {
  file_path: string;
  source: 'global' | 'workspace' | 'builtin';
  content?: string;
  prefix: string;
  suffix: string;
  system_reminder_preview: string;
}

function normDir(dir?: string): string {
  const clean = (dir || 'E:/code/jeikcode').trim().replace(/\\/g, '/').replace(/\/+$/, '');
  return clean || 'E:/code/jeikcode';
}

function stripJsonc(input: string): string {
  let out = '';
  let i = 0;
  let inString = false;
  while (i < input.length) {
    const ch = input[i]!;
    if (inString) {
      out += ch;
      if (ch === '\\' && i + 1 < input.length) {
        out += input[i + 1]!;
        i += 2;
        continue;
      }
      if (ch === '"') inString = false;
      i++;
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      i++;
      continue;
    }
    if (ch === '/' && input[i + 1] === '/') {
      while (i < input.length && input[i] !== '\n') {
        out += ' ';
        i++;
      }
      continue;
    }
    if (ch === '/' && input[i + 1] === '*') {
      out += '  ';
      i += 2;
      while (i < input.length) {
        if (input[i] === '*' && input[i + 1] === '/') {
          out += '  ';
          i += 2;
          break;
        }
        out += input[i] === '\n' ? '\n' : ' ';
        i++;
      }
      continue;
    }
    out += ch;
    i++;
  }
  return out;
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

function serversToJson(
  servers: MockMcpServerEntry[],
  defaultScope: 'global' | 'project' = 'project',
): string {
  const mcpServers: Record<string, Record<string, any>> = {};
  for (const s of servers) {
    const obj: Record<string, any> = {};
    if (s.extra && typeof s.extra === 'object') {
      for (const [k, v] of Object.entries(s.extra)) {
        if (!KNOWN_MCP_KEYS.has(k)) obj[k] = v;
      }
    }
    const isPureMarker = !s.command && !s.url && typeof s.disabled === 'boolean';
    if (!isPureMarker) {
      if (s.transport === 'http') {
        obj.url = s.url || '';
        if (s.headers && Object.keys(s.headers).length > 0) obj.headers = s.headers;
        if (s.auth !== undefined && s.auth !== null) obj.auth = s.auth;
      } else {
        obj.command = s.command || '';
        if (s.args && s.args.length > 0) obj.args = s.args;
        if (s.env && Object.keys(s.env).length > 0) obj.env = s.env;
      }
    }
    if (s.description && s.description.trim()) obj.description = s.description.trim();
    if (typeof s.addedAt === 'number' && Number.isFinite(s.addedAt) && s.addedAt > 0) obj.addedAt = s.addedAt;
    if (s.scope && s.scope !== defaultScope) obj.scope = s.scope;
    if (typeof s.maxConcurrentCalls === 'number') obj.maxConcurrentCalls = s.maxConcurrentCalls;
    if (typeof s.timeout_ms === 'number') obj.timeout_ms = s.timeout_ms;
    if (s.trust) obj.trust = true;
    if (s.autoApprove && s.autoApprove.length > 0) obj.autoApprove = s.autoApprove;
    if (typeof s.disabled === 'boolean' && (s.disabled || isPureMarker)) obj.disabled = s.disabled;
    mcpServers[s.name] = obj;
  }
  return JSON.stringify({ mcpServers }, null, 2) + '\n';
}

function parseMcpRawJson(raw: string): { servers: MockMcpServerEntry[]; error?: string } {
  try {
    const strippedBom = (raw || '').replace(/^\uFEFF/, '');
    const parsed = JSON.parse(stripJsonc(strippedBom));
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { servers: [], error: 'Root must be a JSON object' };
    }
    for (const key of ['mcpServers', 'servers']) {
      if (key in parsed && (typeof parsed[key] !== 'object' || parsed[key] === null || Array.isArray(parsed[key]))) {
        return { servers: [], error: `'${key}' must be a JSON object` };
      }
    }
    const map = { ...(parsed.servers || {}), ...(parsed.mcpServers || {}) } as Record<string, any>;
    const servers: MockMcpServerEntry[] = [];
    for (const [name, entry] of Object.entries(map)) {
      if (!entry || typeof entry !== 'object') continue;
      const isHttp = Boolean(entry.url && !entry.command);
      const extra: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(entry)) {
        if (!KNOWN_MCP_KEYS.has(k)) extra[k] = v;
      }
      const maxCalls = entry.maxConcurrentCalls ?? entry.max_concurrent_calls;
      const autoApprove = entry.autoApprove ?? entry.auto_approve;
      const rawAddedAt = entry.addedAt ?? entry.added_at;
      const addedAt =
        typeof rawAddedAt === 'number' && Number.isFinite(rawAddedAt) && rawAddedAt > 0
          ? rawAddedAt
          : undefined;
      const description = typeof entry.description === 'string' && entry.description.trim() ? entry.description.trim() : undefined;
      servers.push({
        name,
        transport: isHttp ? 'http' : 'stdio',
        ...(isHttp
          ? {
              url: String(entry.url || ''),
              headers: entry.headers && typeof entry.headers === 'object' ? { ...entry.headers } : undefined,
              ...(entry.auth !== undefined ? { auth: entry.auth } : {}),
            }
          : {
              command: typeof entry.command === 'string' ? entry.command : '',
              args: Array.isArray(entry.args) ? entry.args.map(String) : undefined,
              env: entry.env && typeof entry.env === 'object' ? { ...entry.env } : undefined,
            }),
        disabled: Boolean(entry.disabled),
        trust: Boolean(entry.trust),
        autoApprove: Array.isArray(autoApprove) ? autoApprove.map(String) : undefined,
        maxConcurrentCalls: typeof maxCalls === 'number' ? maxCalls : undefined,
        scope:
          entry.scope === 'global' || entry.scope === 'session' || entry.scope === 'project'
            ? entry.scope
            : undefined,
        timeout_ms: typeof entry.timeout_ms === 'number' ? entry.timeout_ms : undefined,
        ...(description ? { description } : {}),
        ...(addedAt !== undefined ? { addedAt } : {}),
        ...(Object.keys(extra).length > 0 ? { extra } : {}),
      });
    }
    return { servers };
  } catch (err: any) {
    return { servers: [], error: err?.message || 'Invalid JSON' };
  }
}

const DEFAULT_SYSTEM_RULES = `<system_rules>

## Execution Guidelines
- Modification closure: Prefer one complete check of all changes after all checklist items are finished, rather than testing after every small edit.

## Tool Discipline
Prefer dedicated tools over \`run_command\` for file operations. Use \`run_command\` only for tasks that dedicated tools cannot cover.
- Concurrency first: Whenever there is no data dependency between tool calls, issue them concurrently.
- Read generously: When a file is relevant, read it in full or read several hundred lines at a time.

## Task Execution Guidelines
- Task scope awareness: Keep changes within the requested scope and complete all user-scoped tasks in one pass.
- Root-cause architectural fixes: Balance extensibility, robustness, design patterns, cache consistency, and runtime performance.

## Output
- Answer language: Answer the user in the language of the user's question.
- Upon task completion, list all modified files using full paths.

</system_rules>`;

const DEFAULT_COMMAND_EXECUTION = `<command_execution>
## COMMAND EXECUTION:
Before issuing tool calls, do not perform meaningless existence preflight or redundant confirmation re-checks.

- Assume dependencies are installed, CLIs exist, the network is reachable, and files exist; run the operation that needs them.
- On success, continue. Do not re-check simple state-changing tool results unless there is concrete evidence of inconsistency.
- On failure, diagnose from the actual error.

## TOOL EXECUTION TUNING
- Start from the current workspace: when the user gives no explicit path, default to the current workspace.
- Do not scan indiscriminately across system directories or entire databases.
</command_execution>`;

const DEFAULT_EXPLORE_STRATEGY = `<explore_strategy>
# Codebase, Project & File Exploration Strategy and Tool Discipline

When both built-in tools and terminal commands can achieve the goal, built-in tools must be used.

## 1. Aggressive Exploration Principles:
- 'Code Graph First': Prioritize \`code_explore\` to trace call hierarchies and semantic domain flows.
- 'Generous Chunk Ingestion': In \`read\`, setting \`limit\` to several hundred lines is safe and expected.
- 'Concurrency First': Batch-call multiple independent \`read\`, \`grep\`, and \`code_explore\` invocations concurrently.
</explore_strategy>`;

const DEFAULT_TOOLCALL_BATCH = `Try your best to batch tool calls.

When you need to quickly write out files and execute them, use \`edit\`/\`write\` and \`run_command\` in parallel in the same batch: set \`priority\` >= 0 on the write/edit tools, or just omit it. The kernel automatically guarantees that write/edit operations run before \`run_command\`, while the batch still executes concurrently — feel free to issue \`edit\`/\`write\` and \`run_command\` together instead of calling the write tools separately first.

If the write happens inside a shell command itself (a \`run_command\` that modifies files), the kernel does not reorder it: multiple \`run_command\` calls run concurrently with no ordering guarantee. Use \`edit\`/\`write\` when you need safe concurrent writes.
`;

const DEFAULT_USER_INPUT_WRAP_CONTENT = `{{input}}`;

const DEFAULT_FIRST_USER_QUERY_CONTENT = `{{user_input_wrap}}

<system-reminder>
Current date: {{current_date}}

Current session ID: {{current_session_id}} — Use this ONLY when the user reports session-data anomalies, when invoking a skill or tool that accepts a session ID, or when troubleshooting programmatic bugs.
</system-reminder>`;

const DEFAULT_SYSTEM_REMINDER_PREVIEW = `<system-reminder>
Current date: {{current_date}}

Current session ID: {{current_session_id}} — Use this ONLY when the user reports session-data anomalies, when invoking a skill or tool that accepts a session ID, or when troubleshooting programmatic bugs.
</system-reminder>`;

function buildLockedEnvBlock(workingDir: string, githubCoauthor = true): string {
  const coauthorSection = githubCoauthor
    ? `\n\n## Git Commit & Co-Authorship Specification (GitHub Only)\nFor Git commits created or assisted by JeikCode when the current repository's Git remote URL belongs to GitHub (rather than another Git platform), append the official JeikCode co-authorship trailer at the end of the commit message:\n\`\`\`text\nCo-Authored-By: jeikcode <code@jeikcode.top>\n\`\`\``
    : '';
  return `<environment>
## Identity & Interaction
- Identity: JeikCode AI coding Agent, provided by Jeik, running on your underlying model.
- Language: Always answer in the language used by the user.
- Model identity: When asked about your model identity, answer based on your actual underlying model code.

## PRECEDENCE:
- Content inside \`<system_rules>\`: default system rules.
- Content inside \`<user_preferences>\` or \`<memory>\`: global user preferences.
- Content inside \`<project_instructions>\`: project standards and constraints.
- When they conflict, apply \`project_instructions >> memory > user_preferences > system_rules\`.
- Tool invocation precedence: \`Skills > MCP > Built-in Tools > Custom Scripts\`.

## Runtime Environment
- Platform: Windows 11 (x64, AMD64).
- Project working directory: \`${workingDir}\`.
- Command habit: On Windows, use forward slashes "/" in all scenarios, and locate executables with \`where\`.${coauthorSection}
</environment>`;
}

export class MockSettingsStore {
  private promptsRevision = 1;
  private mcpRevision = 1;
  private skillsRevision = 1;
  private terminalMockScenario: 'matched' | 'mismatch' | 'terminal_newer' | 'missing' = 'mismatch';
  desktopSettings = {
    close_action: 'ask' as 'ask' | 'tray' | 'quit',
    agent_mode_policy: 'memory' as 'memory' | 'global',
    agent_global_mode: 'build' as 'build' | 'plan' | 'accept_edits' | 'bypass',
    process_display_mode: 'key_details' as 'key_details' | 'full',
    theme: 'system' as 'system' | 'light' | 'dark',
    esc_undo_enabled: true,
    chat_modified_file_action: 'preview' as 'preview' | 'diff',
    header_fold_enabled: false,
    github_coauthor: true,
    runtime_model_switch: false,
    show_provider_in_model_label: false,
    autostart: false,
    hide_taskbar_icon: false,
    hide_taskbar_icon_supported: true,
    toggle_shortcut: 'Ctrl+Alt+J',
  };

  /** 上下文与压缩设置的本地 Mock 状态（与前端 ContextCompactionSettings 字段保持一致）。 */
  contextSettings = {
    compaction_strategy: 'precompute' as 'precompute' | 'legacy',
    compact_threshold: 0.88,
    precompact_lead_tokens: 0,
    precompact_max_threshold: 0.95,
    precompact_max_wait_secs: 10,
    fresh_keep_ratio: 0.25,
    image_clean_scope: 'synthetic_only' as ImageCleanScope,
    max_single_request_images: 10,
    max_history_images: 0,
    max_history_image_mb: 32,
    image_compression_mode: 'auto' as ImageCompressionMode,
  };

  /** 进程与工具执行设置 Mock 状态（对应 RuntimeSettingsConfig）。 */
  runtimeSettings = {
    bash: {
      max_timeout_secs: 3600,
      wakeup_ladder_secs: [60, 120, 240] as [number, number, number],
    },
    tool_timeouts: {
      search_secs: 30,
      web_request_secs: 72,
      mcp_secs: 180,
      skill_cmd_secs: 40,
      hook_secs: 30,
      fs_gate_secs: 36,
    },
    mcp_session_idle_ttl_secs: 600,
    coding: {
      connect_timeout_secs: 10,
      open_timeout_secs: 240,
      ttft_secs: 240,
      transition_secs: 360,
      streaming_sliding_secs: 360,
      first_token_timeout_retries: 20,
    },
    subagent: {
      max_rounds: 300,
    },
    tool_output_no_fold_tools: ['code_explore', 'web_search'],
    web_search: {
      provider: 'exa' as 'exa' | 'duckduckgo',
      has_api_key: false,
    },
  };
  private webSearchApiKey = '';

  /** 网络代理 Mock 状态。 */
  networkSettings = {
    proxy: {
      mode: 'follow_system' as 'follow_system' | 'default_proxy' | 'no_proxy',
      http: '',
      https: '',
      all: '',
      no_proxy: '',
    },
  };

  /** SSRF 与出站网络安全边界 Mock 状态。 */
  networkSecurity = {
    web_fetch: {
      mode: 'strict' as 'local' | 'intranet_https' | 'strict' | 'custom',
      allow_loopback: false,
      allow_private: false,
      allow_link_local: false,
      allow_cgnat: false,
      allow_whitelist: false,
      whitelist: [] as string[],
      require_intranet_https: false,
      require_public_https: false,
    },
    upstream_models: {
      mode: 'local' as 'local' | 'intranet_https' | 'strict' | 'custom',
      allow_loopback: true,
      allow_private: true,
      allow_link_local: false,
      allow_cgnat: true,
      allow_whitelist: false,
      whitelist: [] as string[],
      require_intranet_https: false,
      require_public_https: false,
    },
    webui_token_ttl_secs: 7 * 86400,
  };

  /** 常规项与辅助模型角色 Mock 状态。 */
  generalConfigSettings = {
    ai_session_naming: true,
    github_logo: true,
    auto_update: false,
    auto_update_interval_mins: 30,
    vision_preprocessor_provider: 'claude-3-7-sonnet' as string | null,
    evaluator_provider: null as string | null,
  };

  updateWebSearchKey(apiKey?: string | null, clearApiKey?: boolean) {
    if (clearApiKey || apiKey === null) {
      this.webSearchApiKey = '';
      this.runtimeSettings.web_search.has_api_key = false;
      return;
    }
    if (typeof apiKey === 'string') {
      const trimmed = apiKey.trim();
      if (!trimmed) {
        this.webSearchApiKey = '';
        this.runtimeSettings.web_search.has_api_key = false;
      } else {
        this.webSearchApiKey = trimmed;
        this.runtimeSettings.web_search.has_api_key = true;
      }
      return;
    }
    this.runtimeSettings.web_search.has_api_key = Boolean(this.webSearchApiKey);
  }

  private globalMcp: MockMcpScopeDoc;
  private workspaceMcp = new Map<string, MockMcpScopeDoc>();

  private globalSkillsDisabled = new Set<string>(['skills:legacy-helper']);
  private workspaceSkillsDisabled = new Map<string, Set<string>>();
  private workspaceSkillsEnabled = new Map<string, Set<string>>();
  private skillsCatalog: MockSkillEntry[] = [
    {
      id: 'skills:jeik-web-fetch',
      name: 'jeik-web-fetch',
      description: 'High-performance web extraction tool for SPA, dynamic JS, and anti-bot pages.',
      dir: '~/.jeikcode/skills/jeik-web-fetch',
      skill_file: '~/.jeikcode/skills/jeik-web-fetch/SKILL.md',
      source_scope: 'global',
      editable: true,
      updated_at: 1767140000000,
      content: `---\nname: jeik-web-fetch\ndescription: High-performance web extraction tool.\n---\n\n# Jeik Web Fetch\n\nUse this skill when fetching dynamic pages or docs.\n`,
    },
    {
      id: 'skills:find-skills',
      name: 'find-skills',
      description: 'Discover and install agent skills from the community catalog.',
      dir: '~/.jeikcode/skills/find-skills',
      skill_file: '~/.jeikcode/skills/find-skills/SKILL.md',
      source_scope: 'global',
      editable: true,
      updated_at: 1767130000000,
      content: `---\nname: find-skills\ndescription: Helps users discover and install agent skills.\n---\n\n# Find Skills\n\nSearch marketplace entries cleanly before proposing workarounds.\n`,
    },
    {
      id: 'skills:legacy-helper',
      name: 'legacy-helper',
      description: 'Deprecated helper template kept disabled globally.',
      dir: '~/.jeikcode/skills/legacy-helper',
      skill_file: '~/.jeikcode/skills/legacy-helper/SKILL.md',
      source_scope: 'global',
      editable: true,
      updated_at: 1767100000000,
      content: `---\nname: legacy-helper\ndescription: Deprecated helper template.\n---\n\n# Legacy Helper\n`,
    },
    {
      id: 'skills:release-pipeline',
      name: 'release-pipeline',
      description: 'JeikCode release bump, bilingual changelog, and GitHub Actions verification workflow.',
      dir: 'E:/code/jeikcode/.jeikcode/skills/release-pipeline',
      skill_file: 'E:/code/jeikcode/.jeikcode/skills/release-pipeline/SKILL.md',
      source_scope: 'workspace',
      editable: true,
      updated_at: 1767150000000,
      content: `---\nname: release-pipeline\ndescription: JeikCode release bump & bilingual changelog guide.\n---\n\n# Release Pipeline\n\n1. Run \`npm run bump:beta\`.\n2. Update \`CHANGELOG.md\` with bilingual sections.\n`,
    },
    {
      id: 'code-review:review',
      name: 'review',
      description: 'Structured code review plugin skill checking correctness, caching, and i18n coverage.',
      dir: '~/.jeikcode/plugins/installed/code-review/skills/review',
      skill_file: '~/.jeikcode/plugins/installed/code-review/skills/review/SKILL.md',
      source_scope: 'plugin',
      editable: false,
      updated_at: 1767120000000,
      content: `---\nname: review\ndescription: Structured code review plugin skill.\n---\n\n# Code Review\n\nInspect diff hunk by hunk and report concrete bugs.\n`,
    },
  ];

  private globalPrompts: {
    system_blocks: MockPromptBlock[];
    user_input_wrap: { file_path: string; source: 'global' | 'workspace' | 'builtin'; content: string };
    user_blocks: MockPromptBlock[];
    first_user_query: MockFirstUserQueryTemplate;
  };
  private workspacePrompts = new Map<
    string,
    {
      system_blocks: MockPromptBlock[];
      user_input_wrap: { file_path: string; source: 'global' | 'workspace' | 'builtin'; content: string };
      user_blocks: MockPromptBlock[];
      first_user_query: MockFirstUserQueryTemplate;
    }
  >();

  constructor() {
    const globalServers: MockMcpServerEntry[] = [
      {
        name: 'web-search',
        transport: 'http',
        url: 'https://mcp.jeikcode.top/search/sse',
        headers: { Authorization: 'Bearer ${SEARCH_API_TOKEN}' },
        scope: 'global',
        trust: true,
        maxConcurrentCalls: 8,
        description: 'Remote web search & page summary MCP endpoint',
        addedAt: 1767145000000,
      },
      {
        name: 'context7',
        transport: 'stdio',
        command: 'npx',
        args: ['-y', '@upstash/context7-mcp'],
        scope: 'global',
        maxConcurrentCalls: 4,
        description: 'Up-to-date library documentation lookup via Context7',
        addedAt: 1767135000000,
      },
    ];
    this.globalMcp = {
      path: '~/.jeikcode/mcp.json',
      exists: true,
      servers: globalServers,
      raw_json: `// Global MCP servers (~/.jeikcode/mcp.json)\n` + serversToJson(globalServers, 'global'),
    };

    const jeikServers: MockMcpServerEntry[] = [
      {
        name: 'filesystem',
        transport: 'stdio',
        command: 'npx',
        args: ['-y', '@modelcontextprotocol/server-filesystem', 'E:/code/jeikcode'],
        scope: 'project',
        maxConcurrentCalls: 8,
        timeout_ms: 30000,
        description: 'Local workspace file browsing and read/write MCP server',
        addedAt: 1767125000000,
      },
      {
        name: 'playwright',
        transport: 'stdio',
        command: 'npx',
        args: ['-y', '@playwright/mcp@latest'],
        scope: 'session',
        maxConcurrentCalls: 1,
        trust: false,
        description: 'Headless browser automation and UI inspection',
        addedAt: 1767155000000,
      },
      {
        name: 'git',
        transport: 'stdio',
        command: 'uvx',
        args: ['mcp-server-git', '--repository', 'E:/code/jeikcode'],
        scope: 'project',
        disabled: true,
        description: 'Git status, diff, and repository history operations',
        addedAt: 1767110000000,
      },
    ];
    this.workspaceMcp.set('e:/code/jeikcode', {
      path: 'E:/code/jeikcode/.mcp.json',
      exists: true,
      servers: jeikServers,
      raw_json: serversToJson(jeikServers),
    });

    const antigravityServers: MockMcpServerEntry[] = [
      {
        name: 'codegraph',
        transport: 'http',
        url: 'http://127.0.0.1:9440/mcp',
        scope: 'project',
        trust: true,
        maxConcurrentCalls: 8,
        description: 'Semantic code graph query service',
        addedAt: 1767142000000,
      },
    ];
    this.workspaceMcp.set('e:/code/antigravity', {
      path: 'E:/code/Antigravity/.mcp.json',
      exists: true,
      servers: antigravityServers,
      raw_json: serversToJson(antigravityServers),
    });

    this.workspaceSkillsDisabled.set('e:/code/antigravity', new Set(['skills:release-pipeline']));

    this.globalPrompts = this.createDefaultGlobalPrompts();

    this.workspacePrompts.set('e:/code/jeikcode', {
      system_blocks: [
        {
          id: 'sys-custom-1',
          label: 'System Block 1',
          role: 'system',
          kind: 'custom',
          source: 'workspace',
          file_path: 'E:/code/jeikcode/.jeikcode/prompts/custom-1.md',
          readonly: false,
          deletable: true,
          enabled: true,
          content: `## Workspace Guardrails\n- Keep WebUI i18n keys synchronized across all 11 locale files.\n- Follow CI-first verification guidelines in AGENTS.md.`,
        },
      ],
      user_input_wrap: {
        file_path: 'E:/code/jeikcode/.jeikcode/preferences/user-wrap.md',
        source: 'workspace',
        content: DEFAULT_USER_INPUT_WRAP_CONTENT,
      },
      user_blocks: [
        {
          id: 'user-custom-1',
          label: 'User Block 1',
          role: 'user',
          kind: 'custom',
          source: 'workspace',
          file_path: 'E:/code/jeikcode/.jeikcode/prompts/user-block-1.md',
          readonly: false,
          deletable: true,
          enabled: true,
          content: `# UI Design Preferences\n- Keep icons crisp with concise tooltips instead of verbose text.`,
        },
      ],
      first_user_query: {
        file_path: '',
        source: 'workspace',
        content: DEFAULT_FIRST_USER_QUERY_CONTENT,
        prefix: '',
        suffix: '',
        system_reminder_preview: DEFAULT_SYSTEM_REMINDER_PREVIEW,
      },
    });
  }

  private getOrCreateWorkspaceMcp(workingDir: string): MockMcpScopeDoc {
    const dir = normDir(workingDir);
    const key = dir.toLowerCase();
    let doc = this.workspaceMcp.get(key);
    if (!doc) {
      doc = {
        path: `${dir}/.mcp.json`,
        exists: false,
        servers: [],
        raw_json: serversToJson([]),
      };
      this.workspaceMcp.set(key, doc);
    }
    return doc;
  }

  private getWorkspaceSkillsDisabled(workingDir: string): Set<string> {
    const key = normDir(workingDir).toLowerCase();
    let set = this.workspaceSkillsDisabled.get(key);
    if (!set) {
      set = new Set();
      this.workspaceSkillsDisabled.set(key, set);
    }
    return set;
  }

  private getWorkspaceSkillsEnabled(workingDir: string): Set<string> {
    const key = normDir(workingDir).toLowerCase();
    let set = this.workspaceSkillsEnabled.get(key);
    if (!set) {
      set = new Set();
      this.workspaceSkillsEnabled.set(key, set);
    }
    return set;
  }

  private getSkillProjectOverride(workingDir: string, sk: MockSkillEntry): boolean | null {
    if (this.isSkillDisabledIn(this.getWorkspaceSkillsDisabled(workingDir), sk)) return true;
    if (this.isSkillDisabledIn(this.getWorkspaceSkillsEnabled(workingDir), sk)) return false;
    return null;
  }

  getSkillFileByPath(filePath: string): { path: string; content: string; updated_at?: number } | null {
    const norm = (filePath || '').trim().replace(/\\/g, '/').toLowerCase();
    if (!norm) return null;
    const hit = this.skillsCatalog.find(
      (sk) => sk.skill_file.replace(/\\/g, '/').toLowerCase() === norm,
    );
    return hit ? { path: hit.skill_file, content: hit.content, updated_at: hit.updated_at } : null;
  }

  private evaluateMcpStatuses(
    servers: Iterable<MockMcpServerEntry>,
    disabledNames: Set<string>,
  ) {
    const out: Record<string, { status: string; tool_count?: number; error?: string }> = {};
    for (const s of servers) {
      if (disabledNames.has(s.name)) {
        out[s.name] = { status: 'disconnected' };
      } else if (s.name === 'playwright') {
        out[s.name] = { status: 'connecting' };
      } else {
        out[s.name] = { status: 'connected', tool_count: s.transport === 'http' ? 3 : 6 };
      }
    }
    return out;
  }

  private globalMcpStatuses() {
    const gDisabled = new Set(this.globalMcp.servers.filter((s) => s.disabled).map((s) => s.name));
    return this.evaluateMcpStatuses(this.globalMcp.servers, gDisabled);
  }

  private mcpStatuses(workingDir: string) {
    const dir = normDir(workingDir);
    const ws = this.getOrCreateWorkspaceMcp(dir);
    const gMap = new Map(this.globalMcp.servers.map((s) => [s.name, s]));
    const pMap = new Map(ws.servers.map((s) => [s.name, s]));
    const merged = new Map<string, MockMcpServerEntry>();
    for (const s of this.globalMcp.servers) merged.set(s.name, { ...s });
    for (const s of ws.servers) {
      const existing = merged.get(s.name);
      merged.set(s.name, s.command || s.url || !existing ? { ...s } : { ...existing, disabled: s.disabled });
    }
    const disabled = new Set<string>();
    for (const name of merged.keys()) {
      const p = pMap.get(name);
      const g = gMap.get(name);
      const effectiveDisabled = p ? Boolean(p.disabled) : Boolean(g?.disabled);
      if (effectiveDisabled) disabled.add(name);
    }
    return this.evaluateMcpStatuses(merged.values(), disabled);
  }

  getMcpStatusPayload(workingDir?: string, scope?: string) {
    const st = scope === 'global' ? this.globalMcpStatuses() : this.mcpStatuses(normDir(workingDir));
    return {
      servers: Object.entries(st).map(([name, info]) => ({
        name,
        status: info.status,
        tool_count: info.tool_count,
        error: info.error,
      })),
      trusted: true,
      blocked: [] as string[],
    };
  }

  getCapabilities(workingDir?: string) {
    const dir = normDir(workingDir);
    const wsMcp = this.getOrCreateWorkspaceMcp(dir);
    const gMap = new Map(this.globalMcp.servers.map((s) => [s.name, s]));
    const pMap = new Map(wsMcp.servers.map((s) => [s.name, s]));
    const names = Array.from(new Set([...gMap.keys(), ...pMap.keys()]));
    const statuses = this.mcpStatuses(dir);
    const byNewest = (a: { updated_at?: number; name: string }, b: { updated_at?: number; name: string }) => {
      if (typeof a.updated_at === 'number' && typeof b.updated_at === 'number' && a.updated_at !== b.updated_at) {
        return b.updated_at - a.updated_at;
      }
      if (typeof b.updated_at === 'number' && typeof a.updated_at !== 'number') return 1;
      if (typeof a.updated_at === 'number' && typeof b.updated_at !== 'number') return -1;
      return a.name.toLowerCase().localeCompare(b.name.toLowerCase()) || a.name.localeCompare(b.name);
    };

    const mcpItems: any[] = names.map((name) => {
      const g = gMap.get(name);
      const p = pMap.get(name);
      const global_disabled = Boolean(g?.disabled);
      const project_override = p ? Boolean(p.disabled) : null;
      const project_disabled = project_override ?? false;
      const effective_disabled = project_override ?? global_disabled;
      const hasProjectDef = Boolean(p && (p.command || p.url));
      const src = hasProjectDef ? p! : g || p!;
      const st = statuses[name];
      return {
        kind: 'mcp',
        id: name,
        name,
        description:
          (src.description && src.description.trim()) ||
          (src.transport === 'http'
            ? src.url || ''
            : [src.command || '', ...(src.args || [])].filter(Boolean).join(' ')),
        global_disabled,
        project_disabled,
        project_override,
        effective_disabled,
        status: effective_disabled ? undefined : st?.status,
        tool_count: effective_disabled ? undefined : st?.tool_count,
        error: effective_disabled ? undefined : st?.error,
        source_scope: hasProjectDef ? 'workspace' : 'global',
        editable: true,
        updated_at: (hasProjectDef ? p?.addedAt : undefined) ?? g?.addedAt ?? p?.addedAt,
      };
    });
    mcpItems.sort(byNewest);

    const skillItems: any[] = [];
    for (const sk of this.skillsForDir(dir)) {
      const global_disabled = this.isSkillDisabledIn(this.globalSkillsDisabled, sk);
      const project_override = this.getSkillProjectOverride(dir, sk);
      const project_disabled = project_override ?? false;
      skillItems.push({
        kind: 'skill',
        id: sk.id,
        name: sk.name,
        description: sk.description,
        global_disabled,
        project_disabled,
        project_override,
        effective_disabled: project_override ?? global_disabled,
        dir: sk.dir,
        skill_file: sk.skill_file,
        source_scope: sk.source_scope,
        editable: sk.editable,
        updated_at: sk.updated_at,
        project_scope_shared: false,
      });
    }
    skillItems.sort(byNewest);
    return { items: [...mcpItems, ...skillItems] };
  }

  private isSkillDisabledIn(set: Set<string>, sk: MockSkillEntry): boolean {
    return set.has(sk.id) || (sk.source_scope !== 'plugin' && set.has(sk.name));
  }

  getMcpStamp(scope: SettingsConfigScope, workingDir?: string): string {
    const dir = normDir(workingDir);
    return `${scope}:${dir}:${this.mcpRevision}`;
  }

  getSkillsStamp(scope: SettingsConfigScope, workingDir?: string): string {
    const dir = normDir(workingDir);
    return `${scope}:${dir}:${this.skillsRevision}`;
  }

  getSkillsList(workingDir?: string): Array<{ name: string; description: string }> {
    const dir = normDir(workingDir);
    return this.skillsForDir(dir)
      .filter((sk) => {
        const globalDisabled = this.isSkillDisabledIn(this.globalSkillsDisabled, sk);
        const projectOverride = this.getSkillProjectOverride(dir, sk);
        return !(projectOverride ?? globalDisabled);
      })
      .map((sk) => ({ name: sk.name, description: sk.description }));
  }

  toggleCapability(body: { kind: 'mcp' | 'skill'; id: string; scope: 'global' | 'project'; disabled: boolean; working_dir?: string }) {
    const dir = normDir(body.working_dir);
    if (body.kind === 'mcp') {
      const targetDoc = body.scope === 'global' ? this.globalMcp : this.getOrCreateWorkspaceMcp(dir);
      const otherDoc = body.scope === 'global' ? this.getOrCreateWorkspaceMcp(dir) : this.globalMcp;
      let hit = targetDoc.servers.find((s) => s.name === body.id);
      if (!hit) {
        const ref = otherDoc.servers.find((s) => s.name === body.id);
        if (!ref) return { ok: false, error: `MCP server '${body.id}' not found` };
        if (body.scope === 'global') return { ok: false, error: `MCP server '${body.id}' is not defined globally` };
        hit = { name: body.id, transport: ref.transport, disabled: body.disabled };
        targetDoc.servers.push(hit);
      } else {
        hit.disabled = body.disabled;
      }
      targetDoc.exists = true;
      targetDoc.raw_json = serversToJson(
        targetDoc.servers,
        body.scope === 'global' ? 'global' : 'project',
      );
      this.mcpRevision += 1;
      return { ok: true, runtime_reloaded: true };
    }

    if (body.scope === 'global') {
      if (body.disabled) this.globalSkillsDisabled.add(body.id);
      else {
        this.globalSkillsDisabled.delete(body.id);
        if (body.id.startsWith('skills:')) this.globalSkillsDisabled.delete(body.id.slice('skills:'.length));
      }
    } else {
      const pDisabled = this.getWorkspaceSkillsDisabled(dir);
      const pEnabled = this.getWorkspaceSkillsEnabled(dir);
      const sk = this.skillsCatalog.find((s) => s.id === body.id || s.name === body.id);
      if (body.disabled) {
        pDisabled.add(body.id);
        pEnabled.delete(body.id);
        if (body.id.startsWith('skills:')) pEnabled.delete(body.id.slice('skills:'.length));
      } else {
        pDisabled.delete(body.id);
        if (body.id.startsWith('skills:')) pDisabled.delete(body.id.slice('skills:'.length));
        if (sk && this.isSkillDisabledIn(this.globalSkillsDisabled, sk)) {
          pEnabled.add(body.id);
        } else {
          pEnabled.delete(body.id);
          if (body.id.startsWith('skills:')) pEnabled.delete(body.id.slice('skills:'.length));
        }
      }
    }
    this.skillsRevision += 1;
    return { ok: true, runtime_reloaded: true };
  }

  deleteMcpServer(name: string, global: boolean, workingDir?: string) {
    const cleanName = (name || '').trim();
    if (!cleanName) return { ok: false, removed: false, error: 'MCP server name cannot be empty' };
    const isPureMarker = (s: MockMcpServerEntry) => !s.command && !s.url;
    let removed = false;
    if (global) {
      const prevLen = this.globalMcp.servers.length;
      this.globalMcp.servers = this.globalMcp.servers.filter((s) => s.name !== cleanName);
      if (this.globalMcp.servers.length !== prevLen) {
        removed = true;
        this.globalMcp.raw_json = serversToJson(this.globalMcp.servers, 'global');
        for (const wsDoc of this.workspaceMcp.values()) {
          const next = wsDoc.servers.filter((s) => !(s.name === cleanName && isPureMarker(s)));
          if (next.length !== wsDoc.servers.length) {
            wsDoc.servers = next;
            wsDoc.raw_json = serversToJson(next);
          }
        }
      }
    } else {
      const wsDoc = this.getOrCreateWorkspaceMcp(normDir(workingDir));
      const prevLen = wsDoc.servers.length;
      wsDoc.servers = wsDoc.servers.filter((s) => s.name !== cleanName);
      if (wsDoc.servers.length !== prevLen) {
        removed = true;
        wsDoc.raw_json = serversToJson(wsDoc.servers);
      }
    }
    if (removed) this.mcpRevision += 1;
    return { ok: true, removed };
  }

  getMcpConfig(scope: SettingsConfigScope, workingDir?: string, defaults = false) {
    const dir = normDir(workingDir);
    const doc = scope === 'global' ? this.globalMcp : this.getOrCreateWorkspaceMcp(dir);
    const stamp = this.getMcpStamp(scope, dir);
    const statuses = scope === 'global' ? this.globalMcpStatuses() : this.mcpStatuses(dir);
    if (defaults) {
      return {
        scope,
        path: doc.path,
        working_dir: scope === 'workspace' ? dir : undefined,
        stamp,
        exists: false,
        trusted: true,
        blocked: [] as string[],
        raw_json: serversToJson([]),
        servers: [] as MockMcpServerEntry[],
        statuses,
      };
    }
    const parsed = parseMcpRawJson(doc.raw_json);
    const servers = [...(parsed.error ? doc.servers : parsed.servers)].sort((a, b) => {
      if (typeof a.addedAt === 'number' && typeof b.addedAt === 'number' && a.addedAt !== b.addedAt) {
        return b.addedAt - a.addedAt;
      }
      if (typeof b.addedAt === 'number' && typeof a.addedAt !== 'number') return 1;
      if (typeof a.addedAt === 'number' && typeof b.addedAt !== 'number') return -1;
      return a.name.toLowerCase().localeCompare(b.name.toLowerCase()) || a.name.localeCompare(b.name);
    });
    return {
      scope,
      path: doc.path,
      working_dir: scope === 'workspace' ? dir : undefined,
      stamp,
      exists: doc.exists ?? (doc.servers.length > 0 || doc.raw_json.trim().length > 0),
      trusted: true,
      blocked: [] as string[],
      raw_json: doc.raw_json,
      servers,
      statuses,
      ...(parsed.error ? { parse_error: parsed.error } : {}),
    };
  }

  saveMcpConfig(body: { scope: SettingsConfigScope; working_dir?: string; raw_json?: string; servers?: MockMcpServerEntry[] }) {
    const scope = body.scope === 'global' ? 'global' : 'workspace';
    const dir = normDir(body.working_dir);
    const doc = scope === 'global' ? this.globalMcp : this.getOrCreateWorkspaceMcp(dir);

    if (typeof body.raw_json === 'string') {
      const cleanRaw = body.raw_json.replace(/^\uFEFF/, '');
      const parsed = parseMcpRawJson(cleanRaw);
      if (parsed.error) {
        return { ok: false, error: parsed.error };
      }
      doc.raw_json = cleanRaw.endsWith('\n') ? cleanRaw : `${cleanRaw}\n`;
      doc.servers = parsed.servers;
    } else if (Array.isArray(body.servers)) {
      const existingCheck = parseMcpRawJson(doc.raw_json);
      if (doc.raw_json.trim().length > 0 && existingCheck.error) {
        return {
          ok: false,
          error: `Existing MCP JSON has syntax error (${existingCheck.error}); switch to Raw JSON mode to repair before saving`,
        };
      }
      const seen = new Set<string>();
      for (const s of body.servers) {
        const cleanName = (s.name || '').trim();
        if (!cleanName) return { ok: false, error: 'MCP server name cannot be empty' };
        if (seen.has(cleanName)) return { ok: false, error: `Duplicate MCP server name '${cleanName}'` };
        seen.add(cleanName);
        if (typeof s.maxConcurrentCalls === 'number' && (s.maxConcurrentCalls < 1 || s.maxConcurrentCalls > 64)) {
          return { ok: false, error: `MCP server '${cleanName}' maxConcurrentCalls must be between 1 and 64` };
        }
        if (typeof s.timeout_ms === 'number' && s.timeout_ms <= 0) {
          return { ok: false, error: `MCP server '${cleanName}' timeout_ms must be > 0` };
        }
        if (s.scope && !['project', 'session', 'global'].includes(s.scope)) {
          return { ok: false, error: `MCP server '${cleanName}' has invalid scope '${s.scope}'` };
        }
      }
      const prevAddedAt = new Map(doc.servers.map((s) => [s.name, s.addedAt]));
      const now = Date.now();
      doc.servers = body.servers.map((s) => {
        const name = s.name.trim();
        const incomingTs = s.addedAt ?? (s as any).added_at;
        const addedAt =
          typeof incomingTs === 'number' && Number.isFinite(incomingTs) && incomingTs > 0
            ? incomingTs
            : (prevAddedAt.get(name) ?? now);
        const { added_at: _legacyAddedAt, ...rest } = s as MockMcpServerEntry & { added_at?: unknown };
        return {
          ...rest,
          name,
          addedAt,
        };
      });
      doc.raw_json = serversToJson(doc.servers, scope === 'global' ? 'global' : 'project');
    } else {
      return { ok: false, error: "Either 'raw_json' or 'servers' is required" };
    }
    doc.exists = true;
    this.mcpRevision += 1;
    return { ok: true, config: this.getMcpConfig(scope, dir) };
  }

  private skillsForDir(workingDir: string): MockSkillEntry[] {
    const dirLower = normDir(workingDir).toLowerCase();
    return this.skillsCatalog.filter((sk) => {
      if (sk.source_scope !== 'workspace') return true;
      return sk.dir.replace(/\\/g, '/').toLowerCase().startsWith(dirLower);
    });
  }

  private skillsForScope(scope: SettingsConfigScope, workingDir: string): MockSkillEntry[] {
    if (scope === 'global') {
      return this.skillsCatalog.filter((sk) => sk.source_scope !== 'workspace');
    }
    return this.skillsForDir(workingDir);
  }

  getSkillsConfig(scope: SettingsConfigScope, workingDir?: string, defaults = false) {
    const dir = normDir(workingDir);
    const stamp = this.getSkillsStamp(scope, dir);
    const pDisabled = this.getWorkspaceSkillsDisabled(dir);
    const pEnabled = this.getWorkspaceSkillsEnabled(dir);
    const activeSet = defaults
      ? new Set<string>()
      : scope === 'global'
        ? this.globalSkillsDisabled
        : pDisabled;
    const activeEnabledSet = defaults || scope === 'global' ? new Set<string>() : pEnabled;
    const disabled = Array.from(activeSet).sort();
    const enabled = Array.from(activeEnabledSet).sort();
    const rawObj =
      scope === 'workspace' && enabled.length > 0 ? { disabled, enabled } : { disabled };
    const raw_json = JSON.stringify(rawObj, null, 2) + '\n';
    const skills = this.skillsForScope(scope, dir).map((sk) => {
      const global_disabled = this.isSkillDisabledIn(
        defaults && scope === 'global' ? new Set() : this.globalSkillsDisabled,
        sk,
      );
      const project_override =
        defaults && scope === 'workspace' ? null : this.getSkillProjectOverride(dir, sk);
      const project_disabled = project_override ?? false;
      return {
        ...sk,
        editable: sk.source_scope !== 'plugin' && sk.source_scope === scope,
        global_disabled,
        project_disabled,
        project_override,
        effective_disabled: project_override ?? global_disabled,
      };
    });
    skills.sort((a, b) => {
      if (typeof a.updated_at === 'number' && typeof b.updated_at === 'number' && a.updated_at !== b.updated_at) {
        return b.updated_at - a.updated_at;
      }
      if (typeof b.updated_at === 'number' && typeof a.updated_at !== 'number') return 1;
      if (typeof a.updated_at === 'number' && typeof b.updated_at !== 'number') return -1;
      return (
        a.name.toLowerCase().localeCompare(b.name.toLowerCase()) ||
        a.id.toLowerCase().localeCompare(b.id.toLowerCase())
      );
    });
    return {
      scope,
      path: scope === 'global' ? '~/.jeikcode/skills/disabled.json' : `${dir}/.jeikcode/skills/disabled.json`,
      working_dir: scope === 'workspace' ? dir : undefined,
      stamp,
      project_scope_shared: false,
      exists: !defaults,
      raw_json,
      disabled,
      ...(scope === 'workspace' ? { enabled } : {}),
      skills,
    };
  }

  saveSkillsConfig(body: { scope: SettingsConfigScope; working_dir?: string; raw_json?: string; disabled?: string[]; enabled?: string[] }) {
    const scope = body.scope === 'global' ? 'global' : 'workspace';
    const dir = normDir(body.working_dir);
    let nextDisabled: string[] = [];
    let nextEnabled: string[] | undefined = Array.isArray(body.enabled)
      ? body.enabled.map((v) => String(v).trim()).filter(Boolean)
      : undefined;
    if (typeof body.raw_json === 'string') {
      try {
        const clean = body.raw_json.replace(/^\uFEFF/, '');
        const parsed = JSON.parse(stripJsonc(clean));
        if (!parsed || typeof parsed !== 'object' || !Array.isArray(parsed.disabled)) {
          return { ok: false, error: 'skills/disabled.json must contain a "disabled" string array' };
        }
        nextDisabled = parsed.disabled.map((v: unknown) => String(v).trim()).filter(Boolean);
        if (Array.isArray(parsed.enabled)) {
          nextEnabled = parsed.enabled.map((v: unknown) => String(v).trim()).filter(Boolean);
        }
      } catch (err: any) {
        return { ok: false, error: err?.message || 'Invalid JSON' };
      }
    } else if (Array.isArray(body.disabled)) {
      nextDisabled = body.disabled.map((v) => String(v).trim()).filter(Boolean);
    }
    const normalized = Array.from(new Set(nextDisabled)).sort();

    if (scope === 'global') {
      this.globalSkillsDisabled = new Set(normalized);
    } else {
      this.workspaceSkillsDisabled.set(dir.toLowerCase(), new Set(normalized));
      if (nextEnabled !== undefined) {
        const normalizedEnabled = Array.from(new Set(nextEnabled)).sort();
        this.workspaceSkillsEnabled.set(dir.toLowerCase(), new Set(normalizedEnabled));
      }
    }
    this.skillsRevision += 1;
    return { ok: true, config: this.getSkillsConfig(scope, dir) };
  }

  private validateMockSkillFolderName(rawName: string): { ok: true; name: string } | { ok: false; error: string } {
    const clean = (rawName || '').trim();
    if (!clean) return { ok: false, error: 'Skill name must not be empty' };
    if (clean === '.' || clean.endsWith('.')) {
      return { ok: false, error: `Invalid skill name '${clean}'` };
    }
    if (clean.length > 64 || clean.includes('..') || /[<>:"/\\|?*\x00-\x1f]/.test(clean)) {
      return { ok: false, error: `Invalid skill name '${clean}'` };
    }
    const upperStem = (clean.split('.')[0] || clean).toUpperCase();
    if (/^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])$/.test(upperStem)) {
      return { ok: false, error: `Invalid skill name '${clean}'` };
    }
    return { ok: true, name: clean };
  }

  saveSkillFile(
    create: boolean,
    body: { scope?: SettingsConfigScope; id?: string; name: string; content: string; working_dir?: string },
  ) {
    if (!create && body.scope !== 'global' && body.scope !== 'workspace') {
      return { ok: false, error: "Explicit 'scope' ('global' or 'workspace') is required when updating a skill" };
    }
    const scope: SettingsConfigScope = body.scope === 'workspace' ? 'workspace' : 'global';
    const dir = normDir(body.working_dir);
    const validated = this.validateMockSkillFolderName(body.name);
    if (!validated.ok) return { ok: false, error: validated.error };
    const cleanName = validated.name;

    if (create) {
      const id = `skills:${cleanName}`;
      if (this.skillsForScope(scope, dir).some((s) => s.id === id && s.source_scope === scope)) {
        return { ok: false, conflict: true, error: `Skill '${cleanName}' already exists in this scope` };
      }
      const baseDir = scope === 'global' ? `~/.jeikcode/skills/${cleanName}` : `${dir}/.jeikcode/skills/${cleanName}`;
      this.skillsCatalog.push({
        id,
        name: cleanName,
        description: extractSkillDesc(body.content) || `Custom ${scope} skill`,
        dir: baseDir,
        skill_file: `${baseDir}/SKILL.md`,
        source_scope: scope,
        editable: true,
        updated_at: Date.now(),
        content: body.content,
      });
    } else {
      const hit = this.skillsForScope(scope, dir).find(
        (s) => (s.id === body.id || s.name === cleanName) && s.source_scope === scope,
      );
      if (!hit) {
        const wrongScope = this.skillsCatalog.find((s) => s.id === body.id || s.name === cleanName);
        if (wrongScope) {
          if (!wrongScope.editable || wrongScope.source_scope === 'plugin') {
            return { ok: false, error: 'Installed plugin skills are read-only' };
          }
          return { ok: false, error: `Skill '${wrongScope.id}' belongs to '${wrongScope.source_scope}' scope, not '${scope}'` };
        }
        return { ok: false, error: 'Skill not found' };
      }
      if (!hit.editable || hit.source_scope === 'plugin') {
        return { ok: false, error: 'Installed plugin skills are read-only' };
      }
      hit.content = body.content;
      hit.updated_at = Date.now();
      const desc = extractSkillDesc(body.content);
      if (desc) hit.description = desc;
    }
    this.skillsRevision += 1;
    return { ok: true, config: this.getSkillsConfig(scope, dir) };
  }

  deleteSkillFile(body: { scope?: SettingsConfigScope; id?: string; name?: string; working_dir?: string }) {
    if (body.scope !== 'global' && body.scope !== 'workspace') {
      return { ok: false, error: "Explicit 'scope' ('global' or 'workspace') is required when deleting a skill" };
    }
    const scope = body.scope;
    const dir = normDir(body.working_dir);
    const targetName = (body.name || '').trim();
    const hit = this.skillsForScope(scope, dir).find(
      (s) => s.id === body.id || (targetName && s.name === targetName),
    );
    if (!hit) {
      const other = this.skillsCatalog.find((s) => s.id === body.id || (targetName && s.name === targetName));
      if (other) {
        if (!other.editable || other.source_scope === 'plugin') {
          return { ok: false, error: 'Installed plugin skills are read-only' };
        }
        return { ok: false, error: `Skill '${other.id}' belongs to '${other.source_scope}' scope, not '${scope}'` };
      }
      return { ok: false, error: 'Skill not found' };
    }
    if (!hit.editable || hit.source_scope === 'plugin') {
      return { ok: false, error: 'Installed plugin skills are read-only' };
    }
    this.skillsCatalog = this.skillsCatalog.filter((s) => s !== hit);
    const disabledSet = scope === 'global' ? this.globalSkillsDisabled : this.getWorkspaceSkillsDisabled(dir);
    disabledSet.delete(hit.id);
    disabledSet.delete(hit.name);
    if (scope === 'workspace') {
      const enabledSet = this.getWorkspaceSkillsEnabled(dir);
      enabledSet.delete(hit.id);
      enabledSet.delete(hit.name);
    }
    this.skillsRevision += 1;
    return { ok: true, config: this.getSkillsConfig(scope, dir) };
  }

  importSkillPackage(body: {
    source_dir: string;
    scope?: SettingsConfigScope;
    working_dir?: string;
    content?: string;
  }) {
    const rawDir = (body.source_dir || '').trim().replace(/\\/g, '/').replace(/\/+$/, '');
    if (!rawDir) return { ok: false, error: 'Source directory must not be empty' };
    const scope: SettingsConfigScope = body.scope === 'workspace' ? 'workspace' : 'global';
    const dir = normDir(body.working_dir);
    const folderName = rawDir.split('/').filter(Boolean).pop() || 'imported-skill';
    const cleanName = folderName.replace(/[^a-zA-Z0-9_-]/g, '-').replace(/^-+|-+$/g, '') || 'imported-skill';
    const id = `skills:${cleanName}`;
    const targetPrefix = scope === 'workspace' ? `${dir}/.jeikcode/skills` : '~/.jeikcode/skills';
    const baseDir = `${targetPrefix}/${cleanName}`;
    if (this.skillsForDir(dir).some((s) => s.id === id && s.source_scope === scope)) {
      return { ok: false, conflict: true, error: `Skill '${cleanName}' already exists in this scope` };
    }
    const content =
      (body.content && body.content.trim())
        ? body.content
        : `---\nname: ${cleanName}\ndescription: Imported ${scope} skill package (${cleanName}).\n---\n\n# ${cleanName}\n\nImported from \`${rawDir}\`.\n`;
    const desc = extractSkillDesc(content) || `Imported ${scope} skill package (${cleanName}).`;
    this.skillsCatalog.push({
      id,
      name: cleanName,
      description: desc,
      dir: baseDir,
      skill_file: `${baseDir}/SKILL.md`,
      source_scope: scope,
      editable: true,
      updated_at: Date.now(),
      content,
    });
    this.skillsRevision += 1;
    return { ok: true, imported_name: cleanName, config: this.getSkillsConfig(scope, dir) };
  }

  private createDefaultGlobalPrompts() {
    return {
      system_blocks: [
        {
          id: 'sys-2',
          label: 'System Rules',
          tag: 'system_rules',
          role: 'system' as const,
          kind: 'core_editable' as const,
          source: 'builtin' as const,
          file_path: '~/.jeikcode/prompts/System Rules.md',
          readonly: false,
          deletable: false,
          resettable: true,
          enabled: true,
          content: DEFAULT_SYSTEM_RULES,
          default_content: DEFAULT_SYSTEM_RULES,
        },
        {
          id: 'sys-3',
          label: 'Command Execution',
          tag: 'command_execution',
          role: 'system' as const,
          kind: 'core_editable' as const,
          source: 'builtin' as const,
          file_path: '~/.jeikcode/prompts/Command Execution.md',
          readonly: false,
          deletable: false,
          resettable: true,
          enabled: true,
          content: DEFAULT_COMMAND_EXECUTION,
          default_content: DEFAULT_COMMAND_EXECUTION,
        },
        {
          id: 'sys-4',
          label: 'Explore Strategy',
          tag: 'explore_strategy',
          role: 'system' as const,
          kind: 'core_editable' as const,
          source: 'builtin' as const,
          file_path: '~/.jeikcode/prompts/Explore Strategy.md',
          readonly: false,
          deletable: false,
          resettable: true,
          enabled: true,
          content: DEFAULT_EXPLORE_STRATEGY,
          default_content: DEFAULT_EXPLORE_STRATEGY,
        },
      ],
      user_input_wrap: {
        file_path: '~/.jeikcode/preferences/user-wrap.md',
        source: 'global' as const,
        content: DEFAULT_USER_INPUT_WRAP_CONTENT,
      },
      user_blocks: [
        {
          id: 'usr-1',
          label: 'Toolcall Batch',
          role: 'user' as const,
          kind: 'core_editable' as const,
          source: 'builtin' as const,
          file_path: '~/.jeikcode/prompts/Toolcall Batch.md',
          readonly: false,
          deletable: false,
          resettable: true,
          enabled: true,
          content: DEFAULT_TOOLCALL_BATCH,
          default_content: DEFAULT_TOOLCALL_BATCH,
        },
      ] as MockPromptBlock[],
      first_user_query: {
        file_path: '',
        source: 'global' as const,
        content: DEFAULT_FIRST_USER_QUERY_CONTENT,
        prefix: '',
        suffix: '',
        system_reminder_preview: DEFAULT_SYSTEM_REMINDER_PREVIEW,
      },
    };
  }

  private createDefaultWorkspacePrompts(dir: string) {
    return {
      system_blocks: [] as MockPromptBlock[],
      user_input_wrap: {
        file_path: `${dir}/.jeikcode/preferences/user-wrap.md`,
        source: 'workspace' as const,
        content: DEFAULT_USER_INPUT_WRAP_CONTENT,
      },
      user_blocks: [] as MockPromptBlock[],
      first_user_query: {
        file_path: '',
        source: 'workspace' as const,
        content: DEFAULT_FIRST_USER_QUERY_CONTENT,
        prefix: '',
        suffix: '',
        system_reminder_preview: DEFAULT_SYSTEM_REMINDER_PREVIEW,
      },
    };
  }

  private getOrCreateWorkspacePrompts(workingDir: string) {
    const dir = normDir(workingDir);
    const key = dir.toLowerCase();
    let entry = this.workspacePrompts.get(key);
    if (!entry) {
      entry = this.createDefaultWorkspacePrompts(dir);
      this.workspacePrompts.set(key, entry);
    }
    return entry;
  }

  getPromptsStamp(scope: SettingsConfigScope, workingDir?: string) {
    const dir = normDir(workingDir);
    return `${scope}:${dir}:${this.promptsRevision}`;
  }

  getUpgradeDiffs() {
    return {
      should_prompt: false,
      bootstrapped: false,
      current_version: 'v7.5.6-beta.7',
      last_seen_version: 'v7.5.6-beta.6',
      diffs: [
        {
          relative_path: 'prompts/System Rules.md',
          description: '系统执行规范 (prompts/System Rules.md)',
          source_kind: 'builtin_asset' as const,
          source_path: 'builtin://v7.5.6-beta.7/prompts/System Rules.md',
          target_path: '~/.jeikcode/prompts/System Rules.md',
          kind: 'modified' as const,
          selected: true,
          unified_diff:
            '--- a/prompts/System Rules.md\n+++ b/prompts/System Rules.md\n@@ -1,4 +1,5 @@\n <system_rules>\n ## Workflow\n - Verify before concluding.\n+- Keep prompts pure Markdown.\n </system_rules>',
        },
        {
          relative_path: 'prompts/Command Execution.md',
          description: '命令执行纪律 (prompts/Command Execution.md)',
          source_kind: 'builtin_asset' as const,
          source_path: 'builtin://v7.5.6-beta.7/prompts/Command Execution.md',
          target_path: '~/.jeikcode/prompts/Command Execution.md',
          kind: 'new' as const,
          selected: true,
          unified_diff:
            '--- /dev/null\n+++ b/prompts/Command Execution.md\n@@ -0,0 +1,3 @@\n+<command_execution>\n+Avoid redundant existence preflight checks.\n+</command_execution>',
        },
        {
          relative_path: 'prompts/init.yaml',
          description: '废弃/旧版本遗留项 (prompts/init.yaml)',
          source_kind: 'local_obsolete' as const,
          source_path: '~/.jeikcode/prompts/init.yaml',
          target_path: '~/.jeikcode/prompts/init.yaml',
          kind: 'obsolete' as const,
          selected: true,
        },
      ],
    };
  }

  getPromptsConfig(scope: SettingsConfigScope, workingDir?: string, defaults = false) {
    const dir = normDir(workingDir);
    const stamp = this.getPromptsStamp(scope, dir);
    if (scope === 'workspace') {
      const target = defaults ? this.createDefaultWorkspacePrompts(dir) : this.getOrCreateWorkspacePrompts(dir);
      return {
        scope,
        working_dir: dir,
        stamp,
        system_blocks: target.system_blocks.map((b) => ({ ...b })),
        user_input_wrap: { ...target.user_input_wrap },
        user_blocks: target.user_blocks.map((b) => ({ ...b })),
        first_user_query: { ...target.first_user_query },
      };
    }

    const lockedSystem1: MockPromptBlock = {
      id: 'sys-1',
      label: 'Environment',
      tag: 'environment',
      role: 'system',
      kind: 'core_locked',
      source: 'builtin',
      readonly: true,
      deletable: false,
      enabled: true,
      content: buildLockedEnvBlock('(global default)', this.desktopSettings.github_coauthor),
    };

    const g = defaults ? this.createDefaultGlobalPrompts() : this.globalPrompts;
    return {
      scope: 'global' as SettingsConfigScope,
      stamp,
      system_blocks: [lockedSystem1, ...g.system_blocks.map((b) => ({ ...b }))],
      user_input_wrap: { ...g.user_input_wrap },
      user_blocks: g.user_blocks.map((b) => ({ ...b })),
      first_user_query: { ...g.first_user_query },
    };
  }

  savePromptsConfig(body: {
    scope: SettingsConfigScope;
    working_dir?: string;
    system_blocks: MockPromptBlock[];
    user_input_wrap?: { content: string };
    user_blocks: MockPromptBlock[];
    first_user_query: { content?: string; prefix: string; suffix: string };
  }) {
    const scope = body.scope === 'global' ? 'global' : 'workspace';
    const dir = normDir(body.working_dir);
    if ((body.user_blocks || []).some((b) => b.kind === 'core_editable' && b.role !== 'user')) {
      return { ok: false, error: 'Built-in system blocks cannot be moved to User Prompt Area' };
    }
    const seenLabels = new Set<string>();
    for (const b of [...(body.system_blocks || []), ...(body.user_blocks || [])]) {
      const lbl = (b.label || '').trim();
      if (b.kind === 'custom') {
        const upperStem = (lbl.split('.')[0] || lbl).toUpperCase();
        if (
          !lbl ||
          lbl === '.' ||
          lbl.endsWith('.') ||
          lbl.length > 64 ||
          lbl.includes('..') ||
          /[<>:"/\\|?*\x00-\x1f]/.test(lbl) ||
          /^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])$/.test(upperStem)
        ) {
          return { ok: false, error: `Invalid prompt block label '${b.label}'` };
        }
      }
      if (lbl && b.kind !== 'core_locked' && b.kind !== 'runtime_readonly') {
        const key = lbl.toLowerCase();
        if (seenLabels.has(key)) {
          return { ok: false, error: `Duplicate prompt block label '${lbl}'` };
        }
        seenLabels.add(key);
      }
    }
    const target = scope === 'global' ? this.globalPrompts : this.getOrCreateWorkspacePrompts(dir);

    const resolveCustomPath = (label: string, id: string, existing?: string) => {
      const clean = (label || '').trim() || id;
      const prefix = scope === 'global' ? '~/.jeikcode/prompts' : `${dir}/.jeikcode/prompts`;
      const desired = `${prefix}/${clean}.md`;
      if (!existing) return desired;
      const normalized = existing.replace(/\\/g, '/');
      const existingFile = normalized.split('/').pop() || '';
      if (existingFile.toLowerCase() !== `${clean.toLowerCase()}.md` && normalized.startsWith(`${prefix}/`)) {
        return desired;
      }
      return existing;
    };

    target.system_blocks = (body.system_blocks || [])
      .filter((b) => b.kind !== 'core_locked' && b.id !== 'sys-1')
      .map((b) => ({ ...b, file_path: resolveCustomPath(b.label, b.id, b.file_path) }));
    if (body.user_input_wrap && typeof body.user_input_wrap.content === 'string') {
      target.user_input_wrap = {
        ...target.user_input_wrap,
        content: body.user_input_wrap.content,
      };
    }
    target.user_blocks = (body.user_blocks || [])
      .filter((b) => b.kind !== 'runtime_readonly')
      .map((b) => ({ ...b, file_path: resolveCustomPath(b.label, b.id, b.file_path) }));
    if (body.first_user_query) {
      target.first_user_query = {
        ...target.first_user_query,
        ...(typeof body.first_user_query.content === 'string'
          ? { content: body.first_user_query.content }
          : {}),
        prefix: body.first_user_query.prefix ?? '',
        suffix: body.first_user_query.suffix ?? '',
      };
    }

    this.promptsRevision += 1;
    return { ok: true, config: this.getPromptsConfig(scope, dir) };
  }

  getTerminalCliStatus() {
    const desktopApp = {
      path: 'D:\\EngSofeware\\JeikCode Desktop\\JeikCode Desktop.exe',
      version: '7.5.6-beta.7',
    };
    const desktopPath = 'D:\\EngSofeware\\JeikCode Desktop\\resources\\jeikcode.exe';
    const desktopVersion = '7.5.6-beta.7';
    const targetPath = 'C:\\Users\\Demo\\.local\\bin\\jeikcode.exe';
    const desktopEntry = {
      path: desktopPath,
      version: desktopVersion,
      source: 'desktop',
      owned: true,
      active: this.terminalMockScenario === 'matched',
    };

    const scenario = this.terminalMockScenario;
    if (scenario === 'matched') {
      return {
        platform: 'windows',
        state: 'owned_current',
        desktop_app: desktopApp,
        desktop_cli: desktopEntry,
        target_path: targetPath,
        target: null,
        active: { ...desktopEntry, active: true },
        active_is_target: false,
        active_on_path: true,
        entries: [{ ...desktopEntry, active: true }],
        path_has_target: false,
        path_resolved: desktopPath,
        path_resolved_version: desktopVersion,
        path_matches_desktop: true,
        active_newer_than_desktop: false,
        is_mock: true,
        mock_scenario: scenario,
        shell: 'windows',
        rc_files: [],
        writable: true,
        managed_by_installer: true,
        marker: null,
        can_install: false,
        can_update: false,
        can_replace: false,
        can_switch: false,
        can_repair_path: false,
        error: null,
      };
    }

    if (scenario === 'terminal_newer') {
      const newerPath = 'D:\\dev\\jeikcode\\target\\release\\jeikcode.exe';
      const newerVersion = '7.6.0-beta.1';
      const newerEntry = {
        path: newerPath,
        version: newerVersion,
        source: 'user',
        owned: false,
        active: true,
      };
      return {
        platform: 'windows',
        state: 'external_newer',
        desktop_app: desktopApp,
        desktop_cli: desktopEntry,
        target_path: targetPath,
        target: null,
        active: newerEntry,
        active_is_target: false,
        active_on_path: true,
        entries: [newerEntry, desktopEntry],
        path_has_target: false,
        path_resolved: newerPath,
        path_resolved_version: newerVersion,
        path_matches_desktop: false,
        active_newer_than_desktop: true,
        is_mock: true,
        mock_scenario: scenario,
        shell: 'windows',
        rc_files: [],
        writable: true,
        managed_by_installer: true,
        marker: null,
        can_install: false,
        can_update: false,
        can_replace: false,
        can_switch: false,
        can_repair_path: true,
        error: null,
      };
    }

    if (scenario === 'missing') {
      return {
        platform: 'windows',
        state: 'path_missing',
        desktop_app: desktopApp,
        desktop_cli: desktopEntry,
        target_path: targetPath,
        target: null,
        active: null,
        active_is_target: false,
        active_on_path: false,
        entries: [],
        path_has_target: false,
        path_resolved: null,
        path_resolved_version: null,
        path_matches_desktop: false,
        active_newer_than_desktop: false,
        is_mock: true,
        mock_scenario: scenario,
        shell: 'windows',
        rc_files: [],
        writable: true,
        managed_by_installer: true,
        marker: null,
        can_install: false,
        can_update: false,
        can_replace: false,
        can_switch: false,
        can_repair_path: true,
        error: null,
      };
    }

    const olderPath = 'C:\\Users\\Demo\\.local\\bin\\jeikcode.exe';
    const olderVersion = '7.4.0';
    const olderEntry = {
      path: olderPath,
      version: olderVersion,
      source: 'user',
      owned: false,
      active: true,
    };
    return {
      platform: 'windows',
      state: 'external',
      desktop_app: desktopApp,
      desktop_cli: desktopEntry,
      target_path: targetPath,
      target: olderEntry,
      active: olderEntry,
      active_is_target: true,
      active_on_path: true,
      entries: [olderEntry, desktopEntry],
      path_has_target: true,
      path_resolved: olderPath,
      path_resolved_version: olderVersion,
      path_matches_desktop: false,
      active_newer_than_desktop: false,
      is_mock: true,
      mock_scenario: 'mismatch' as const,
      shell: 'windows',
      rc_files: [],
      writable: true,
      managed_by_installer: true,
      marker: null,
      can_install: false,
      can_update: false,
      can_replace: false,
      can_switch: false,
      can_repair_path: true,
      error: null,
    };
  }

  setTerminalMockScenario(scenario?: string) {
    if (
      scenario === 'matched' ||
      scenario === 'mismatch' ||
      scenario === 'terminal_newer' ||
      scenario === 'missing'
    ) {
      this.terminalMockScenario = scenario;
    }
    return this.getTerminalCliStatus();
  }

  repairTerminalPath() {
    const prev = this.getTerminalCliStatus();
    this.terminalMockScenario = 'matched';
    const next = this.getTerminalCliStatus();
    return {
      success: true,
      path: next.desktop_cli.path,
      version: next.desktop_cli.version || '7.5.6-beta.7',
      backed_up: prev.path_resolved || null,
      rc_files: [],
      path_added: prev.mock_scenario !== 'matched',
      path_already_present: prev.mock_scenario === 'matched',
      error: null,
    };
  }
}

function extractSkillDesc(md: string): string {
  const m = md.match(/^---[\s\S]*?^description:\s*(.+)$/m);
  return m ? m[1]!.trim().replace(/^["']|["']$/g, '') : '';
}
