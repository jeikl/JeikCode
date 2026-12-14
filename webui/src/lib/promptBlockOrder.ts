export interface DraggablePromptBlock {
  id: string;
  label: string;
  role: 'system' | 'user';
  kind?: string;
  readonly?: boolean;
}

/**
 * 跨区拖动时自动转换块名称前缀：System <-> User。
 */
export function relabelBlockForRole(label: string, targetRole: 'system' | 'user'): string {
  const raw = label || '';
  if (targetRole === 'user') {
    return /^system\b/i.test(raw) ? `User${raw.slice(6)}` : raw;
  }
  return /^user\b/i.test(raw) ? `System${raw.slice(4)}` : raw;
}

/**
 * 在 system prompt area 与 user prompt area 之间重排或跨区移动提示词块：
 * - 锁定的 System Block 1 固定在 system 区首位，禁止移动且禁止在其前方插入；
 * - user 区的所有移动块始终位于 First User Input 之前。
 */
export function movePromptBlock<T extends DraggablePromptBlock>(
  systemBlocks: T[],
  userBlocks: T[],
  sourceRole: 'system' | 'user',
  sourceId: string,
  targetRole: 'system' | 'user',
  rawTargetIndex: number,
): { systemBlocks: T[]; userBlocks: T[]; moved: boolean } {
  const srcList = sourceRole === 'system' ? systemBlocks : userBlocks;
  const srcIndex = srcList.findIndex((b) => b.id === sourceId);
  if (srcIndex < 0) {
    return { systemBlocks, userBlocks, moved: false };
  }

  const moving = srcList[srcIndex]!;
  if (moving.kind === 'core_locked' || moving.readonly) {
    return { systemBlocks, userBlocks, moved: false };
  }
  // 内置核心资产不得跨区迁移：系统区核心块不能进入用户区，用户区核心块（如 Toolcall Batch）也不能进入系统区。
  if (moving.kind === 'core_editable' && targetRole !== moving.role) {
    return { systemBlocks, userBlocks, moved: false };
  }

  const nextSystem = [...systemBlocks];
  const nextUser = [...userBlocks];

  if (sourceRole === 'system') {
    nextSystem.splice(srcIndex, 1);
  } else {
    nextUser.splice(srcIndex, 1);
  }

  const destList = targetRole === 'system' ? nextSystem : nextUser;
  let insertIdx = rawTargetIndex;
  if (sourceRole === targetRole && srcIndex < rawTargetIndex) {
    insertIdx -= 1;
  }

  const minIdx =
    targetRole === 'system' &&
    destList.length > 0 &&
    (destList[0]!.kind === 'core_locked' || destList[0]!.readonly)
      ? 1
      : 0;
  insertIdx = Math.max(minIdx, Math.min(destList.length, insertIdx));

  if (sourceRole === targetRole && insertIdx === srcIndex) {
    return { systemBlocks, userBlocks, moved: false };
  }

  const updated: T =
    sourceRole === targetRole
      ? moving
      : {
          ...moving,
          role: targetRole,
          label: relabelBlockForRole(moving.label, targetRole),
        };

  destList.splice(insertIdx, 0, updated);
  return {
    systemBlocks: nextSystem,
    userBlocks: nextUser,
    moved: true,
  };
}
