import type { SSEEvent, SessionMessage, ToolCallInfo } from '../api.ts';

export interface DisplayToolCall {
  name: string;
  args: string;
}

/** Display-only compatibility for older daemons that still emit the wrapper. */
export function unwrapMcpToolCall(name: string, args: string): DisplayToolCall {
  if (name !== 'mcp_call') return { name, args };
  try {
    const parsed = JSON.parse(args) as { tool?: unknown; params?: unknown };
    if (typeof parsed.tool !== 'string' || !parsed.tool.trim()) return { name, args };
    return {
      name: parsed.tool,
      args: JSON.stringify(parsed.params ?? {}),
    };
  } catch {
    return { name, args };
  }
}

export function unwrapMcpDisplayEvent(event: SSEEvent): SSEEvent {
  if (event.type === 'tool_start') {
    const rawArgs = typeof event.arguments === 'string' ? event.arguments : JSON.stringify(event.arguments ?? {});
    const tool = unwrapMcpToolCall(event.name, rawArgs);
    return tool.name === event.name ? event : { ...event, name: tool.name, arguments: JSON.parse(tool.args) };
  }
  if (event.type === 'tool_result' && event.name === 'mcp_call') {
    const tool = unwrapMcpToolCall(event.name, event.arguments ?? '{}');
    return tool.name === event.name ? event : { ...event, name: tool.name, arguments: tool.args };
  }
  if (event.type === 'permission_request') {
    const rawArgs = typeof event.arguments === 'string'
      ? event.arguments
      : JSON.stringify(event.arguments ?? {});
    const tool = unwrapMcpToolCall(event.tool_name, rawArgs);
    return tool.name === event.tool_name
      ? event
      : { ...event, tool_name: tool.name, arguments: JSON.parse(tool.args) };
  }
  return event;
}

export function unwrapMcpHistoryToolCall(call: ToolCallInfo): ToolCallInfo {
  const tool = unwrapMcpToolCall(call.name, call.arguments || call.display || '');
  if (tool.name === call.name) return call;
  return { ...call, name: tool.name, arguments: tool.args, display: tool.args };
}

export function unwrapMcpHistoryMessage(message: SessionMessage): SessionMessage {
  if (message.role !== 'assistant' || !message.tool_calls?.some((call) => call.name === 'mcp_call')) {
    return message;
  }
  return { ...message, tool_calls: message.tool_calls.map(unwrapMcpHistoryToolCall) };
}
