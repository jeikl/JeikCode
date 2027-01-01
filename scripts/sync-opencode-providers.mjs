#!/usr/bin/env node
// Regenerate the compact provider catalog consumed by jeikcode-config.
// Usage: node scripts/sync-opencode-providers.mjs [path/to/opencode/packages/core/src/models-dev/snapshot.txt]
import fs from 'node:fs';
import path from 'node:path';
import { gzipSync } from 'node:zlib';

const source = process.argv[2] ?? 'E:/code/opencode/packages/core/src/models-dev/snapshot.txt';
const output = path.resolve('crates/jeikcode-config/assets/provider-catalog.json');
const snapshot = JSON.parse(fs.readFileSync(source, 'utf8'));
const protocols = new Set(['chat-completions', 'responses', 'anthropic', 'gemini']);
const protocolAliases = { messages: 'anthropic', 'generate-content': 'gemini' };
const overrides = {
  commandcode: { id: 'command-code', name: 'Command Code', endpoints: [
    ['chat-completions', 'https://api.commandcode.ai/provider/v1'],
    ['responses', 'https://api.commandcode.ai/provider/v1'],
    ['anthropic', 'https://api.commandcode.ai/provider/v1'],
  ] },
  openkodo: { name: 'OpenKodo', env: ['OPENKODO_API_KEY'], doc: 'https://openkodo.ai/docs/api', endpoints: [
    ['chat-completions', 'https://api.openkodo.ai/v1'],
    ['responses', 'https://api.openkodo.ai/v1'],
    ['anthropic', 'https://api.openkodo.ai/v1'],
  ] },
  deepseek: { endpoints: [
    ['chat-completions', 'https://api.deepseek.com'],
    ['responses', 'https://api.deepseek.com'],
    ['anthropic', 'https://api.deepseek.com/anthropic/v1'],
  ] },
  xiaomi: { name: 'MiMo', endpoints: [
    ['chat-completions', 'https://api.xiaomimimo.com/v1'],
    ['responses', 'https://api.xiaomimimo.com/v1'],
    ['anthropic', 'https://api.xiaomimimo.com/anthropic/v1'],
  ] },
  'minimax-cn': { name: 'MiniMax (CN)', endpoints: [
    ['chat-completions', 'https://api.minimax.cn/v1'],
    ['responses', 'https://api.minimax.cn/v1'],
    ['anthropic', 'https://api.minimax.cn/anthropic/v1'],
  ] },
  minimax: { name: 'MiniMax', endpoints: [
    ['chat-completions', 'https://api.minimax.io/v1'],
    ['responses', 'https://api.minimax.io/v1'],
    ['anthropic', 'https://api.minimax.io/anthropic/v1'],
  ] },
  openrouter: { endpoints: [
    ['chat-completions', 'https://openrouter.ai/api/v1'],
    ['responses', 'https://openrouter.ai/api/v1'],
    ['anthropic', 'https://openrouter.ai/api/v1'],
  ] },
  stepfun: { name: 'StepFun (CN)' },
  'stepfun-ai': { name: 'StepFun' },
  'stepfun-step-plan': { name: 'StepFun Step Plan (CN)' },
  'stepfun-ai-step-plan': { name: 'StepFun Step Plan' },
};

const providers = [];
const sourceEntries = snapshot.openkodo ? Object.entries(snapshot) : [...Object.entries(snapshot), ['openkodo', null]];
for (const [sourceId, value] of sourceEntries) {
  if (sourceId === 'custom') continue;
  const override = overrides[sourceId] ?? {};
  const routes = new Map();
  if (!override.endpoints) {
    for (const model of Object.values(value.models ?? {})) {
      for (const [rawProtocol, route] of Object.entries(model.api ?? {})) {
        const protocol = protocolAliases[rawProtocol] ?? rawProtocol;
        if (!protocols.has(protocol) || typeof route?.base_url !== 'string') continue;
        if (/[{}<>]|\$\{|YOUR_|ACCOUNT_ID|PROJECT_ID|RESOURCE_NAME|GATEWAY_ID/.test(route.base_url)) continue;
        const previous = routes.get(protocol);
        if (!previous || (model.recommended_api === rawProtocol && !previous.recommended)) {
          routes.set(protocol, { protocol, base_url: route.base_url, recommended: model.recommended_api === rawProtocol });
        }
      }
    }
  }
  const endpoints = override.endpoints?.map(([protocol, base_url]) => ({ protocol, base_url }))
    ?? [...routes.values()].sort((a, b) => ['chat-completions', 'responses', 'anthropic', 'gemini'].indexOf(a.protocol) - ['chat-completions', 'responses', 'anthropic', 'gemini'].indexOf(b.protocol));
  const defaultEndpoint = endpoints.find((entry) => entry.protocol === 'chat-completions') ?? endpoints[0];
  providers.push({
    id: override.id ?? sourceId,
    name: override.name ?? value?.name ?? override.name,
    api_key_env: override.env?.[0] ?? value?.env?.[0] ?? null,
    doc: override.doc ?? value?.doc ?? '',
    default_protocol: defaultEndpoint?.protocol ?? 'chat-completions',
    default_base_url: defaultEndpoint?.base_url ?? null,
    default_endpoints: endpoints.map(({ protocol, base_url }) => ({ protocol, base_url })),
  });
}
providers.sort((a, b) => {
  const aNumeric = /^\d/.test(a.name);
  const bNumeric = /^\d/.test(b.name);
  if (aNumeric !== bNumeric) return aNumeric ? 1 : -1;
  const an = a.name.toLowerCase();
  const bn = b.name.toLowerCase();
  return an < bn ? -1 : an > bn ? 1 : a.id.localeCompare(b.id);
});
fs.mkdirSync(path.dirname(output), { recursive: true });
fs.writeFileSync(output, JSON.stringify({ source: 'https://github.com/anomalyco/opencode packages/core/src/models-dev/snapshot.txt', providers }, null, 2) + '\n');

const catalogProviders = providers;
const rustString = (value) => JSON.stringify(value);
const protocolVariant = { 'chat-completions': 'OpenAi', responses: 'Responses', anthropic: 'Anthropic', gemini: 'Gemini' };
const descriptorRust = (provider) => `ProviderDescriptor {
        id: ${rustString(provider.id)},
        display_name: ${rustString(provider.name)},
        default_protocol: ProviderType::${protocolVariant[provider.default_protocol]},
        default_base_url: ${provider.default_base_url ? `Some(${rustString(provider.default_base_url)})` : 'None'},
        default_endpoints: &[
${provider.default_endpoints.map((endpoint) => `            ProviderDefaultEndpoint { protocol: ProviderType::${protocolVariant[endpoint.protocol]}, base_url: ${rustString(endpoint.base_url)} },`).join('\n')}
        ],
        auth_kind: AuthKind::ApiKey,
        api_key_env: ${provider.api_key_env ? `Some(${rustString(provider.api_key_env)})` : 'None'},
        default_anthropic_auth_mode: ${['command-code', 'opencode', 'openkodo', 'xiaomi', 'minimax-cn', 'minimax', 'deepseek'].includes(provider.id) ? 'Some("bearer")' : 'None'},
        model_source: ${provider.default_endpoints.length ? 'ModelSource::DiscoveryApi' : 'ModelSource::Manual'},
    }`;
const rust = `// Generated by scripts/sync-opencode-providers.mjs. Do not edit by hand.
use crate::config::provider_preset::{AuthKind, ModelSource, ProviderType};
use crate::config::provider_catalog::{ProviderDefaultEndpoint, ProviderDescriptor};

pub static CATALOG_PROVIDERS: &[ProviderDescriptor] = &[
${catalogProviders.map((provider) => `    ${descriptorRust(provider)},`).join('\n')}
];
`;
fs.writeFileSync(path.resolve('crates/jeikcode-config/src/config/provider_catalog.generated.rs'), rust);

const metadata = {};
for (const [id, value] of Object.entries(snapshot)) {
  const normalizedId = id === 'commandcode' ? 'command-code' : id;
  const models = {};
  for (const [key, model] of Object.entries(value.models ?? {})) {
    if (model.type && model.type !== 'chat') continue;
    const routes = {};
    for (const [protocol, route] of Object.entries(model.api ?? {})) {
      if (!route || typeof route.base_url !== 'string' || !route.base_url) continue;
      routes[protocol] = {
        base_url: route.base_url,
        ...(route.compatibility ? { compatibility: route.compatibility } : {}),
      };
    }
    models[key] = {
      id: model.id,
      ...(model.name ? { name: model.name } : {}),
      ...(model.family ? { family: model.family } : {}),
      ...(model.release_date ? { release_date: model.release_date } : {}),
      ...(model.status ? { status: model.status } : {}),
      ...(model.limit ? { limit: model.limit } : {}),
      ...(model.modalities ? { modalities: model.modalities } : {}),
      ...(model.capabilities ? { capabilities: model.capabilities } : {}),
      ...(model.reasoning_options ? { reasoning_options: model.reasoning_options } : {}),
      ...(model.reasoning !== undefined ? { reasoning: model.reasoning } : {}),
      ...(model.tool_call !== undefined ? { tool_call: model.tool_call } : {}),
      ...(model.temperature !== undefined ? { temperature: model.temperature } : {}),
      ...(model.cost ? { cost: model.cost } : {}),
      ...(model.canonical_model_id ? { canonical_model_id: model.canonical_model_id } : {}),
      ...(Object.keys(routes).length ? { api: routes } : {}),
      ...(model.recommended_api ? { recommended_api: model.recommended_api } : {}),
    };
  }
  metadata[id] = {
    id: normalizedId,
    name: value.name,
    env: value.env ?? [],
    models,
  };
}
fs.writeFileSync(path.resolve('crates/jeikcode-config/assets/model-metadata.json.gz'), gzipSync(JSON.stringify(metadata)));

const ts = `// Generated by scripts/sync-opencode-providers.mjs. Do not edit by hand.
import type { ProviderCatalog, ProviderDescriptor } from '../api';

export const generatedProviders: ProviderDescriptor[] = ${JSON.stringify(providers.map((provider) => ({
  id: provider.id,
  display_name: provider.name,
  default_protocol: provider.default_protocol,
  default_base_url: provider.default_base_url,
  default_endpoints: provider.default_endpoints,
  auth_kind: 'api_key',
  api_key_env: provider.api_key_env,
  ...(['command-code', 'opencode', 'openkodo', 'xiaomi', 'minimax-cn', 'minimax', 'deepseek'].includes(provider.id) ? { default_anthropic_auth_mode: 'bearer' } : {}),
  model_source: provider.default_endpoints.length ? 'discovery_api' : 'manual',
})), null, 2)};

export function generatedProviderCatalog(): ProviderCatalog {
  const customProvider: ProviderDescriptor = {
    id: 'custom',
    display_name: 'custom',
    default_protocol: 'chat-completions',
    default_base_url: null,
    auth_kind: 'api_key',
    model_source: 'manual',
  };
  return {
    providers: [customProvider, ...generatedProviders],
    protocols: [
      { id: 'chat-completions', display_name: 'OpenAI Chat Completions', provider_type: 'openai' },
      { id: 'responses', display_name: 'OpenAI Responses', provider_type: 'responses' },
      { id: 'anthropic', display_name: 'Anthropic Messages', provider_type: 'anthropic' },
      { id: 'gemini', display_name: 'Gemini', provider_type: 'gemini' },
    ],
  };
}
`;
fs.writeFileSync(path.resolve('webui/src/lib/providerCatalog.generated.ts'), ts);
console.log(`Wrote ${providers.length} providers to ${output}`);
