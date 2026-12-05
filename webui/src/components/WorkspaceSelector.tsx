import { useMemo, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { pickDirectoryWithFallback, type ProjectInfo } from '../api';
import { isLoopbackHost, stripExtendedPathPrefix } from '../lib/displayPath';
import { useT } from '../settings';
import { Select, type SelectOption } from './Select';
import { CwdPicker } from './CwdPicker';

function normalizeDir(p: string): string {
  return stripExtendedPathPrefix(p || '').replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

function FolderIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
    </svg>
  );
}

export interface WorkspaceSelectorProps {
  projects: ProjectInfo[];
  value: string;
  onChange: (cwd: string) => void;
  defaultFallback?: string;
  isolatedHint?: string;
  isFormButton?: boolean;
  disabled?: boolean;
  class?: string;
  onPickerOpenChange?: (open: boolean) => void;
}

/**
 * 共享工作区选择器：默认优先展示左侧会话已有的工作区列表，并支持通过资源管理器/目录选择器选取独立路径。
 */
export function WorkspaceSelector({
  projects,
  value,
  onChange,
  defaultFallback = '',
  isolatedHint,
  isFormButton = false,
  disabled = false,
  class: className,
  onPickerOpenChange,
}: WorkspaceSelectorProps) {
  const t = useT();
  const [cwdPickerOpen, setCwdPickerOpen] = useState(false);
  const nativePickPendingRef = useRef(false);

  const setPickerOpen = (open: boolean) => {
    setCwdPickerOpen(open);
    onPickerOpenChange?.(open);
  };

  const cleanValue = stripExtendedPathPrefix(value || '');
  const selectedKey = cleanValue ? normalizeDir(cleanValue) : '';

  const options: SelectOption<string>[] = useMemo(() => {
    const opts: SelectOption<string>[] = [];
    const seen = new Set<string>();
    for (const p of projects) {
      if (!p.working_dir) continue;
      const cleanDir = stripExtendedPathPrefix(p.working_dir);
      const key = normalizeDir(cleanDir);
      if (seen.has(key)) continue;
      seen.add(key);
      opts.push({
        value: cleanDir,
        selectedLabel: (
          <div style={{ display: 'flex', alignItems: 'center', gap: '8px', minWidth: 0, width: '100%' }}>
            <strong style={{ color: 'var(--app-primary-foreground)', whiteSpace: 'nowrap', flexShrink: 0 }}>
              {p.name || cleanDir}
            </strong>
            <span class="git-input-hint" style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', minWidth: 0 }}>
              {cleanDir}
            </span>
          </div>
        ),
        label: (
          <div class="git-select-rich-option">
            <div class="git-select-rich-top">
              <span class="git-select-rich-title">{p.name || cleanDir}</span>
            </div>
            <span class="git-select-rich-desc" style={{ fontFamily: 'monospace', wordBreak: 'break-all' }}>
              {cleanDir}
            </span>
          </div>
        ),
      });
    }
    if (cleanValue && !seen.has(selectedKey)) {
      opts.unshift({
        value: cleanValue,
        selectedLabel: (
          <div style={{ display: 'flex', alignItems: 'center', gap: '8px', minWidth: 0 }}>
            <span class="git-channel-status-badge active">{t('schedules.workspaceIsolatedTag')}</span>
            <span style={{ fontFamily: 'monospace', fontSize: '12px', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              {cleanValue}
            </span>
          </div>
        ),
        label: (
          <div class="git-select-rich-option">
            <div class="git-select-rich-top">
              <span class="git-select-rich-title">{cleanValue}</span>
              <span class="git-channel-status-badge active">{t('schedules.workspaceIsolatedTag')}</span>
            </div>
            {isolatedHint && <span class="git-select-rich-desc">{isolatedHint}</span>}
          </div>
        ),
      });
    }
    return opts;
  }, [projects, cleanValue, selectedKey, isolatedHint, t]);

  const resolvedSelectValue = useMemo(() => {
    if (!selectedKey) return '';
    return options.find((o) => normalizeDir(o.value) === selectedKey)?.value ?? cleanValue;
  }, [options, selectedKey, cleanValue]);

  const handlePickDirectory = () => {
    if (disabled) return;
    void pickDirectoryWithFallback({
      isLoopback: isLoopbackHost(window.location.hostname),
      inFlightRef: nativePickPendingRef,
      onPicked: (picked) => {
        onChange(stripExtendedPathPrefix(picked));
      },
      onFallback: () => setPickerOpen(true),
    });
  };

  return (
    <>
      <div class={'workspace-selector-row' + (className ? ' ' + className : '')}>
        <div class="workspace-selector-select-wrap">
          <Select
            class="git-adapter-select schedule-workspace-select"
            value={resolvedSelectValue}
            options={options}
            disabled={disabled}
            onChange={(next) => onChange(stripExtendedPathPrefix(next))}
          />
        </div>
        <button
          type="button"
          class={'schedule-folder-picker-btn' + (isFormButton ? ' is-form' : '')}
          disabled={disabled}
          onClick={handlePickDirectory}
          title={t('schedules.addWorkspaceBtn')}
          aria-label={t('schedules.addWorkspaceBtn')}
        >
          <FolderIcon />
        </button>
      </div>

      {cwdPickerOpen &&
        createPortal(
          <CwdPicker
            current={value || defaultFallback || '~'}
            title={t('schedules.workspaceLabel')}
            subtitle={isolatedHint}
            skipChangeDir={true}
            overlayClass="confirm-modal-overlay"
            onPick={(picked) => onChange(stripExtendedPathPrefix(picked))}
            onClose={() => setPickerOpen(false)}
          />,
          document.body,
        )}
    </>
  );
}
