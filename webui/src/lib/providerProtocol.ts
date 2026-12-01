/** 主流四大协议下拉选项（不显示括号，也不显示 ollama）。 */
export const PROVIDER_TYPE_OPTIONS = [
  { value: 'chat-completions', label: 'OpenAI Chat Completions' },
  { value: 'responses', label: 'OpenAI Responses' },
  { value: 'anthropic', label: 'Anthropic Messages' },
  { value: 'gemini', label: 'Gemini' },
];

/** 将历史协议字段与大小写别名统一规范化为四大标准协议标识（保留内置预设如 deepseek/ollama）。 */
export function normalizeProviderType(type: string | undefined): string {
  const t = (type || '').trim().toLowerCase();
  if (!t) return 'chat-completions';
  if (
    t === 'chat-completions' ||
    t === 'chat' ||
    t === 'chat_completions' ||
    t === 'chatcompletions' ||
    t === 'openai-chat' ||
    t === 'openai-chat-completions' ||
    t === 'openai' ||
    t === 'openai-compatible' ||
    t === 'openai-compat' ||
    t === 'openai_compat' ||
    t === 'openai_compatible' ||
    t === 'completions'
  ) {
    return 'chat-completions';
  }
  if (
    t === 'responses' ||
    t === 'responses-compatible' ||
    t === 'responses_compatible' ||
    t === 'responses-compat' ||
    t === 'openai-responses' ||
    t === 'openai_responses'
  ) {
    return 'responses';
  }
  if (
    t === 'anthropic' ||
    t === 'anthropic-compatible' ||
    t === 'anthropic_compatible' ||
    t === 'anthropic-compat' ||
    t === 'anthropic-messages' ||
    t === 'claude'
  ) {
    return 'anthropic';
  }
  if (
    t === 'gemini' ||
    t === 'gemini-compatible' ||
    t === 'gemini_compatible' ||
    t === 'gemini-compat' ||
    t === 'google-gemini' ||
    t === 'google_gemini' ||
    t === 'gemini-generatecontent'
  ) {
    return 'gemini';
  }
  return t;
}

/** 持久化时统一写入四大默认协议（chat-completions / responses / anthropic / gemini）；内置厂商预设保持不变。 */
export function toPresetProviderId(type: string | undefined): string {
  return normalizeProviderType(type);
}

/** 分组头部展示的协议小标签（兼容历史 ollama 配置）。 */
export function protocolTag(type: string | undefined): { label: string; tone: string } | null {
  const normalized = normalizeProviderType(type);
  if (normalized === 'ollama') return null;
  if (normalized === 'chat-completions') return { label: 'completions', tone: 'green' };
  if (normalized === 'responses') return { label: 'responses', tone: 'green' };
  if (normalized === 'anthropic') return { label: 'anthropic', tone: 'amber' };
  if (normalized === 'gemini') return { label: 'gemini', tone: 'blue' };
  return { label: normalized || 'custom', tone: 'neutral' };
}
