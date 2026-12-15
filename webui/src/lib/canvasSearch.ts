/**
 * 画布内搜索的内容口径（Ctrl+F）。
 *
 * 这里维护一条铁律：**计数与渲染必须同源**。
 * 搜索框显示的 `1/N` 由 [`messageSearchableFullText`] 统计，页面上能否“看见”
 * 由各渲染组件（正文 / 思考块 / 工具行 / 通知 / 子任务）决定。两边一旦用不同的
 * 字段集合，就会出现用户报的两种症状：
 *  - 计数说命中，页面上找不到（工具输出被折叠、思考块收起、命中在参数里却不高亮）；
 *  - 页面看得见，却搜不到（渲染层多渲染了一个字段）。
 *
 * 因此：新增任何参与搜索的字段，都必须同时出现在这里和对应组件的渲染里。
 */

export type SearchableTool = {
  name?: string;
  args?: string;
  output?: string;
  progress?: string;
  subtasks?: Array<{ label?: string; activity?: string; description?: string }> | null;
};

export type SearchablePart = {
  kind: string;
  text?: string;
  tool?: SearchableTool;
};

import type { SystemEventMeta } from '../api';

export type SearchableMessage = {
  parts: SearchablePart[];
  systemEvent?: SystemEventMeta;
};

/** 工具行参与搜索的全部文本：名称 / 参数 / 输出 / 进度 / 子任务。 */
export function toolSearchText(tool: SearchableTool): string {
  const pieces: string[] = [];
  if (tool.name) pieces.push(tool.name);
  if (tool.args) pieces.push(tool.args);
  if (tool.output) pieces.push(tool.output);
  if (tool.progress) pieces.push(tool.progress);
  for (const item of tool.subtasks ?? []) {
    if (item.label) pieces.push(item.label);
    if (item.activity) pieces.push(item.activity);
    if (item.description) pieces.push(item.description);
  }
  return pieces.join(' ');
}

/** 一条画布消息参与搜索的全部文本（统一小写，调用方按小写关键词比对）。 */
export function messageSearchableFullText(message: SearchableMessage): string {
  const parts: string[] = [];
  for (const part of message.parts) {
    if (part.kind === 'tool') {
      if (part.tool) parts.push(toolSearchText(part.tool));
      continue;
    }
    // text / reasoning / notice / rate_limited：渲染层都是原样（或高亮后）显示。
    if (typeof part.text === 'string' && part.text) parts.push(part.text);
  }
  if (message.systemEvent) {
    for (const task of message.systemEvent.tasks) {
      if (task.task_id) parts.push(task.task_id);
      if (task.command) parts.push(task.command);
      if (task.progress_summary) parts.push(task.progress_summary);
      if (task.error_snippet) parts.push(task.error_snippet);
    }
  }
  return parts.join(' ').toLowerCase();
}

/** 规范化关键词：空字符串表示“未在搜索”。 */
export function normalizeSearchQuery(query: string | undefined): string {
  return (query ?? '').trim().toLowerCase();
}

/** 工具行是否命中当前关键词（决定搜索时是否强制展开）。 */
export function toolMatchesSearch(tool: SearchableTool, query: string): boolean {
  const needle = normalizeSearchQuery(query);
  if (!needle) return false;
  return toolSearchText(tool).toLowerCase().includes(needle);
}

/** 折叠块（思考 / 工具）是否必须因搜索而展开。 */
export function textMatchesSearch(text: string | undefined, query: string): boolean {
  const needle = normalizeSearchQuery(query);
  if (!needle || !text) return false;
  return text.toLowerCase().includes(needle);
}

export type SearchContentPartKind =
  | 'user'
  | 'text'
  | 'reasoning'
  | 'tool_name'
  | 'tool_args'
  | 'tool_output'
  | 'tool_subtask'
  | 'notice';

export interface SearchContentMatch {
  message_id?: string;
  message_index: number;
  part_kind: SearchContentPartKind;
  tool_name?: string;
  snippet: string;
  match_start: number;
  match_len: number;
}

export interface PendingChatSearchJump {
  sessionId: string;
  query: string;
  openCtrlF: boolean;
  messageId?: string;
  messageIndex?: number;
  partKind?: SearchContentPartKind;
  seq: number;
}

export interface RawSearchableToolCall {
  id?: string;
  name?: string;
  arguments?: string;
  args?: string;
  output?: string;
  progress?: string;
  subtasks?: Array<{ label?: string; activity?: string; description?: string }> | null;
}

export interface RawSearchableMessage {
  id?: string;
  role: string;
  content?: string;
  reasoning?: string;
  internal?: boolean;
  synthetic?: boolean;
  tool_calls?: RawSearchableToolCall[];
  tool_result?: {
    call_id?: string;
    summary?: string;
  };
}

/** 从一段文本中截取含关键词上下文的摘要片段，并给出高亮偏移。 */
export function buildSearchSnippet(
  rawText: string,
  needleLower: string,
  contextBefore = 28,
  contextAfter = 52,
): { snippet: string; match_start: number; match_len: number } | null {
  if (!needleLower || !rawText) return null;
  const compact = rawText.replace(/\s+/g, ' ').trim();
  if (!compact) return null;
  const lower = compact.toLowerCase();
  const idx = lower.indexOf(needleLower);
  if (idx < 0) return null;
  const rawStart = Math.max(0, idx - contextBefore);
  const rawEnd = Math.min(compact.length, idx + needleLower.length + contextAfter);
  const prefix = rawStart > 0 ? '…' : '';
  const suffix = rawEnd < compact.length ? '…' : '';
  const slice = compact.slice(rawStart, rawEnd);
  return {
    snippet: `${prefix}${slice}${suffix}`,
    match_start: prefix.length + (idx - rawStart),
    match_len: needleLower.length,
  };
}

function collectTaskSubtaskTexts(tc: RawSearchableToolCall): string[] {
  const out: string[] = [];
  for (const st of tc.subtasks ?? []) {
    const pieces = [st.label, st.activity, st.description].filter(
      (s): s is string => typeof s === 'string' && s.trim().length > 0,
    );
    if (pieces.length > 0) out.push(pieces.join(' · '));
  }
  if (tc.name === 'task' && typeof (tc.arguments ?? tc.args) === 'string') {
    try {
      const parsed = JSON.parse((tc.arguments ?? tc.args) as string);
      if (Array.isArray(parsed?.tasks)) {
        for (const item of parsed.tasks) {
          const pieces = [item?.subagent_type, item?.description, item?.prompt].filter(
            (s): s is string => typeof s === 'string' && s.trim().length > 0,
          );
          if (pieces.length > 0) out.push(pieces.join(' · '));
        }
      }
    } catch {
      /* invalid JSON falls back to raw tool_args scan */
    }
  }
  return out;
}

/**
 * 与主画布 Ctrl+F (`messageSearchableFullText`) 同源的跨部件穿透搜索：
 * 遍历会话的每条消息与所有部件（用户提问、正文、思考过程、工具名/参数/输出/子任务、通知），
 * 返回命中总数及可点击定位的结构化摘要片段。
 */
export function extractSessionSearchMatches(
  messages: RawSearchableMessage[],
  query: string,
  maxMatches = 20,
): { total: number; matches: SearchContentMatch[] } {
  const needle = normalizeSearchQuery(query);
  if (!needle) return { total: 0, matches: [] };

  const matches: SearchContentMatch[] = [];
  let total = 0;
  const seenCallOutputs = new Set<string>();
  const toolNameByCallId = new Map<string, string>();

  const pushHit = (
    messageIndex: number,
    messageId: string | undefined,
    partKind: SearchContentPartKind,
    text: string | undefined,
    toolName?: string,
  ) => {
    if (!text) return;
    const built = buildSearchSnippet(text, needle);
    if (!built) return;
    total += 1;
    if (matches.length < maxMatches) {
      matches.push({
        ...(messageId ? { message_id: messageId } : {}),
        message_index: messageIndex,
        part_kind: partKind,
        ...(toolName ? { tool_name: toolName } : {}),
        snippet: built.snippet,
        match_start: built.match_start,
        match_len: built.match_len,
      });
    }
  };

  for (let i = 0; i < messages.length; i += 1) {
    const msg = messages[i];
    if (!msg) continue;
    if (msg.role === 'system' || msg.internal) continue;

    if (msg.role === 'user') {
      pushHit(i, msg.id, 'user', msg.content);
      continue;
    }

    if (msg.role === 'assistant') {
      pushHit(i, msg.id, 'reasoning', msg.reasoning);
      for (const tc of msg.tool_calls ?? []) {
        const tName = tc.name || 'tool';
        if (tc.id) toolNameByCallId.set(tc.id, tName);
        pushHit(i, msg.id, 'tool_name', tc.name, tName);
        const subtaskTexts = collectTaskSubtaskTexts(tc);
        let hitSubtask = false;
        for (const stText of subtaskTexts) {
          if (textMatchesSearch(stText, needle)) {
            pushHit(i, msg.id, 'tool_subtask', stText, tName);
            hitSubtask = true;
          }
        }
        if (!hitSubtask) {
          pushHit(i, msg.id, 'tool_args', tc.arguments ?? tc.args, tName);
        }
        if (tc.output) {
          if (tc.id) seenCallOutputs.add(tc.id);
          pushHit(i, msg.id, 'tool_output', tc.output, tName);
        }
        if (tc.progress) {
          pushHit(i, msg.id, 'tool_output', tc.progress, tName);
        }
      }
      pushHit(i, msg.id, 'text', msg.content);
      continue;
    }

    if (msg.role === 'tool') {
      const callId = msg.tool_result?.call_id;
      if (callId && seenCallOutputs.has(callId)) continue;
      if (callId) seenCallOutputs.add(callId);
      const outText = msg.tool_result?.summary || msg.content;
      const tName = callId ? toolNameByCallId.get(callId) : undefined;
      pushHit(i, msg.id, 'tool_output', outText, tName);
      continue;
    }

    pushHit(i, msg.id, 'notice', msg.content);
  }

  return { total, matches };
}
