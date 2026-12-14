import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import {
  getPromptsConfig,
  getPromptsStamp,
  savePromptsConfig,
  type FirstUserQueryTemplate,
  type ProjectInfo,
  type PromptBlockItem,
  type SettingsConfigScope,
} from '../api';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { normalizeCapabilityDir } from '../lib/capabilityState';
import { stripExtendedPathPrefix, toWorkspaceDisplayPath } from '../lib/displayPath';
import { onGlobalEvent } from '../lib/globalEvents';
import { movePromptBlock } from '../lib/promptBlockOrder';
import {
  createActivePromptsWatcher,
  findDuplicatePromptLabel,
  PROMPT_NAME_MAX_LEN,
  type PromptBlockNameIssue,
  validatePromptBlockNameIssue,
} from '../lib/promptsSync';
import {
  loadSettingsUiState,
  patchSettingsUiState,
  settingsScopeKey,
} from '../lib/settingsUiState';
import { useT } from '../settings';
import { ConfirmDialog } from './ConfirmDialog';
import { PromptCodeEditor } from './PromptCodeEditor';
import { WorkspaceSelector } from './WorkspaceSelector';
import { showToast } from './Toast';

type PromptsSubTab = 'prompts' | 'hub';

function LockGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="11" width="18" height="11" rx="2" ry="2" />
      <path d="M7 11V7a5 5 0 0 1 10 0v4" />
    </svg>
  );
}

function GuideGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z" />
      <path d="M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z" />
    </svg>
  );
}

function PlusGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
      <path d="M8 3v10M3 8h10" />
    </svg>
  );
}

function MinusGlyph() {
  return (
    <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
      <path d="M3 8h10" />
    </svg>
  );
}

function ResetGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M3 12a9 9 0 1 0 3-6.7L3 8" />
      <polyline points="3 3 3 8 8 8" />
    </svg>
  );
}

function ChevronGlyph({ open }: { open: boolean }) {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d={open ? 'M4 6l4 4 4-4' : 'M6 4l4 4-4 4'} />
    </svg>
  );
}

function EditGlyph() {
  return (
    <svg width="11.5" height="11.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M11.3 2.3a1.4 1.4 0 0 1 2 2L5.4 12.2 2.5 13l.8-2.9z" />
    </svg>
  );
}

function GripGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
      <circle cx="5.5" cy="3.5" r="1.2" />
      <circle cx="10.5" cy="3.5" r="1.2" />
      <circle cx="5.5" cy="8" r="1.2" />
      <circle cx="10.5" cy="8" r="1.2" />
      <circle cx="5.5" cy="12.5" r="1.2" />
      <circle cx="10.5" cy="12.5" r="1.2" />
    </svg>
  );
}

function SparkHubGlyph() {
  return (
    <svg width="36" height="36" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M12 2L14.8 8.2L21 11L14.8 13.8L12 20L9.2 13.8L3 11L9.2 8.2L12 2Z" />
      <path d="M19 3v4M21 5h-4" />
    </svg>
  );
}

const FIRST_QUERY_PROTECTED_PHRASES = [
  'Current date:',
  'Current session ID:',
  '— Use this ONLY when the user reports session-data anomalies, when invoking a skill or tool that accepts a session ID, or when troubleshooting programmatic bugs.',
];

function composeFirstQueryText(fq: Pick<FirstUserQueryTemplate, 'content' | 'prefix' | 'suffix' | 'system_reminder_preview'>): string {
  if (typeof fq.content === 'string' && fq.content.length > 0) return fq.content;
  const prefix = fq.prefix || '';
  const suffix = fq.suffix || '';
  const body = !prefix && !suffix ? '{{user_input_wrap}}' : `${prefix}{{user_input_wrap}}${suffix}`;
  return fq.system_reminder_preview ? `${body}\n\n${fq.system_reminder_preview}` : body;
}

function splitFirstQueryText(text: string): { prefix: string; suffix: string } {
  const idx = text.indexOf('{{user_input_wrap}}');
  if (idx < 0) return { prefix: text, suffix: '' };
  return {
    prefix: text.slice(0, idx),
    suffix: text.slice(idx + '{{user_input_wrap}}'.length),
  };
}

export interface PromptsSettingsPaneProps {
  projects: ProjectInfo[];
  currentCwd: string;
  onRegisterDirtyCheck?: (fn: () => boolean) => void;
}

export function PromptsSettingsPane({
  projects,
  currentCwd,
  onRegisterDirtyCheck,
}: PromptsSettingsPaneProps) {
  const t = useT();
  const initialUi = useMemo(() => loadSettingsUiState().prompts || {}, []);
  const [subTab, setSubTab] = useState<PromptsSubTab>(() =>
    initialUi.subTab === 'hub' ? 'hub' : 'prompts',
  );
  const [scope, setScope] = useState<SettingsConfigScope>(() =>
    initialUi.scope === 'workspace' ? 'workspace' : 'global',
  );
  const defaultWorkspace = useMemo(
    () => stripExtendedPathPrefix(currentCwd?.trim() || projects[0]?.working_dir || ''),
    [currentCwd, projects],
  );
  const [selectedCwd, setSelectedCwd] = useState<string>(
    () => stripExtendedPathPrefix(currentCwd?.trim() || initialUi.selectedCwd || defaultWorkspace),
  );
  const prevCurrentCwdRef = useRef(stripExtendedPathPrefix((currentCwd || '').trim()));

  const [systemBlocks, setSystemBlocks] = useState<PromptBlockItem[]>([]);
  const [userWrap, setUserWrap] = useState<{
    file_path: string;
    source: 'global' | 'workspace' | 'builtin';
    content: string;
  }>({
    file_path: '',
    source: 'global',
    content: '{{input}}',
  });
  const [userBlocks, setUserBlocks] = useState<PromptBlockItem[]>([]);
  const [firstQuery, setFirstQuery] = useState<FirstUserQueryTemplate>({
    file_path: '',
    source: 'workspace',
    prefix: '',
    suffix: '',
    system_reminder_preview: '',
  });
  const [firstQueryText, setFirstQueryText] = useState<string>('{{user_input_wrap}}');
  // 默认首次访问所有提示词块均折叠，后续保留用户各作用域下的展开记忆
  const [expandedIds, setExpandedIds] = useState<Set<string>>(() => {
    const sk = settingsScopeKey(
      initialUi.scope === 'workspace' ? 'workspace' : 'global',
      initialUi.selectedCwd || defaultWorkspace,
    );
    return new Set(initialUi.expandedIdsByScope?.[sk] || []);
  });
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [resettingDefaults, setResettingDefaults] = useState(false);
  const [undoSnapshot, setUndoSnapshot] = useState<{
    systemBlocks: PromptBlockItem[];
    userWrap: {
      file_path: string;
      source: 'global' | 'workspace' | 'builtin';
      content: string;
    };
    userBlocks: PromptBlockItem[];
    firstQuery: FirstUserQueryTemplate;
    firstQueryText: string;
    dirty: boolean;
  } | null>(null);
  const [dragBlock, setDragBlock] = useState<{ role: 'system' | 'user'; id: string; kind?: PromptBlockItem['kind'] } | null>(null);
  const [dropTarget, setDropTarget] = useState<{ role: 'system' | 'user'; index: number } | null>(null);
  const [renamingBlock, setRenamingBlock] = useState<{ id: string; draft: string } | null>(null);
  const [guideOpen, setGuideOpen] = useState(false);
  const [diskConflict, setDiskConflict] = useState<{ nextStamp: string } | null>(null);
  const [pendingSwitchAction, setPendingSwitchAction] = useState<(() => void) | null>(null);
  const guideBackdrop = useBackdropDismiss(() => setGuideOpen(false));
  const renameInputRef = useRef<HTMLInputElement>(null);
  const loadSeqRef = useRef(0);
  const baselineStampRef = useRef('');
  const dirtyRef = useRef(dirty);
  const savingRef = useRef(false);
  const ctrlSaveActionRef = useRef<() => void>(() => {});

  useEffect(() => {
    dirtyRef.current = dirty;
  }, [dirty]);

  useEffect(() => {
    onRegisterDirtyCheck?.(() => dirtyRef.current);
  }, [onRegisterDirtyCheck]);

  const confirmSwitch = (action: () => void) => {
    if (!dirtyRef.current) {
      action();
      return;
    }
    setPendingSwitchAction(() => action);
  };

  useEffect(() => {
    if (!guideOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        setGuideOpen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [guideOpen]);

  const startRename = (block: PromptBlockItem) => {
    setRenamingBlock({ id: block.id, draft: block.label });
    requestAnimationFrame(() => {
      renameInputRef.current?.focus();
      renameInputRef.current?.select();
    });
  };

  const translateBlockNameIssue = (issue: PromptBlockNameIssue): string => {
    switch (issue) {
      case 'emptyOrDot':
        return t('settings.promptNameEmptyOrDot');
      case 'tooLong':
        return t('settings.promptNameTooLong', { max: PROMPT_NAME_MAX_LEN });
      case 'trailingOrDoubleDot':
        return t('settings.promptNameTrailingOrDoubleDot');
      case 'reservedWindows':
        return t('settings.promptNameReservedWindows');
      case 'illegalChars':
        return t('settings.promptNameIllegalChars');
    }
  };

  const commitRename = (block: PromptBlockItem) => {
    if (!renamingBlock || renamingBlock.id !== block.id) return;
    const trimmed = renamingBlock.draft.trim();
    if (trimmed && trimmed !== block.label) {
      const issue = validatePromptBlockNameIssue(trimmed);
      if (issue) {
        showToast(translateBlockNameIssue(issue), 'error');
        setRenamingBlock(null);
        return;
      }
      updateBlock(block.role, block.id, { label: trimmed });
    }
    setRenamingBlock(null);
  };

  const cancelRename = () => setRenamingBlock(null);

  // 内置核心资产仅限在本区内重排，不得跨 System / User 区迁移。
  const canDropIntoTargetArea = (
    drag: typeof dragBlock,
    targetRole: 'system' | 'user',
  ) => !!drag && !(drag.kind === 'core_editable' && drag.role !== targetRole);

  const handleDropAt = (targetRole: 'system' | 'user', targetIndex: number) => {
    if (!dragBlock) return;
    const res = movePromptBlock(
      systemBlocks,
      userBlocks,
      dragBlock.role,
      dragBlock.id,
      targetRole,
      targetIndex,
    );
    if (res.moved) {
      // 跨区拖移自动转换前缀时，若与同作用域现有名称冲突，自动追加序号避免保存被重名校验拒绝
      let nextSystem = res.systemBlocks;
      let nextUser = res.userBlocks;
      if (dragBlock.role !== targetRole) {
        const destList = targetRole === 'system' ? nextSystem : nextUser;
        const otherLabels = new Set(
          [...nextSystem, ...nextUser]
            .filter((b) => b.id !== dragBlock.id)
            .map((b) => b.label.trim().toLowerCase()),
        );
        const movedIdx = destList.findIndex((b) => b.id === dragBlock.id);
        if (movedIdx >= 0) {
          const movedBlock = destList[movedIdx]!;
          if (otherLabels.has(movedBlock.label.trim().toLowerCase())) {
            let n = 2;
            let candidate = `${movedBlock.label} ${n}`;
            while (otherLabels.has(candidate.toLowerCase())) {
              n++;
              candidate = `${movedBlock.label} ${n}`;
            }
            const copy = [...destList];
            copy[movedIdx] = { ...movedBlock, label: candidate };
            if (targetRole === 'system') nextSystem = copy;
            else nextUser = copy;
          }
        }
      }
      setSystemBlocks(nextSystem);
      setUserBlocks(nextUser);
      setDirty(true);
    }
    setDragBlock(null);
    setDropTarget(null);
  };

  const notifyVarCopied = (token: string) => {
    showToast(`${t('copy.copied')} ${token}`, 'success');
  };

  useEffect(() => {
    const nextCurrent = (currentCwd || '').trim();
    if (nextCurrent && nextCurrent !== prevCurrentCwdRef.current) {
      prevCurrentCwdRef.current = nextCurrent;
      setSelectedCwd(nextCurrent);
    } else if (!selectedCwd && defaultWorkspace) {
      setSelectedCwd(defaultWorkspace);
    }
  }, [currentCwd, defaultWorkspace, selectedCwd]);

  useEffect(() => {
    patchSettingsUiState({
      prompts: {
        subTab,
        scope,
        ...(selectedCwd ? { selectedCwd } : {}),
      },
    });
  }, [subTab, scope, selectedCwd]);

  const persistExpandedIds = (next: Set<string>, s = scope, cwd = selectedCwd) => {
    const sk = settingsScopeKey(s, s === 'workspace' ? cwd : undefined);
    patchSettingsUiState({
      prompts: {
        expandedIdsByScope: { [sk]: Array.from(next) },
      },
    });
  };

  const loadPrompts = async () => {
    const reqSeq = ++loadSeqRef.current;
    baselineStampRef.current = '';
    setLoading(true);
    try {
      const wd = scope === 'workspace' ? selectedCwd : undefined;
      const res = await getPromptsConfig(scope, wd);
      if (reqSeq !== loadSeqRef.current) return;
      baselineStampRef.current = res.stamp || '';
      setSystemBlocks(res.system_blocks || []);
      setUserWrap(
        res.user_input_wrap || {
          file_path:
            scope === 'global'
              ? '~/.jeikcode/preferences/user-wrap.md'
              : '.jeikcode/preferences/user-wrap.md',
          source: scope,
          content: '{{input}}',
        },
      );
      setUserBlocks(res.user_blocks || []);
      const fq = res.first_user_query || {
        file_path: '',
        source: scope,
        prefix: '',
        suffix: '',
        system_reminder_preview: '',
      };
      setFirstQuery(fq);
      setFirstQueryText(composeFirstQueryText(fq));
      const sk = settingsScopeKey(scope, wd);
      const savedExpanded = loadSettingsUiState().prompts?.expandedIdsByScope?.[sk];
      setExpandedIds(new Set(savedExpanded || []));
      setDirty(false);
      setDiskConflict(null);
      setUndoSnapshot(null);
    } catch (err: any) {
      if (reqSeq !== loadSeqRef.current) return;
      showToast(err?.message || t('common.loadError'), 'error');
    } finally {
      if (reqSeq === loadSeqRef.current) {
        setLoading(false);
      }
    }
  };

  useEffect(() => {
    if (subTab !== 'prompts') return;
    void loadPrompts();
  }, [subTab, scope, selectedCwd]);

  useEffect(() => {
    if (subTab !== 'prompts') return;
    const wd = scope === 'workspace' ? selectedCwd : undefined;
    const watcher = createActivePromptsWatcher({
      isVisible: () => typeof document === 'undefined' || document.visibilityState === 'visible',
      getBaselineStamp: () => baselineStampRef.current,
      fetchStamp: () => getPromptsStamp(scope, wd).then((r) => r.stamp),
      matchesEvent: (ev) => {
        if (ev.type !== 'prompts_changed') return false;
        if (ev.scope && ev.scope !== scope) return false;
        if (scope === 'workspace' && ev.working_dir && selectedCwd) {
          return normalizeCapabilityDir(ev.working_dir) === normalizeCapabilityDir(selectedCwd);
        }
        return true;
      },
      onDiskStampChanged: (nextStamp) => {
        if (savingRef.current) return;
        if (!dirtyRef.current) {
          void loadPrompts();
        } else {
          setDiskConflict({ nextStamp });
        }
      },
      subscribeGlobalEvent: (cb) => onGlobalEvent(cb as any),
    });
    return () => watcher.stop();
  }, [subTab, scope, selectedCwd]);

  useEffect(() => {
    if (subTab !== 'prompts' || typeof window === 'undefined') return;
    const onDesktopSettings = () => {
      if (!dirtyRef.current) void loadPrompts();
    };
    window.addEventListener('jeikcode:desktop_settings_changed', onDesktopSettings);
    return () => window.removeEventListener('jeikcode:desktop_settings_changed', onDesktopSettings);
  }, [subTab, scope, selectedCwd]);

  const toggleCollapse = (id: string) => {
    setExpandedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      persistExpandedIds(next);
      return next;
    });
  };

  const makeCustomBlock = (role: 'system' | 'user', existing: PromptBlockItem[]): PromptBlockItem => {
    const prefix = role === 'system' ? 'System' : 'User';
    let maxNum = role === 'system' ? existing.length : existing.filter((b) => b.kind === 'custom').length;
    for (const b of existing) {
      const m = b.label.match(/\b(\d+)\s*$/);
      if (m) maxNum = Math.max(maxNum, Number(m[1]));
    }
    const nextNum = maxNum + 1;
    return {
      id: `${role}-custom-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 5)}`,
      label: `${prefix} Block ${nextNum}`,
      role,
      kind: 'custom',
      source: scope,
      readonly: false,
      deletable: true,
      enabled: false,
      content: '',
    };
  };

  const insertBlockAfter = (role: 'system' | 'user', afterIndex?: number) => {
    const fixedId = `${role}-custom-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 5)}`;
    const setter = role === 'system' ? setSystemBlocks : setUserBlocks;
    setter((prev) => {
      const block = { ...makeCustomBlock(role, prev), id: fixedId };
      const next = [...prev];
      if (typeof afterIndex === 'number' && afterIndex >= 0 && afterIndex < next.length) {
        next.splice(afterIndex + 1, 0, block);
      } else {
        next.push(block);
      }
      return next;
    });
    setExpandedIds((prev) => {
      const next = new Set([...prev, fixedId]);
      persistExpandedIds(next);
      return next;
    });
    setDirty(true);
  };

  const removeBlock = (role: 'system' | 'user', id: string) => {
    const setter = role === 'system' ? setSystemBlocks : setUserBlocks;
    setter((prev) => prev.filter((b) => b.id !== id));
    setDirty(true);
  };

  const updateBlock = (
    role: 'system' | 'user',
    id: string,
    patch: Partial<PromptBlockItem>,
  ) => {
    const setter = role === 'system' ? setSystemBlocks : setUserBlocks;
    setter((prev) => prev.map((b) => (b.id === id ? { ...b, ...patch } : b)));
    setDirty(true);
  };

  const handleSave = async () => {
    if (saving) return;
    for (const b of [...systemBlocks, ...userBlocks]) {
      const issue = validatePromptBlockNameIssue(b.label);
      if (issue) {
        showToast(`${b.label}: ${translateBlockNameIssue(issue)}`, 'error');
        return;
      }
    }
    const dupLabel = findDuplicatePromptLabel([...systemBlocks, ...userBlocks].map((b) => b.label));
    if (dupLabel) {
      showToast(t('settings.promptNameDuplicate', { name: dupLabel }), 'error');
      return;
    }
    setSaving(true);
    savingRef.current = true;
    try {
      const wd = scope === 'workspace' ? selectedCwd : undefined;
      const { prefix, suffix } = splitFirstQueryText(firstQueryText);
      const res = await savePromptsConfig(
        scope,
        {
          system_blocks: systemBlocks,
          user_input_wrap: { content: userWrap.content },
          user_blocks: userBlocks,
          first_user_query: {
            content: firstQueryText,
            prefix,
            suffix,
          },
        },
        wd,
      );
      if (res.config) {
        baselineStampRef.current = res.config.stamp || '';
        setSystemBlocks(res.config.system_blocks || []);
        if (res.config.user_input_wrap) {
          setUserWrap(res.config.user_input_wrap);
        }
        setUserBlocks(res.config.user_blocks || []);
        setFirstQuery(res.config.first_user_query);
        setFirstQueryText(composeFirstQueryText(res.config.first_user_query));
      }
      setDirty(false);
      setDiskConflict(null);
      setUndoSnapshot(null);
      showToast(t('settings.savedSuccess'), 'success');
    } catch (err: any) {
      showToast(err?.message || t('settings.updateFailed'), 'error');
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  ctrlSaveActionRef.current = () => {
    if (subTab !== 'prompts' || guideOpen || pendingSwitchAction || saving || loading) return;
    void handleSave();
  };

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      if (e.key.toLowerCase() !== 's') return;
      if (subTab !== 'prompts' || guideOpen || pendingSwitchAction) return;
      e.preventDefault();
      ctrlSaveActionRef.current();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [subTab, guideOpen, pendingSwitchAction]);

  const handleResetAllDefaults = async () => {
    if (resettingDefaults || loading || saving) return;
    setResettingDefaults(true);
    const snapshot = {
      systemBlocks: systemBlocks.map((b) => ({ ...b })),
      userWrap: { ...userWrap },
      userBlocks: userBlocks.map((b) => ({ ...b })),
      firstQuery: { ...firstQuery },
      firstQueryText,
      dirty,
    };
    try {
      const wd = scope === 'workspace' ? selectedCwd : undefined;
      const res = await getPromptsConfig(scope, wd, { defaults: true });
      setUndoSnapshot(snapshot);
      setSystemBlocks(res.system_blocks || []);
      setUserWrap(
        res.user_input_wrap || {
          file_path:
            scope === 'global'
              ? '~/.jeikcode/preferences/user-wrap.md'
              : '.jeikcode/preferences/user-wrap.md',
          source: scope,
          content: '{{input}}',
        },
      );
      setUserBlocks(res.user_blocks || []);
      const fq = res.first_user_query || {
        file_path: '',
        source: scope,
        prefix: '',
        suffix: '',
        system_reminder_preview: '',
      };
      setFirstQuery(fq);
      setFirstQueryText(composeFirstQueryText(fq));
      setDirty(true);
    } catch (err: any) {
      showToast(err?.message || t('common.loadError'), 'error');
    } finally {
      setResettingDefaults(false);
    }
  };

  const handleUndoReset = () => {
    if (!undoSnapshot) return;
    setSystemBlocks(undoSnapshot.systemBlocks);
    setUserWrap(undoSnapshot.userWrap);
    setUserBlocks(undoSnapshot.userBlocks);
    setFirstQuery(undoSnapshot.firstQuery);
    setFirstQueryText(undoSnapshot.firstQueryText);
    setDirty(undoSnapshot.dirty);
    setUndoSnapshot(null);
  };

  const sourceBadgeText = (src: PromptBlockItem['source']) => {
    if (src === 'builtin') return t('settings.sourceBuiltin');
    if (src === 'global') return t('cap.global');
    if (src === 'workspace') return t('settings.scopeWorkspace');
    return t('settings.sourceRuntime');
  };

  const renderBlockCard = (block: PromptBlockItem, index: number) => {
    const isCollapsed = !expandedIds.has(block.id);
    const isSystem = block.role === 'system';
    const isLockedAnchor = block.readonly || (isSystem && block.kind === 'core_locked');
    const isCoreEditable = isSystem && block.kind === 'core_editable';
    const canRename = !isLockedAnchor && block.kind === 'custom';
    const canDropHere = !dragBlock || canDropIntoTargetArea(dragBlock, block.role);
    const isDragging = dragBlock?.id === block.id && dragBlock?.role === block.role;
    const isDropBefore =
      dropTarget?.role === block.role && dropTarget.index === index;
    const isDropAfter =
      dropTarget?.role === block.role && dropTarget.index === index + 1;

    return (
      <div
        key={block.id}
        class={
          'prompt-block-card' +
          (block.readonly ? ' is-locked' : '') +
          (!block.enabled ? ' is-disabled' : '') +
          (isDragging ? ' is-dragging' : '') +
          (isDropBefore ? ' is-drop-before' : '') +
          (isDropAfter ? ' is-drop-after' : '')
        }
        onDragOver={(e) => {
          if (!dragBlock || !canDropHere) return;
          e.preventDefault();
          e.stopPropagation();
          const rect = e.currentTarget.getBoundingClientRect();
          const above = e.clientY < rect.top + rect.height / 2;
          let candidate = above ? index : index + 1;
          if (isSystem && isLockedAnchor) {
            candidate = Math.max(1, candidate);
          }
          setDropTarget({ role: block.role, index: candidate });
        }}
        onDrop={(e) => {
          if (!dragBlock || !canDropHere) return;
          e.preventDefault();
          e.stopPropagation();
          const rect = e.currentTarget.getBoundingClientRect();
          const above = e.clientY < rect.top + rect.height / 2;
          let candidate = above ? index : index + 1;
          if (isSystem && isLockedAnchor) {
            candidate = Math.max(1, candidate);
          }
          handleDropAt(block.role, candidate);
        }}
      >
        <div
          class="prompt-block-head"
          onClick={() => toggleCollapse(block.id)}
        >
          <div class="prompt-block-title-row">
            {!isLockedAnchor && (
              <button
                type="button"
                class="prompt-drag-handle"
                draggable={true}
                title={isCoreEditable ? t('settings.dragReorderSystem') : t('settings.dragReorder')}
                aria-label={isCoreEditable ? t('settings.dragReorderSystem') : t('settings.dragReorder')}
                onClick={(e) => e.stopPropagation()}
                onDragStart={(e) => {
                  e.stopPropagation();
                  setDragBlock({ role: block.role, id: block.id, kind: block.kind });
                  setDropTarget({ role: block.role, index });
                  if (e.dataTransfer) {
                    e.dataTransfer.effectAllowed = 'move';
                    e.dataTransfer.setData('application/jeikcode-prompt-block', block.id);
                    const card = (e.currentTarget as HTMLElement).closest('.prompt-block-card');
                    if (card) e.dataTransfer.setDragImage(card, 18, 18);
                  }
                }}
                onDragEnd={() => {
                  setDragBlock(null);
                  setDropTarget(null);
                }}
              >
                <GripGlyph />
              </button>
            )}
            {canRename && renamingBlock?.id === block.id ? (
              <span class="prompt-block-name-sizer" onClick={(e) => e.stopPropagation()}>
                <span class="prompt-block-name-mirror" aria-hidden="true">
                  {renamingBlock.draft || block.label || 'Block'}
                </span>
                <input
                  ref={renameInputRef}
                  type="text"
                  size={1}
                  class="prompt-block-name-input"
                  value={renamingBlock.draft}
                  onInput={(e) =>
                    setRenamingBlock({
                      id: block.id,
                      draft: (e.target as HTMLInputElement).value,
                    })
                  }
                  onBlur={() => commitRename(block)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault();
                      commitRename(block);
                    } else if (e.key === 'Escape') {
                      e.preventDefault();
                      cancelRename();
                    }
                  }}
                />
              </span>
            ) : (
              <>
                <strong
                  class="prompt-block-title"
                  onDblClick={(e) => {
                    if (canRename) {
                      e.stopPropagation();
                      startRename(block);
                    }
                  }}
                >
                  {block.label}
                </strong>
                {canRename && (
                  <button
                    type="button"
                    class="prompt-rename-btn"
                    title={t('explorer.rename')}
                    aria-label={t('explorer.rename')}
                    onClick={(e) => {
                      e.stopPropagation();
                      startRename(block);
                    }}
                  >
                    <EditGlyph />
                  </button>
                )}
              </>
            )}

            <span class="settings-v2-tag">{sourceBadgeText(block.source)}</span>
            {block.readonly && (
              <span
                class="prompt-lock-badge"
                title={t('settings.lockedReadonly')}
                aria-label={t('settings.lockedReadonly')}
              >
                <LockGlyph />
              </span>
            )}
            {block.file_path && (
              <span class="prompt-file-pill" title={block.file_path}>
                {toWorkspaceDisplayPath(
                  block.file_path,
                  scope === 'workspace' ? selectedCwd : undefined,
                )}
              </span>
            )}
          </div>

          <div class="prompt-block-controls" onClick={(e) => e.stopPropagation()}>

            {!block.readonly && (
              <button
                type="button"
                role="switch"
                aria-checked={block.enabled}
                class={'settings-toggle' + (block.enabled ? ' on' : '')}
                title={t('settings.enableToggle')}
                aria-label={t('settings.enableToggle')}
                onClick={() => updateBlock(block.role, block.id, { enabled: !block.enabled })}
              />
            )}

            {block.resettable && block.default_content != null && (
              <button
                type="button"
                class="prompt-icon-btn"
                title={t('settings.resetDefault')}
                aria-label={t('settings.resetDefault')}
                onClick={() =>
                  updateBlock(block.role, block.id, { content: block.default_content || '' })
                }
              >
                <ResetGlyph />
              </button>
            )}

            {/* 行级 + / - 控件：System Block 1 锁死禁止增删，其余允许插入；自定义块允许 - 删除 */}
            {!(isSystem && block.kind === 'core_locked') && (
              <button
                type="button"
                class="prompt-icon-btn"
                title={t('settings.addPromptBlock')}
                aria-label={t('settings.addPromptBlock')}
                onClick={() => insertBlockAfter(block.role, index)}
              >
                <PlusGlyph />
              </button>
            )}

            {block.deletable && (
              <button
                type="button"
                class="prompt-icon-btn is-danger"
                title={t('settings.delete')}
                aria-label={t('settings.delete')}
                onClick={() => removeBlock(block.role, block.id)}
              >
                <MinusGlyph />
              </button>
            )}

            <button
              type="button"
              class="prompt-icon-btn"
              onClick={() => toggleCollapse(block.id)}
              title={isCollapsed ? t('settings.expand') : t('settings.collapse')}
              aria-label={isCollapsed ? t('settings.expand') : t('settings.collapse')}
            >
              <ChevronGlyph open={!isCollapsed} />
            </button>
          </div>
        </div>

        {!isCollapsed && (
          <div class="prompt-block-body">
            <PromptCodeEditor
              mode="prompt"
              value={block.content}
              readOnly={block.readonly}
              minHeight={block.readonly ? 140 : 160}
              maxHeight={480}
              title={block.label}
              onChange={(content) => updateBlock(block.role, block.id, { content })}
            />
          </div>
        )}
      </div>
    );
  };

  const firstQueryCollapsed = !expandedIds.has('first-user-query');

  return (
    <div class="settings-v2-pane">
      {/* 顶栏：提示词 | Prompt Hub + Scope + 保存 */}
      <div class="settings-v2-toolbar">
        <div class="settings-v2-seg-group" role="tablist">
          <button
            type="button"
            role="tab"
            aria-selected={subTab === 'prompts'}
            class={'settings-v2-seg-btn' + (subTab === 'prompts' ? ' active' : '')}
            onClick={() => subTab !== 'prompts' && confirmSwitch(() => setSubTab('prompts'))}
          >
            {t('settings.tabPrompts')}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === 'hub'}
            class={'settings-v2-seg-btn' + (subTab === 'hub' ? ' active' : '')}
            onClick={() => subTab !== 'hub' && confirmSwitch(() => setSubTab('hub'))}
          >
            {t('settings.promptHub')}
          </button>
        </div>

        <button
          type="button"
          class="prompt-guide-btn"
          onClick={() => setGuideOpen(true)}
          title={t('settings.promptGuideTitle')}
        >
          <GuideGlyph />
          <span>{t('settings.promptGuideBtn')}</span>
        </button>

        {subTab === 'prompts' && (
          <div class="settings-v2-toolbar-right">
            <div class="settings-v2-seg-group">
              <button
                type="button"
                class={'settings-v2-seg-btn' + (scope === 'global' ? ' active' : '')}
                onClick={() => scope !== 'global' && confirmSwitch(() => setScope('global'))}
              >
                {t('cap.global')}
              </button>
              <button
                type="button"
                class={'settings-v2-seg-btn' + (scope === 'workspace' ? ' active' : '')}
                onClick={() => scope !== 'workspace' && confirmSwitch(() => setScope('workspace'))}
              >
                {t('settings.scopeWorkspace')}
              </button>
            </div>

            <button
              type="button"
              class="btn btn-primary settings-v2-save-btn"
              disabled={saving || loading}
              onClick={handleSave}
            >
              <span>{saving ? t('settings.saving') : t('settings.save')}</span>
              <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
                Ctrl + S
              </span>
              {dirty && <span class="settings-v2-dirty-dot" />}
            </button>
          </div>
        )}
      </div>

      {subTab === 'hub' ? (
        <div class="prompt-hub-coming-soon">
          <div class="prompt-hub-icon">
            <SparkHubGlyph />
          </div>
          <h4 class="prompt-hub-title">{t('settings.promptHub')}</h4>
          <span class="prompt-hub-badge">{t('settings.comingSoon')}</span>
        </div>
      ) : (
        <>
          {scope === 'workspace' && (
            <div class="settings-v2-scope-bar">
              <div class="settings-v2-ws-wrap">
                <WorkspaceSelector
                  projects={projects}
                  value={selectedCwd}
                  defaultFallback={defaultWorkspace}
                  onChange={(cwd) => cwd !== selectedCwd && confirmSwitch(() => setSelectedCwd(cwd))}
                />
              </div>
            </div>
          )}

          {diskConflict && (
            <div class="editor-disk-conflict" role="alert">
              <div class="editor-disk-conflict-text">
                <span class="editor-disk-conflict-title">{t('editor.diskUpdated')}</span>
                <span class="editor-disk-conflict-desc">{t('editor.diskUpdatedDesc')}</span>
              </div>
              <div class="editor-disk-conflict-actions">
                <button
                  type="button"
                  class="editor-disk-conflict-btn"
                  onClick={() => {
                    baselineStampRef.current = diskConflict.nextStamp;
                    setDiskConflict(null);
                  }}
                >
                  {t('editor.keepLocalDraft')}
                </button>
                <button
                  type="button"
                  class="editor-disk-conflict-btn is-primary"
                  onClick={() => {
                    setDiskConflict(null);
                    void loadPrompts();
                  }}
                >
                  {t('editor.reloadFromDisk')}
                </button>
              </div>
            </div>
          )}

          {/* 1. System Prompt Area */}
          <div
            class={
              'prompt-area-section' +
              (dropTarget?.role === 'system' && dropTarget.index >= systemBlocks.length
                ? ' is-drop-tail'
                : '')
            }
            onDragOver={(e) => {
              if (!dragBlock) return;
              e.preventDefault();
              setDropTarget({ role: 'system', index: systemBlocks.length });
            }}
            onDrop={(e) => {
              if (!dragBlock) return;
              e.preventDefault();
              handleDropAt('system', systemBlocks.length);
            }}
          >
            <div class="prompt-area-header">
              <span>{t('settings.systemPromptArea')}</span>
              {systemBlocks.filter((b) => b.kind !== 'core_locked').length === 0 && (
                <button
                  type="button"
                  class="prompt-icon-btn"
                  title={t('settings.addPromptBlock')}
                  aria-label={t('settings.addPromptBlock')}
                  onClick={() => insertBlockAfter('system')}
                >
                  <PlusGlyph />
                </button>
              )}
            </div>

            {systemBlocks.length > 0 && (
              <div class="prompt-blocks-stack">
                {systemBlocks.map((b, idx) => renderBlockCard(b, idx))}
              </div>
            )}
          </div>

          {/* 1.5. User Input Wrap Area (user-wrap.md 独立块) */}
          <div class="prompt-area-section">
            <div class="prompt-area-header">
              <span>{t('settings.userInputWrapArea')}</span>
            </div>

            <div class="prompt-block-card is-user-wrap">
              <div
                class="prompt-block-head"
                onClick={() => toggleCollapse('user-input-wrap')}
              >
                <div class="prompt-block-title-row">
                  <strong class="prompt-block-title">{t('settings.userInputWrapBlock')}</strong>
                  {userWrap.file_path && (
                    <span class="prompt-file-pill" title={userWrap.file_path}>
                      {toWorkspaceDisplayPath(
                        userWrap.file_path,
                        scope === 'workspace' ? selectedCwd : undefined,
                      )}
                    </span>
                  )}
                </div>
                <div class="prompt-block-controls" onClick={(e) => e.stopPropagation()}>
                  <button
                    type="button"
                    class="prompt-icon-btn"
                    onClick={() => toggleCollapse('user-input-wrap')}
                    title={!expandedIds.has('user-input-wrap') ? t('settings.expand') : t('settings.collapse')}
                    aria-label={!expandedIds.has('user-input-wrap') ? t('settings.expand') : t('settings.collapse')}
                  >
                    <ChevronGlyph open={expandedIds.has('user-input-wrap')} />
                  </button>
                </div>
              </div>

              {expandedIds.has('user-input-wrap') && (
                <div class="prompt-block-body">
                  <PromptCodeEditor
                    mode="prompt"
                    value={userWrap.content}
                    atomicVariables={true}
                    onVariableCopy={notifyVarCopied}
                    minHeight={96}
                    maxHeight={320}
                    title={t('settings.userInputWrapBlock')}
                    onChange={(nextContent) => {
                      setUserWrap((prev) => ({ ...prev, content: nextContent }));
                      setDirty(true);
                    }}
                  />
                </div>
              )}
            </div>
          </div>

          {/* 2. User Prompt Area (截止到 First user query) */}
          <div
            class={
              'prompt-area-section' +
              (dropTarget?.role === 'user' && dropTarget.index >= userBlocks.length
                ? ' is-drop-tail'
                : '')
            }
            onDragOver={(e) => {
              if (!canDropIntoTargetArea(dragBlock, 'user')) return;
              e.preventDefault();
              setDropTarget({ role: 'user', index: userBlocks.length });
            }}
            onDrop={(e) => {
              if (!canDropIntoTargetArea(dragBlock, 'user')) return;
              e.preventDefault();
              handleDropAt('user', userBlocks.length);
            }}
          >
            <div class="prompt-area-header">
              <span>{t('settings.userPromptArea')}</span>
              {userBlocks.length === 0 && (
                <button
                  type="button"
                  class="prompt-icon-btn"
                  title={t('settings.addPromptBlock')}
                  aria-label={t('settings.addPromptBlock')}
                  onClick={() => insertBlockAfter('user')}
                >
                  <PlusGlyph />
                </button>
              )}
            </div>

            {userBlocks.length > 0 && (
              <div class="prompt-blocks-stack">
                {userBlocks.map((b, idx) => renderBlockCard(b, idx))}
              </div>
            )}

            {/* First user query block: 固定在 user prompt area 末尾，拖入该区仅可落在其前方 */}
            <div
              class={
                'prompt-block-card is-first-query' +
                (dropTarget?.role === 'user' && dropTarget.index === userBlocks.length
                  ? ' is-drop-before'
                  : '')
              }
              onDragOver={(e) => {
                if (!canDropIntoTargetArea(dragBlock, 'user')) return;
                e.preventDefault();
                e.stopPropagation();
                setDropTarget({ role: 'user', index: userBlocks.length });
              }}
              onDrop={(e) => {
                if (!canDropIntoTargetArea(dragBlock, 'user')) return;
                e.preventDefault();
                e.stopPropagation();
                handleDropAt('user', userBlocks.length);
              }}
            >
              <div
                class="prompt-block-head"
                onClick={() => toggleCollapse('first-user-query')}
              >
                <div class="prompt-block-title-row">
                  <strong class="prompt-block-title">{t('settings.firstUserQueryBlock')}</strong>
                </div>
                <div class="prompt-block-controls" onClick={(e) => e.stopPropagation()}>
                  <button
                    type="button"
                    class="prompt-icon-btn"
                    onClick={() => toggleCollapse('first-user-query')}
                    title={firstQueryCollapsed ? t('settings.expand') : t('settings.collapse')}
                    aria-label={firstQueryCollapsed ? t('settings.expand') : t('settings.collapse')}
                  >
                    <ChevronGlyph open={!firstQueryCollapsed} />
                  </button>
                </div>
              </div>

              {!firstQueryCollapsed && (
                <div class="prompt-block-body">
                  <PromptCodeEditor
                    mode="prompt"
                    value={firstQueryText}
                    protectedPhrases={FIRST_QUERY_PROTECTED_PHRASES}
                    atomicVariables={true}
                    onVariableCopy={notifyVarCopied}
                    minHeight={170}
                    maxHeight={540}
                    title={t('settings.firstUserQueryBlock')}
                    onChange={(nextText) => {
                      setFirstQueryText(nextText);
                      setDirty(true);
                    }}
                  />
                </div>
              )}
            </div>
          </div>

          <div class="prompt-footer-actions">
            {dirty && (
              <button
                type="button"
                class="btn btn-ghost"
                disabled={loading || saving || resettingDefaults}
                onClick={() => confirmSwitch(() => { void loadPrompts(); })}
              >
                {t('settings.discardChanges')}
              </button>
            )}
            <button
              type="button"
              class="btn btn-ghost"
              disabled={loading || saving || resettingDefaults}
              onClick={handleResetAllDefaults}
            >
              {t('settings.resetPromptsDefault')}
            </button>
            {undoSnapshot && (
              <button
                type="button"
                class="btn btn-secondary"
                disabled={loading || saving || resettingDefaults}
                onClick={handleUndoReset}
              >
                {t('settings.undoReset')}
              </button>
            )}
          </div>
        </>
      )}

      {guideOpen && createPortal(
        <div
          class="modal-overlay prompt-guide-overlay"
          {...guideBackdrop}
        >
          <div class="modal-card prompt-guide-card" role="dialog" aria-modal="true" aria-label={t('settings.promptGuideTitle')}>
            <div class="modal-header">
              <h3>{t('settings.promptGuideTitle')}</h3>
              <button
                type="button"
                class="modal-close-btn"
                onClick={() => setGuideOpen(false)}
                aria-label={t('preview.close')}
              >
                ×
              </button>
            </div>
            <div class="prompt-guide-body">
              <div class="prompt-guide-section">
                <h4 class="prompt-guide-section-title">{t('settings.promptGuideSec1Title')}</h4>

                <div class="prompt-guide-flow-card">
                  <div class="prompt-guide-flow-label">{t('settings.systemPromptArea')}</div>
                  <div class="prompt-guide-stack">
                    <div class="prompt-guide-step">
                      <strong>{t('settings.promptGuideGlobalSysTitle')}</strong>
                      <span class="prompt-guide-step-sub">
                        {t('settings.promptGuideGlobalSysDesc')}
                      </span>
                    </div>
                    <span class="prompt-guide-plus">+</span>
                    <div class="prompt-guide-step">
                      <strong>{t('settings.promptGuideWsSysTitle')}</strong>
                      <span class="prompt-guide-step-sub">
                        {t('settings.promptGuideWsSysDesc')}
                      </span>
                    </div>
                  </div>
                </div>

                <div class="prompt-guide-flow-card">
                  <div class="prompt-guide-flow-label">{t('settings.userPromptArea')}</div>
                  <div class="prompt-guide-stack">
                    <div class="prompt-guide-step">
                      <strong>{t('settings.promptGuideRuntimeTitle')}</strong>
                      <ul class="prompt-guide-sublist">
                        <li>
                          <strong>Skills</strong> (<code>&lt;available_skills&gt;</code>) — {t('settings.promptGuideRuntimeSkills')}
                        </li>
                        <li>
                          <strong>MCP</strong> — {t('settings.promptGuideRuntimeMcp')}
                        </li>
                        <li>
                          <strong>Memory</strong> (<code>&lt;memory&gt;</code>) — {t('settings.promptGuideRuntimeMemory')}
                        </li>
                        <li>
                          <strong>Instructions</strong> (<code>&lt;user_preferences&gt;</code> + <code>&lt;project_instructions&gt;</code>) — {t('settings.promptGuideRuntimeInstructions')}
                        </li>
                      </ul>
                      <div class="prompt-guide-precedence">
                        <span>{t('settings.promptGuidePrecedence')}</span>
                        <code>project_instructions &gt;&gt; memory &gt; user_preferences &gt; system_rules</code>
                      </div>
                    </div>
                    <span class="prompt-guide-plus">+</span>
                    <div class="prompt-guide-step">
                      <strong>{t('settings.promptGuideUserBlocksTitle')}</strong>
                      <span class="prompt-guide-step-sub">
                        {t('settings.promptGuideUserBlocksDesc')}
                      </span>
                    </div>
                    <span class="prompt-guide-plus">+</span>
                    <div class="prompt-guide-step">
                      <strong>{t('settings.firstUserQueryBlock')}</strong>
                      <span class="prompt-guide-step-sub">
                        {t('settings.promptGuideFirstQueryDesc')}
                        <br />
                        <code>preferences/user-wrap.md</code>: {t('settings.promptGuideUserWrapDesc')}
                      </span>
                    </div>
                  </div>
                </div>
              </div>

              <div class="prompt-guide-section">
                <h4 class="prompt-guide-section-title">{t('settings.promptGuideSec2Title')}</h4>
                <ul class="prompt-guide-list">
                  <li>{t('settings.promptGuideVarInput')}</li>
                  <li>{t('settings.promptGuideVarFirstQuery')}</li>
                  <li>{t('settings.promptGuideUiVisibility')}</li>
                  <li>{t('settings.promptGuideDragTip')}</li>
                </ul>
              </div>
            </div>
          </div>
        </div>,
        document.body,
      )}
      {pendingSwitchAction && (
        <ConfirmDialog
          title={t('settings.unsavedTitle')}
          body={t('settings.unsavedDiscardConfirm')}
          confirmLabel={t('settings.discardChanges')}
          cancelLabel={t('common.cancel')}
          danger={true}
          onConfirm={() => {
            const act = pendingSwitchAction;
            setPendingSwitchAction(null);
            setDirty(false);
            setDiskConflict(null);
            setUndoSnapshot(null);
            act();
          }}
          onClose={() => setPendingSwitchAction(null)}
        />
      )}
    </div>
  );
}
