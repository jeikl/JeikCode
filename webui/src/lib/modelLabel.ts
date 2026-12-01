import type { ModelInfo, ProviderInfo } from '../api';

/** 下拉主文案：优先展示模型 display_name，其次才是配置键（selection id）。 */
export function modelAliasLabel(m: Pick<ModelInfo, 'provider' | 'display_name'>): string {
  return m.display_name?.trim() || m.provider.trim() || 'model';
}

/** 模型管理列表主文案：优先展示 display_name，兼容旧配置直接展示 name。 */
export function providerDisplayName(p: Pick<ProviderInfo, 'name' | 'display_name'>): string {
  return p.display_name?.trim() || p.name.trim();
}

/**
 * 括号内文案：`提供商/modelId`。
 * 提供商优先用账号 id；没有账号时退回协议类型，避免括号里只剩重复别名。
 */
export function modelSourceLabel(
  m: Pick<ModelInfo, 'account' | 'model' | 'provider_type'>,
): string {
  const modelId = m.model.trim();
  const account = m.account?.trim();
  if (account && modelId) return `${account}/${modelId}`;
  if (modelId && m.provider_type?.trim()) {
    return `${m.provider_type.trim()}/${modelId}`;
  }
  return modelId;
}
