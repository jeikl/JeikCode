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

const API_VERSION_SEGMENT_RE = /^v\d+(?:\.\d+)*(?:[-_]?(?:alpha|beta|preview|rc)\d*)?$/i;

function splitLastPathSegment(baseUrl: string): string | null {
  const pathPart = baseUrl.trim().split(/[?#]/, 1)[0].replace(/\/+$/, '');
  const schemeIdx = pathPart.indexOf('://');
  const afterScheme = schemeIdx >= 0 ? pathPart.slice(schemeIdx + 3) : pathPart;
  const slashIdx = afterScheme.lastIndexOf('/');
  if (slashIdx < 0) return null;
  return afterScheme.slice(slashIdx + 1);
}

/**
 * 为 Gemini 协议规范化 Base URL：
 * - 空白输入保持空串；
 * - 含完整接口路径或查询参数时原样保留；
 * - 末段路径为 `/v1` 时自动替换为 `/v1beta`（例如 `http://127.0.0.1:3425/v1` -> `http://127.0.0.1:3425/v1beta`）；
 * - 末段路径已带其他 API 版本号（如 `/v1beta`、`/v1alpha`、`/v2`、`/v3`）时原样保留并仅去尾部斜杠；
 * - 仅填主机名或无版本号前缀时自动补齐 `/v1beta`。
 */
export function normalizeGeminiBaseUrl(baseUrl: string): string {
  const trimmed = baseUrl.trim();
  if (!trimmed) return '';
  if (
    trimmed.includes('?') ||
    trimmed.includes('#') ||
    trimmed.includes('/models/') ||
    trimmed.includes(':streamGenerateContent') ||
    trimmed.includes(':generateContent')
  ) {
    return trimmed;
  }
  const noTrailing = trimmed.replace(/\/+$/, '');
  if (!noTrailing) return '';
  const segment = splitLastPathSegment(noTrailing);
  if (segment && segment.toLowerCase() === 'v1') {
    return `${noTrailing.slice(0, -3)}/v1beta`;
  }
  if (segment && API_VERSION_SEGMENT_RE.test(segment)) {
    return noTrailing;
  }
  return `${noTrailing}/v1beta`;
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
