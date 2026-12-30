import { test } from 'node:test';
import assert from 'node:assert/strict';
import { unwrapMcpToolCall, unwrapMcpDisplayEvent, unwrapMcpHistoryMessage } from './mcpDisplay.ts';

const args = '{"tool":"mcp__rea__analyze_function","params":{"procedure":"main"}}';

test('mcp call unwraps to the real tool name and params', () => {
  assert.deepEqual(unwrapMcpToolCall('mcp_call', args), {
    name: 'mcp__rea__analyze_function',
    args: '{"procedure":"main"}',
  });
});

test('failed result retains the real tool identity', () => {
  const event = unwrapMcpDisplayEvent({
    type: 'tool_result', id: 'c1', name: 'mcp_call', arguments: args,
    output: 'server failed', success: false, duration_ms: 1,
  });
  assert.equal(event.type, 'tool_result');
  if (event.type === 'tool_result') {
    assert.equal(event.name, 'mcp__rea__analyze_function');
    assert.equal(event.arguments, '{"procedure":"main"}');
    assert.equal(event.success, false);
    assert.equal(event.output, 'server failed');
  }
});

test('history uses the same display identity and leaves other tools unchanged', () => {
  const message = unwrapMcpHistoryMessage({
    role: 'assistant', content: '', id: 'm1',
    tool_calls: [{ id: 'c1', name: 'mcp_call', arguments: args }],
  });
  assert.equal(message.tool_calls?.[0]?.name, 'mcp__rea__analyze_function');
  assert.equal(message.tool_calls?.[0]?.arguments, '{"procedure":"main"}');
});

test('approval display unwraps the real MCP tool and params', () => {
  const event = unwrapMcpDisplayEvent({
    type: 'permission_request', session_id: 's1', approval_id: 'a1', tool_name: 'mcp_call',
    reason: 'Requires approval', call_id: 'c1', arguments: { tool: 'mcp__rea__analyze_function', params: { procedure: 'main' } },
  });
  assert.equal(event.type, 'permission_request');
  if (event.type === 'permission_request') {
    assert.equal(event.tool_name, 'mcp__rea__analyze_function');
    assert.deepEqual(event.arguments, { procedure: 'main' });
    assert.equal(event.call_id, 'c1');
  }
});

test('malformed wrapper arguments stay visible instead of disappearing', () => {
  assert.deepEqual(unwrapMcpToolCall('mcp_call', '{bad'), { name: 'mcp_call', args: '{bad' });
  assert.deepEqual(unwrapMcpToolCall('read', '{}'), { name: 'read', args: '{}' });
});
