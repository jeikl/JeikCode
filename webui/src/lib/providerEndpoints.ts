import type { AccountInfo, EndpointInfo, ProviderInfo, UpstreamModel } from '../api';
import { normalizeProviderType } from './providerProtocol.ts';

export interface ProviderEndpointChoice {
  /** Existing endpoint id, or an empty string for the account-level URL fallback. */
  value: string;
  /** User-visible Base URL. */
  label: string;
  protocol?: string;
}

/**
 * 收集单个提供商下所有去重后的协议标识（按端点顺序保留，兼容无显式端点的旧账号）。
 */
export function collectAccountProtocols(
  account: AccountInfo | undefined,
  endpoints: EndpointInfo[],
): string[] {
  if (!account) return [];
  const seen = new Set<string>();
  const protocols: string[] = [];
  const push = (raw: string | undefined) => {
    if (!raw?.trim()) return;
    const normalized = normalizeProviderType(raw);
    if (!seen.has(normalized)) {
      seen.add(normalized);
      protocols.push(normalized);
    }
  };
  for (const endpoint of endpoints) {
    if (endpoint.account === account.id) push(endpoint.protocol);
  }
  if (protocols.length === 0) {
    push(account.protocol ?? account.type);
  }
  return protocols;
}

/**
 * 解析某个模型实际绑定的协议标识（优先取其绑定的端点协议，缺失时回退模型自身 type）。
 */
export function resolveModelProtocol(
  provider: Pick<ProviderInfo, 'type' | 'endpoint'>,
  endpoints: EndpointInfo[],
): string {
  if (provider.endpoint) {
    const matched = endpoints.find((entry) => entry.id === provider.endpoint);
    if (matched?.protocol) return normalizeProviderType(matched.protocol);
  }
  return normalizeProviderType(provider.type);
}

/**
 * 返回协议的简明人类可读名称（用于一体化端点选择器与下拉菜单）。
 */
export function formatProtocolShortLabel(protocol: string | undefined): string {
  const normalized = normalizeProviderType(protocol);
  if (normalized === 'chat-completions') return 'Chat Completions';
  if (normalized === 'responses') return 'Responses';
  if (normalized === 'anthropic') return 'Anthropic';
  if (normalized === 'gemini') return 'Gemini';
  return normalized || 'Custom';
}

/**
 * Build the model form's Base URL choices from one provider account.
 *
 * Endpoint ids remain the persistence values, while the UI only exposes URLs.
 * Protocol and URL form one endpoint, so the same URL under two protocols stays
 * as two distinct choices. Keep the provider's endpoint order; a valid current
 * selection is preserved. Legacy accounts without explicit endpoints fall back
 * to their account-level Base URL.
 */
export function buildProviderEndpointChoices(
  account: AccountInfo | undefined,
  endpoints: EndpointInfo[],
  fallbackBaseUrl?: string,
): ProviderEndpointChoice[] {
  if (!account) return [];

  const ordered = endpoints.filter((endpoint) => (
    endpoint.account === account.id && endpoint.base_url.trim()
  ));
  const choices = ordered.map((endpoint) => ({
    value: endpoint.id,
    label: endpoint.base_url.trim(),
    protocol: endpoint.protocol,
  }));
  if (choices.length > 0) return choices;

  const fallback = (account.base_url ?? fallbackBaseUrl ?? '').trim();
  return fallback
    ? [{ value: '', label: fallback, protocol: account.protocol ?? account.type }]
    : [];
}

/** Keep a valid selection, auto-pick a sole URL, otherwise use the first endpoint. */
export function resolveProviderEndpointValue(
  choices: ProviderEndpointChoice[],
  currentValue: string,
): string {
  if (choices.length === 0) return '';
  if (choices.some((choice) => choice.value === currentValue)) return currentValue;
  return choices[0]!.value;
}

export function providerModelSelectionId(accountId: string, modelId: string): string {
  return `${accountId}/${modelId.trim()}`;
}

export interface UpstreamEndpointResult {
  endpoint: EndpointInfo;
  models: UpstreamModel[];
}

export interface MergedUpstreamModel extends UpstreamModel {
  /** Endpoint id; empty only for a legacy account-level URL fallback. */
  endpoint: string;
  protocol: string;
  base_url: string;
  /** Alternate routes advertised by upstream or models.dev. */
  endpoint_candidates: Array<{
    endpoint: string;
    protocol: string;
    base_url: string;
    recommended: boolean;
  }>;
}

/** Merge endpoint catalogs by exact model id, preferring the recommended route. */
export function mergeUpstreamModelCandidates(
  results: UpstreamEndpointResult[],
): MergedUpstreamModel[] {
  const merged = new Map<string, MergedUpstreamModel>();
  for (const result of results) {
    for (const model of result.models) {
      const id = model.id.trim();
      if (!id) continue;
      const existing = merged.get(id);
      const candidate = {
        endpoint: result.endpoint.id,
        protocol: result.endpoint.protocol,
        base_url: result.endpoint.base_url,
        recommended: model.recommended_endpoint === true,
      };
      if (!existing) {
        merged.set(id, {
          ...model,
          id,
          endpoint: candidate.endpoint,
          protocol: candidate.protocol,
          base_url: candidate.base_url,
          recommended_endpoint: candidate.recommended,
          endpoint_candidates: [candidate],
        });
        continue;
      }
      if (!existing.endpoint_candidates.some((entry) => (
        entry.endpoint === candidate.endpoint
        && entry.protocol === candidate.protocol
        && entry.base_url === candidate.base_url
      ))) existing.endpoint_candidates.push(candidate);
      if (candidate.recommended && existing.recommended_endpoint !== true) {
        existing.endpoint = candidate.endpoint;
        existing.protocol = candidate.protocol;
        existing.base_url = candidate.base_url;
        existing.recommended_endpoint = true;
      }
    }
  }
  return Array.from(merged.values());
}

/**
 * 同一提供商账号下若存在多个相同 wire `model` 的配置副本，返回 `selectionName -> 序号 (1, 2, 3...)`。
 * 序号优先跟随配置键尾缀（无尾缀为 1，`-2` 为 2，`-3` 为 3），与对外兼容 API 端点严格一致。
 */
export function computeDuplicateModelBadges(
  models: readonly Pick<ProviderInfo, 'name' | 'model' | 'account'>[],
): Map<string, number> {
  const groups = new Map<string, Pick<ProviderInfo, 'name' | 'model' | 'account'>[]>();
  for (const m of models) {
    const wire = (m.model?.trim() || m.name.trim()).toLowerCase();
    const list = groups.get(wire) ?? [];
    list.push(m);
    groups.set(wire, list);
  }
  const result = new Map<string, number>();
  for (const [, group] of groups) {
    if (group.length < 2) continue;
    const used = new Set<number>();
    const pending: Pick<ProviderInfo, 'name' | 'model' | 'account'>[] = [];
    for (const m of group) {
      const accountPrefix = m.account ? `${m.account}/` : '';
      const rawKey = m.name.startsWith(accountPrefix)
        ? m.name.slice(accountPrefix.length)
        : m.name;
      const wire = m.model?.trim() || m.name.trim();
      const suffix = rawKey.toLowerCase().startsWith(`${wire.toLowerCase()}-`)
        ? rawKey.slice(wire.length + 1)
        : null;
      if (rawKey.toLowerCase() === wire.toLowerCase() && !used.has(1)) {
        used.add(1);
        result.set(m.name, 1);
      } else if (suffix && /^\d+$/.test(suffix)) {
        const parsed = Number(suffix);
        if (parsed >= 1 && !used.has(parsed)) {
          used.add(parsed);
          result.set(m.name, parsed);
        } else {
          pending.push(m);
        }
      } else {
        pending.push(m);
      }
    }
    pending.sort((a, b) => a.name.localeCompare(b.name));
    let next = 1;
    for (const m of pending) {
      while (used.has(next)) next += 1;
      used.add(next);
      result.set(m.name, next);
    }
  }
  return result;
}
