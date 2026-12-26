import type {
  AccountInfo,
  ConfigInfo,
  CreateOrUpdateAccountBody,
  CreateProviderBody,
  EndpointInfo,
  ProviderCatalog,
  ProviderInfo,
  ProviderSetupEndpoint,
  ProviderSetupRequest,
  ProviderSetupResult,
  UpdateProviderBody,
  UpstreamModel,
} from './src/api';
import { normalizeGeminiBaseUrl, normalizeProviderType } from './src/lib/providerProtocol.ts';

const clone = <T>(value: T): T => JSON.parse(JSON.stringify(value)) as T;

function uniqueId(base: string, exists: (id: string) => boolean): string {
  if (!exists(base)) return base;
  let index = 2;
  while (exists(`${base}-${index}`)) index += 1;
  return `${base}-${index}`;
}

function normalizeUrl(protocol: string, value: string, fullUrl = false): string {
  const trimmed = value.trim();
  if (fullUrl) return trimmed;
  return normalizeProviderType(protocol) === 'gemini' ? normalizeGeminiBaseUrl(trimmed) : trimmed;
}

/** In-memory provider catalog used only by the Vite preview server. */
export class MockProviderStore {
  private accounts: AccountInfo[] = [
    {
      id: 'google-default', provider: 'custom', type: 'gemini', protocol: 'gemini',
      default_endpoint: 'google-default-default', base_url: 'https://generativelanguage.googleapis.com/v1beta',
      has_api_key: true,
    },
    {
      id: 'anthropic-primary', provider: 'custom', type: 'anthropic', protocol: 'anthropic',
      default_endpoint: 'anthropic-primary-default', base_url: 'https://api.anthropic.com',
      has_api_key: true,
    },
    {
      id: 'openai-default', provider: 'custom', type: 'chat-completions', protocol: 'chat-completions',
      default_endpoint: 'openai-default-default', base_url: 'https://api.openai.com/v1',
      has_api_key: true,
    },
  ];

  private endpoints: EndpointInfo[] = [
    ...this.accounts.map((account) => ({
      id: account.default_endpoint!,
      account: account.id,
      protocol: account.protocol!,
      base_url: account.base_url!,
    })),
    {
      id: 'openai-default-responses',
      account: 'openai-default',
      protocol: 'responses',
      base_url: 'https://api.openai.com/v1',
    },
  ];

  private providers: ProviderInfo[] = [
    {
      name: 'gemini-2.5-pro', model: 'gemini-2.5-pro', type: 'gemini',
      base_url: 'https://generativelanguage.googleapis.com/v1beta', endpoint: 'google-default-default',
      account: 'google-default', has_api_key: true, context_window: 1000000, max_tokens: 65536,
      supports_vision: true, supports_video: true, supports_audio: true, supports_rich_media: true,
      reasoning_model: true, reasoning_effort: 'high',
      reasoning_levels: ['high', 'low', 'off', 'medium'], reasoning_history: 'include', is_default: true,
    },
    {
      name: 'claude-3-7-sonnet', model: 'claude-3-7-sonnet-20250219', type: 'anthropic',
      base_url: 'https://api.anthropic.com', endpoint: 'anthropic-primary-default',
      account: 'anthropic-primary', has_api_key: true, context_window: 200000, max_tokens: 64000,
      supports_vision: true, supports_rich_media: true,
      reasoning_model: true, reasoning_effort: 'medium',
      reasoning_levels: ['high', 'low', 'medium'], reasoning_history: 'include', is_default: false,
    },
    {
      name: 'o3-mini', model: 'o3-mini', type: 'chat-completions',
      base_url: 'https://api.openai.com/v1', endpoint: 'openai-default-default',
      account: 'openai-default', has_api_key: true, context_window: 200000, max_tokens: 100000,
      supports_vision: false, reasoning_model: true, reasoning_effort: 'high',
      reasoning_levels: ['low', 'medium', 'high'], is_default: false,
    },
    {
      name: 'openkodo/deepseek-v4.1-flash-0820-preview',
      display_name: 'openkodo/deepseek-v4.1-flash-0820-preview',
      model: 'deepseek-v4.1-flash-0820-preview', type: 'chat-completions',
      base_url: 'https://api.openai.com/v1', endpoint: 'openai-default-default',
      account: 'openai-default', has_api_key: true, context_window: 1000000, max_tokens: 65536,
      supports_vision: true, supports_audio: true,
      reasoning_model: true, reasoning_effort: 'max',
      reasoning_levels: ['max', 'high', 'low', 'xhigh', 'medium'], reasoning_history: 'include', is_default: false,
    },
  ];

  private defaultProvider = 'gemini-2.5-pro';

  catalog(): ProviderCatalog {
    return {
      providers: [{
        id: 'custom', display_name: 'Custom provider', default_protocol: 'chat-completions',
        default_base_url: null, auth_kind: 'api_key', model_source: 'manual',
      }],
      protocols: [
        { id: 'chat-completions', display_name: 'OpenAI Chat Completions', provider_type: 'openai' },
        { id: 'responses', display_name: 'OpenAI Responses', provider_type: 'responses' },
        { id: 'anthropic', display_name: 'Anthropic Messages', provider_type: 'anthropic' },
        { id: 'gemini', display_name: 'Gemini', provider_type: 'gemini' },
      ],
    };
  }

  config(): ConfigInfo {
    return {
      path: 'E:/code/jeikcode/config.toml',
      default_provider: this.defaultProvider,
      providers: clone(this.providers),
      accounts: clone(this.accounts),
      endpoints: clone(this.endpoints),
      language: 'zh-CN',
    };
  }

  models() {
    return clone(this.providers.map((provider) => ({
      provider: provider.name,
      display_name: provider.display_name,
      model: provider.model,
      provider_type: provider.type,
      account: provider.account,
      supports_vision: provider.supports_vision,
      supports_video: provider.supports_video,
      supports_audio: provider.supports_audio,
      supports_rich_media: provider.supports_rich_media,
      context_window: provider.context_window,
      max_tokens: provider.max_tokens,
      effort_applicable: provider.reasoning_model === true,
      reasoning_effort: provider.reasoning_effort,
      reasoning_levels: provider.reasoning_levels,
      reasoning_model: provider.reasoning_model,
      reasoning_history: provider.reasoning_history,
      is_default: provider.is_default,
    })));
  }

  upstreamModels(body: { account?: string; endpoint?: string; protocol?: string; base_url?: string }): UpstreamModel[] {
    const account = body.account ? this.account(body.account) : undefined;
    const endpoint = body.endpoint
      ? this.endpoint(body.endpoint)
      : account?.default_endpoint
        ? this.endpoint(account.default_endpoint)
        : undefined;
    if (endpoint?.full_url) {
      throw new Error('cannot fetch model list for a full-URL endpoint; add model IDs manually');
    }
    const protocol = normalizeProviderType(endpoint?.protocol ?? body.protocol ?? account?.protocol ?? account?.type);
    const baseUrl = endpoint?.base_url ?? body.base_url ?? account?.base_url ?? '';
    const common: UpstreamModel[] = [
      { id: 'shared-chat', name: 'Shared chat model', context_window: 128000, max_output_tokens: 8192 },
    ];
    const byProtocol: Record<string, UpstreamModel[]> = {
      'chat-completions': [
        { id: 'deepseek-v4.1-flash-0820-preview', name: 'DeepSeek V4.1 Flash', context_window: 1000000, max_output_tokens: 65536, reasoning_model: true },
        { id: 'gpt-4o-mini', name: 'GPT-4o mini', context_window: 128000, max_output_tokens: 16384, supports_vision: true },
      ],
      responses: [
        { id: 'gpt-4.1', name: 'GPT-4.1', context_window: 1047576, max_output_tokens: 32768, supports_vision: true },
        { id: 'o3-mini', name: 'o3-mini', context_window: 200000, max_output_tokens: 100000, reasoning_model: true },
      ],
      anthropic: [
        { id: 'claude-3-7-sonnet-20250219', name: 'Claude 3.7 Sonnet', context_window: 200000, max_output_tokens: 64000, reasoning_model: true, supports_vision: true },
        { id: 'claude-sonnet-4', name: 'Claude Sonnet 4', context_window: 200000, max_output_tokens: 64000, reasoning_model: true, supports_vision: true },
      ],
      gemini: [
        { id: 'gemini-2.5-pro', name: 'Gemini 2.5 Pro', context_window: 1048576, max_output_tokens: 65536, reasoning_model: true, supports_vision: true },
        { id: 'gemini-2.5-flash', name: 'Gemini 2.5 Flash', context_window: 1048576, max_output_tokens: 65536, supports_vision: true },
      ],
    };
    const urlSpecific: UpstreamModel[] = [];
    if (baseUrl.includes('a.example')) {
      urlSpecific.push({ id: 'relay-a-only', name: 'Relay A only', context_window: 128000, max_output_tokens: 8192 });
    } else if (baseUrl.includes('b.example')) {
      urlSpecific.push({ id: 'relay-b-only', name: 'Relay B only', context_window: 128000, max_output_tokens: 8192 });
    }
    return [...common, ...(byProtocol[protocol] ?? []), ...urlSpecific];
  }

  private account(id: string): AccountInfo {
    const account = this.accounts.find((entry) => entry.id === id);
    if (!account) throw new Error(`unknown account \`${id}\``);
    return account;
  }

  private endpoint(id: string): EndpointInfo {
    const endpoint = this.endpoints.find((entry) => entry.id === id);
    if (!endpoint) throw new Error(`unknown endpoint \`${id}\``);
    return endpoint;
  }

  private syncDefault(id: string): void {
    const account = this.account(id);
    const endpoint = account.default_endpoint ? this.endpoint(account.default_endpoint) : undefined;
    if (!endpoint) return;
    account.protocol = endpoint.protocol;
    account.type = endpoint.protocol;
    account.base_url = endpoint.base_url;
  }

  setup(request: ProviderSetupRequest): ProviderSetupResult {
    const requestedId = request.account.id.trim();
    if (!requestedId) throw new Error('account id is required');
    const existing = this.accounts.find((account) => account.id === requestedId);
    const accountId = existing?.id ?? uniqueId(requestedId, (id) => this.accounts.some((account) => account.id === id));
    if (!existing) {
      this.accounts.push({
        id: accountId,
        provider: request.account.provider ?? 'custom',
        type: request.account.protocol ?? 'chat-completions',
        protocol: request.account.protocol ?? 'chat-completions',
        has_api_key: Boolean(request.account.api_key),
        base_url: request.account.base_url,
        skip_tls_verify: Boolean(request.account.skip_tls_verify),
      });
    } else if (request.account.protocol) {
      existing.protocol = request.account.protocol;
      existing.type = request.account.protocol;
    }
    const account = this.account(accountId);
    if (request.account.api_key) account.has_api_key = true;
    if (request.account.base_url) account.base_url = request.account.base_url;
    if (request.account.skip_tls_verify !== undefined) account.skip_tls_verify = request.account.skip_tls_verify;

    const endpointIds: string[] = [];
    const endpointMap = new Map<string, string>();
    for (const requested of request.endpoints ?? []) {
      const endpoint = this.createEndpoint({ ...requested, account: accountId });
      endpointIds.push(endpoint.id);
      endpointMap.set(requested.id, endpoint.id);
    }
    if (!account.default_endpoint && endpointIds[0]) {
      account.default_endpoint = endpointIds[0];
      this.syncDefault(accountId);
    }

    const modelIds: string[] = [];
    for (const model of request.models ?? []) {
      const endpointId = model.endpoint ? endpointMap.get(model.endpoint) ?? model.endpoint : undefined;
      const created = this.createModel({
        name: model.name,
        model: model.model,
        account: accountId,
        endpoint: endpointId,
        type: account.protocol,
        context_window: model.context_window,
        max_tokens: model.max_tokens,
        supports_vision: model.supports_vision,
        supports_video: model.supports_video,
        supports_audio: model.supports_audio,
        supports_rich_media: model.supports_rich_media,
        reasoning_model: model.reasoning_model,
        reasoning_effort: model.reasoning_effort,
        reasoning_levels: model.reasoning_levels,
        reasoning_history: model.reasoning_history,
        thinking_enabled: model.thinking_enabled,
        thinking_budget: model.thinking_budget,
      });
      modelIds.push(created.name);
      if (request.set_default && this.defaultProvider !== created.name && modelIds.length === 1) {
        this.setDefault(created.name);
      }
    }
    return { account_id: accountId, endpoint_ids: endpointIds, model_ids: modelIds, default_model: this.defaultProvider };
  }

  upsertAccount(pathId: string | undefined, body: CreateOrUpdateAccountBody): AccountInfo {
    const rawId = pathId ?? body.id ?? '';
    if (!rawId.trim()) throw new Error('account id is required');
    let account = this.accounts.find((entry) => entry.id === rawId);
    if (!account) {
      const id = uniqueId(rawId, (candidate) => this.accounts.some((entry) => entry.id === candidate));
      account = {
        id,
        provider: body.provider ?? 'custom',
        type: body.protocol ?? body.type ?? 'chat-completions',
        protocol: body.protocol ?? body.type ?? 'chat-completions',
        has_api_key: false,
      };
      this.accounts.push(account);
    } else if (body.id && body.id !== rawId) {
      const id = body.deduplicate
        ? uniqueId(body.id, (candidate) => this.accounts.some((entry) => entry.id === candidate && entry.id !== rawId))
        : body.id;
      if (this.accounts.some((entry) => entry.id === id)) throw new Error(`account \`${id}\` already exists`);
      account.id = id;
      for (const endpoint of this.endpoints) if (endpoint.account === rawId) endpoint.account = id;
      for (const provider of this.providers) if (provider.account === rawId) provider.account = id;
    }
    if (body.provider) account.provider = body.provider;
    if (body.protocol ?? body.type) {
      account.protocol = body.protocol ?? body.type;
      account.type = account.protocol;
    }
    if (body.clear_api_key) account.has_api_key = false;
    else if (body.api_key) account.has_api_key = true;
    if (body.clear_base_url) account.base_url = undefined;
    else if (body.base_url !== undefined) account.base_url = normalizeUrl(account.protocol ?? account.type, body.base_url);
    if (body.skip_tls_verify !== undefined) account.skip_tls_verify = body.skip_tls_verify;
    if (body.default_endpoint) {
      const endpoint = this.endpoint(body.default_endpoint);
      if (endpoint.account !== account.id) throw new Error(`endpoint \`${endpoint.id}\` does not belong to account \`${account.id}\``);
      account.default_endpoint = endpoint.id;
      this.syncDefault(account.id);
    }
    return clone(account);
  }

  createEndpoint(body: ProviderSetupEndpoint & { set_default?: boolean }): EndpointInfo {
    const account = this.account(body.account);
    const id = uniqueId(body.id, (candidate) => this.endpoints.some((endpoint) => endpoint.id === candidate));
    const endpoint: EndpointInfo = {
      id,
      account: account.id,
      protocol: normalizeProviderType(body.protocol),
      base_url: normalizeUrl(body.protocol, body.base_url, Boolean(body.full_url)),
      display_name: body.display_name,
      ...(body.full_url ? { full_url: true } : {}),
    };
    if (!endpoint.base_url) throw new Error('endpoint base_url is required');
    this.endpoints.push(endpoint);
    if (body.set_default || !account.default_endpoint) {
      account.default_endpoint = id;
      this.syncDefault(account.id);
    }
    return clone(endpoint);
  }

  updateEndpoint(id: string, body: ProviderSetupEndpoint & { set_default?: boolean }): void {
    const endpoint = this.endpoint(id);
    this.account(body.account);
    if (endpoint.account !== body.account) throw new Error('cannot move an endpoint between accounts');
    endpoint.protocol = normalizeProviderType(body.protocol);
    endpoint.base_url = normalizeUrl(body.protocol, body.base_url, Boolean(body.full_url));
    endpoint.full_url = body.full_url ? true : undefined;
    endpoint.display_name = body.display_name ?? endpoint.display_name;
    const account = this.account(body.account);
    if (body.set_default) account.default_endpoint = id;
    if (account.default_endpoint === id) this.syncDefault(account.id);
    for (const provider of this.providers) {
      if (provider.endpoint === id) {
        provider.base_url = endpoint.base_url;
        provider.type = endpoint.protocol;
      }
    }
  }

  deleteEndpoint(id: string): void {
    const endpoint = this.endpoint(id);
    if (this.providers.some((provider) => provider.endpoint === id)) {
      throw new Error(`endpoint \`${id}\` is still referenced by a model`);
    }
    this.endpoints = this.endpoints.filter((entry) => entry.id !== id);
    const account = this.account(endpoint.account);
    if (account.default_endpoint === id) {
      account.default_endpoint = undefined;
      account.protocol = endpoint.protocol;
      account.type = endpoint.protocol;
      account.base_url = endpoint.base_url;
    }
  }

  createModel(body: CreateProviderBody): ProviderInfo {
    const account = this.account(body.account ?? '');
    const endpoint = body.endpoint ? this.endpoint(body.endpoint) : undefined;
    if (endpoint && endpoint.account !== account.id) throw new Error(`endpoint \`${endpoint.id}\` does not belong to account \`${account.id}\``);
    const name = body.allow_duplicate
      ? uniqueId(body.name, (candidate) => this.providers.some((provider) => provider.name === candidate))
      : body.name;
    if (this.providers.some((provider) => provider.name === name)) throw new Error(`model \`${name}\` already exists`);
    const protocol = endpoint?.protocol ?? account.protocol ?? account.type;
    const provider: ProviderInfo = {
      name,
      type: protocol,
      model: body.model,
      account: account.id,
      endpoint: endpoint?.id,
      base_url: endpoint?.base_url ?? account.base_url,
      has_api_key: account.has_api_key,
      context_window: body.context_window ?? 128000,
      max_tokens: body.max_tokens ?? undefined,
      supports_vision: body.supports_vision,
      supports_video: body.supports_video,
      supports_audio: body.supports_audio,
      supports_rich_media: body.supports_rich_media,
      reasoning_model: body.reasoning_model,
      reasoning_effort: body.reasoning_effort,
      reasoning_levels: body.reasoning_levels,
      reasoning_history: body.reasoning_history,
      thinking_enabled: body.thinking_enabled,
      thinking_type: body.thinking_type,
      thinking_budget: body.thinking_budget,
      is_default: false,
    };
    this.providers.push(provider);
    if (body.set_default) this.setDefault(name);
    return clone(provider);
  }

  updateModel(name: string, body: UpdateProviderBody): ProviderInfo {
    const provider = this.providers.find((entry) => entry.name === name);
    if (!provider) throw new Error(`model \`${name}\` not found`);
    if (body.name && body.name !== name) {
      if (this.providers.some((entry) => entry.name === body.name)) throw new Error(`model \`${body.name}\` already exists`);
      provider.name = body.name;
      if (this.defaultProvider === name) this.defaultProvider = body.name;
    }
    if (body.account) {
      const account = this.account(body.account);
      provider.account = account.id;
      provider.has_api_key = account.has_api_key;
      if (provider.endpoint && this.endpoint(provider.endpoint).account !== account.id) {
        provider.endpoint = undefined;
      }
      if (!provider.endpoint) {
        provider.base_url = account.base_url;
        provider.type = account.protocol ?? account.type;
      }
    }
    if (body.endpoint !== undefined) {
      provider.endpoint = body.endpoint ?? undefined;
      if (provider.endpoint) {
        const endpoint = this.endpoint(provider.endpoint);
        if (endpoint.account !== provider.account) throw new Error(`endpoint \`${endpoint.id}\` does not belong to account \`${provider.account}\``);
        provider.base_url = endpoint.base_url;
        provider.type = endpoint.protocol;
      }
    }
    if (body.type) provider.type = body.type;
    if (body.model !== undefined) provider.model = body.model;
    if (body.base_url !== undefined) provider.base_url = body.base_url;
    if (body.context_window !== undefined) provider.context_window = body.context_window;
    if (body.max_tokens !== undefined) provider.max_tokens = body.max_tokens ?? undefined;
    if (body.clear_supports_vision) provider.supports_vision = undefined;
    if (body.clear_supports_video) provider.supports_video = undefined;
    if (body.clear_supports_audio) provider.supports_audio = undefined;
    if (body.clear_supports_rich_media) provider.supports_rich_media = undefined;
    for (const key of [
      'supports_vision', 'supports_video', 'supports_audio', 'supports_rich_media',
      'reasoning_model', 'reasoning_effort', 'reasoning_levels',
      'reasoning_history', 'thinking_enabled', 'thinking_type', 'thinking_budget',
    ] as const) {
      if (body[key] !== undefined) provider[key] = body[key] as never;
    }
    return clone(provider);
  }

  cloneModel(name: string): ProviderInfo {
    const source = this.providers.find((entry) => entry.name === name);
    if (!source) throw new Error(`model \`${name}\` not found`);
    const accountId = source.account ?? '';
    const accountPrefix = accountId ? `${accountId}/` : '';
    const rawKey = source.display_name?.trim()
      || (accountPrefix && source.name.startsWith(accountPrefix)
        ? source.name.slice(accountPrefix.length)
        : source.model.trim() || source.name);
    const wire = source.model.trim();
    const baseDisplay = wire && rawKey.toLowerCase().startsWith(`${wire.toLowerCase()}-`)
      && /^\d+$/.test(rawKey.slice(wire.length + 1))
      ? wire
      : rawKey;
    const isTakenInAccount = (candidateDisplay: string) =>
      this.providers.some((entry) => {
        if (entry.account !== accountId) return false;
        const entryDisp = entry.display_name?.trim();
        if (entryDisp && entryDisp.toLowerCase() === candidateDisplay.toLowerCase()) return true;
        if (entry.name.toLowerCase() === candidateDisplay.toLowerCase()) return true;
        if (accountPrefix && entry.name.toLowerCase() === `${accountPrefix}${candidateDisplay}`.toLowerCase()) {
          return true;
        }
        return false;
      });
    const uniqueDisplay = uniqueId(baseDisplay, isTakenInAccount);
    const newName = uniqueId(`${accountPrefix}${uniqueDisplay}`, (candidate) =>
      this.providers.some((entry) => entry.name.toLowerCase() === candidate.toLowerCase()),
    );
    const cloned: ProviderInfo = {
      ...clone(source),
      name: newName,
      display_name: undefined,
      is_default: false,
    };
    this.providers.push(cloned);
    return clone(cloned);
  }

  deleteModel(name: string): void {
    if (!this.providers.some((provider) => provider.name === name)) throw new Error(`model \`${name}\` not found`);
    this.providers = this.providers.filter((provider) => provider.name !== name);
    if (this.defaultProvider === name) this.defaultProvider = this.providers[0]?.name ?? '';
  }

  cloneAccount(id: string): AccountInfo {
    const source = this.account(id);
    const newId = uniqueId(id, (candidate) => this.accounts.some((entry) => entry.id.toLowerCase() === candidate.toLowerCase()));

    // 按 id 排序复制端点并重映射默认端点，保持后缀顺序稳定。
    const sourceEndpoints = this.endpoints
      .filter((endpoint) => endpoint.account === id)
      .sort((a, b) => a.id.localeCompare(b.id));
    const endpointMap = new Map<string, string>();
    const oldPrefix = `${id}-`;
    for (const endpoint of sourceEndpoints) {
      const baseEndpointId = endpoint.id.startsWith(oldPrefix)
        ? `${newId}-${endpoint.id.slice(oldPrefix.length)}`
        : `${newId}-${endpoint.id}`;
      const newEndpointId = uniqueId(baseEndpointId, (candidate) =>
        this.endpoints.some((entry) => entry.id.toLowerCase() === candidate.toLowerCase()),
      );
      this.endpoints.push({
        ...clone(endpoint),
        id: newEndpointId,
        account: newId,
      });
      endpointMap.set(endpoint.id, newEndpointId);
    }

    const clonedAccount: AccountInfo = {
      ...clone(source),
      id: newId,
      default_endpoint: source.default_endpoint ? endpointMap.get(source.default_endpoint) : undefined,
    };
    this.accounts.push(clonedAccount);

    // 同步 1:1 复制该提供商下的模型，但默认标记保持关闭。
    const sourceModels = this.providers
      .filter((provider) => provider.account === id)
      .sort((a, b) => a.name.localeCompare(b.name));
    const accountPrefix = `${id}/`;
    for (const model of sourceModels) {
      const rawDisplay = model.display_name?.trim()
        || (model.name.startsWith(accountPrefix) ? model.name.slice(accountPrefix.length) : '')
        || model.model.trim()
        || model.name;
      const newName = uniqueId(`${newId}/${rawDisplay}`, (candidate) =>
        this.providers.some((entry) => entry.name.toLowerCase() === candidate.toLowerCase()),
      );
      this.providers.push({
        ...clone(model),
        name: newName,
        account: newId,
        endpoint: model.endpoint ? endpointMap.get(model.endpoint) : undefined,
        is_default: false,
      });
    }
    return clone(clonedAccount);
  }

  deleteAccount(id: string): void {
    this.account(id);
    this.accounts = this.accounts.filter((entry) => entry.id !== id);
    this.endpoints = this.endpoints.filter((endpoint) => endpoint.account !== id);
    this.providers = this.providers.filter((provider) => provider.account !== id);
    if (this.providers.some((provider) => provider.name === this.defaultProvider) === false) {
      this.defaultProvider = this.providers[0]?.name ?? '';
    }
  }

  setDefault(name: string): void {
    if (!this.providers.some((provider) => provider.name === name)) throw new Error(`model \`${name}\` not found`);
    this.defaultProvider = name;
    for (const provider of this.providers) provider.is_default = provider.name === name;
  }
}
