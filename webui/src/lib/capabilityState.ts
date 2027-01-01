import type { CapabilityItem, CapKind, CapScope, McpStatusInfo } from '../api';

export interface PendingCapabilityToggle {
  kind: CapKind;
  id: string;
  scope: CapScope;
  disabled: boolean;
}

export function capabilityPendingKey(kind: CapKind, id: string, scope: CapScope): string {
  return `${kind}:${id}:${scope}`;
}

/**
 * Effective project-scope toggle state under local-over-global precedence:
 * an explicit project override (`true` / `false`) wins; otherwise project
 * inherits `global_disabled`.
 */
export function effectiveProjectDisabled(
  item: Pick<CapabilityItem, 'global_disabled' | 'project_disabled' | 'project_override'>,
): boolean {
  if (item.project_override === true || item.project_override === false) {
    return item.project_override;
  }
  return item.project_disabled ? true : item.global_disabled;
}

/**
 * Overlay in-flight toggle intents on a server snapshot.
 *
 * A menu-open `/capabilities` fetch can resolve AFTER the user clicked a toggle.
 * Without this overlay that older snapshot replaces the optimistic row and the
 * switch visibly flips back. The entry is removed only after a post-write
 * reconcile, so a late response can never win.
 */
export function withPendingCapabilityOverrides(
  items: CapabilityItem[],
  pending: Iterable<PendingCapabilityToggle>,
): CapabilityItem[] {
  const intents = Array.from(pending);
  if (intents.length === 0) return items;

  let changed = false;
  const next = items.map((item) => {
    const baseProjectOverride = item.project_override ?? (item.project_disabled ? true : null);
    let globalDisabled = item.global_disabled;
    let projectOverride: boolean | null = baseProjectOverride;
    for (const intent of intents) {
      if (intent.kind !== item.kind || intent.id !== item.id) continue;
      if (intent.scope === 'global') globalDisabled = intent.disabled;
      else projectOverride = intent.disabled;
    }
    const projectDisabled = projectOverride === true;
    const effectiveDisabled = projectOverride ?? globalDisabled;
    if (
      globalDisabled === item.global_disabled &&
      projectDisabled === item.project_disabled &&
      projectOverride === (item.project_override ?? null) &&
      effectiveDisabled === item.effective_disabled
    ) {
      return item;
    }
    changed = true;
    return {
      ...item,
      global_disabled: globalDisabled,
      project_disabled: projectDisabled,
      project_override: projectOverride,
      effective_disabled: effectiveDisabled,
    };
  });
  return changed ? next : items;
}

/** Only the newest request for the project still on screen may touch state. */
export function isCapabilityRefreshCurrent(
  seq: number,
  latestSeq: number,
  requestProjectKey: string,
  currentProjectKey: string,
): boolean {
  return seq === latestSeq && requestProjectKey === currentProjectKey;
}

/** Cross-platform comparison for capability project directories (stripping Windows verbatim prefix). */
export function normalizeCapabilityDir(value: string): string {
  return value
    .trim()
    .replace(/^\\\\\?\\UNC\\/i, '//')
    .replace(/^\\\\\?\\/i, '')
    .replace(/\\/g, '/')
    .replace(/\/+$/, '')
    .toLowerCase();
}

/**
 * 与 Rust `jeikcode_capabilities::skills::controls::is_skill_disabled` 完全对齐的禁用匹配：
 * 既支持完整命名空间 ID（`skills:foo` / `plugin:bar`），也兼容遗留裸名（`foo` <-> `skills:foo`）。
 */
export function isSkillDisabledId(disabledIds: ReadonlyArray<string>, skillId: string): boolean {
  if (!disabledIds.length || !skillId.trim()) return false;
  if (disabledIds.includes(skillId)) return true;
  const colonIdx = skillId.indexOf(':');
  if (colonIdx > 0) {
    const ns = skillId.slice(0, colonIdx);
    const bare = skillId.slice(colonIdx + 1);
    return ns === 'skills' && disabledIds.includes(bare);
  }
  return disabledIds.includes(`skills:${skillId}`);
}

export function toggleSkillDisabledList(disabledIds: ReadonlyArray<string>, skillId: string): string[] {
  const next = new Set(disabledIds);
  if (isSkillDisabledId(disabledIds, skillId)) {
    next.delete(skillId);
    if (skillId.startsWith('skills:')) {
      next.delete(skillId.slice('skills:'.length));
    } else if (!skillId.includes(':')) {
      next.delete(`skills:${skillId}`);
    }
  } else {
    next.add(skillId);
  }
  return Array.from(next).sort();
}

export interface McpStatusMapEntry {
  status: string;
  tool_count?: number;
  error?: string;
}

/** 是否存在已启用且仍处于 connecting 状态、需要轮询收敛指示灯的 MCP 服务。 */
export function hasConnectingMcpServer(
  servers: ReadonlyArray<{ name: string; disabled?: boolean }>,
  statuses?: Record<string, McpStatusMapEntry>,
): boolean {
  if (!statuses) return false;
  return servers.some((srv) => {
    if (srv.disabled) return false;
    return statuses[srv.name]?.status === 'connecting';
  });
}

/** 将 `/mcp/status` 响应数组转换为按服务名索引的状态表，便于设置页无损局部更新指示灯。 */
export function toMcpStatusMap(info: McpStatusInfo): Record<string, McpStatusMapEntry> {
  const next: Record<string, McpStatusMapEntry> = {};
  for (const row of info.servers || []) {
    next[row.name] = {
      status: row.status,
      ...(row.tool_count !== undefined ? { tool_count: row.tool_count } : {}),
      ...(row.error !== undefined ? { error: row.error } : {}),
    };
  }
  return next;
}
