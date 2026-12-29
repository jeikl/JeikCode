import type { ModelInfo, ProviderInfo } from '../api';

/** Model labels always use the wire model id; legacy display_name is ignored. */
export function modelAliasLabel(m: Pick<ModelInfo, 'provider' | 'model' | 'display_name'>): string {
  return m.model?.trim() || m.provider.trim() || 'model';
}

/** 聊天输入栏按需显示 provider/model 选择标识 */
export function modelSelectionLabel(
  m: Pick<ModelInfo, 'provider' | 'model'>,
  showProvider: boolean,
): string {
  const label = m.model?.trim() || m.provider.trim() || 'model';
  if (!showProvider) return label;
  return m.provider.trim() || label;
}

/** Model management labels use the wire model id, never the legacy alias. */
export function providerDisplayName(p: Pick<ProviderInfo, 'name' | 'model' | 'display_name'>): string {
  return p.model?.trim() || p.name.trim();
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
