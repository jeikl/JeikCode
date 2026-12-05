// Working directory picker modal — Modern Explorer experience
// Supports drives switching (e.g. C:, D: on Windows), quick access shortcuts,
// instant subfolder filtering, breadcrumbs navigation, and global language safety.

import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { listDir, getProjects, changeDir, deleteProject, mkdir, ProjectInfo, FsShortcut } from '../api';
import { fsBreadcrumbs, joinFsChild, stripExtendedPathPrefix } from '../lib/displayPath';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { useT } from '../settings';

interface CwdPickerProps {
  current: string;
  onPick: (path: string) => void;
  onClose: () => void;
  /** Overrides the default "switch directory" title (add-project flow). */
  title?: string;
  /** 若设为 true，确认时只回调 onPick 而不调用 changeDir 切换当前全局工作目录 */
  skipChangeDir?: boolean;
  /** 是否在 `/fs/list` 中展示以 `.` 开头的隐藏目录（如导入技能时需浏览 `.jeikcode`/`.skills`） */
  includeHidden?: boolean;
  /** 可选自定义副标题说明 */
  subtitle?: string;
  /** 可选外层遮罩附加样式类（如嵌套弹窗层级置顶） */
  overlayClass?: string;
}

export function CwdPicker({ current, onPick, onClose, title, skipChangeDir, includeHidden, subtitle, overlayClass }: CwdPickerProps) {
  const t = useT();
  // 遮罩空白处点击关闭：避免弹窗内拖拽划词（左滑选中）时被误判为外部点击而秒关。
  const backdropDismiss = useBackdropDismiss(onClose);
  const initialPath = stripExtendedPathPrefix(current || '~');
  const [inputPath, setInputPath] = useState(initialPath);
  const [browsePath, setBrowsePath] = useState(initialPath);
  const [dirs, setDirs] = useState<string[]>([]);
  const [drives, setDrives] = useState<string[]>([]);
  const [shortcuts, setShortcuts] = useState<FsShortcut[]>([]);
  const [filterQuery, setFilterQuery] = useState('');
  const [dirLoading, setDirLoading] = useState(false);
  const [dirError, setDirError] = useState<string | null>(null);
  const [projects, setProjects] = useState<ProjectInfo[]>([]);
  const [confirming, setConfirming] = useState(false);
  const [newFolder, setNewFolder] = useState('');
  const [mkdirError, setMkdirError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  // Load directory listing when browsePath changes
  useEffect(() => {
    setDirLoading(true);
    setDirError(null);
    setFilterQuery(''); // Reset filter when navigating into a new folder
    listDir(browsePath, includeHidden ? { includeHidden: true } : undefined)
      .then((result) => {
        const path = stripExtendedPathPrefix(result.path);
        setBrowsePath(path); // server may normalize the path
        setInputPath((cur) => (cur === browsePath ? path : cur));
        setDirs(result.dirs || []);
        if (result.drives && result.drives.length > 0) {
          setDrives(result.drives);
        }
        if (result.shortcuts && result.shortcuts.length > 0) {
          setShortcuts(result.shortcuts);
        }
      })
      .catch((e: unknown) => {
        setDirError(e instanceof Error ? e.message : String(e));
        setDirs([]);
      })
      .finally(() => setDirLoading(false));
  }, [browsePath, includeHidden]);

  // Load recent projects once
  useEffect(() => {
    getProjects()
      .then(setProjects)
      .catch(() => setProjects([]));
  }, []);

  function handleJump() {
    const p = stripExtendedPathPrefix(inputPath.trim());
    if (p) {
      setInputPath(p);
      setBrowsePath(p);
    }
  }

  function handleSubdirClick(dirName: string) {
    const newPath = joinFsChild(browsePath, dirName);
    setBrowsePath(newPath);
    setInputPath(newPath);
  }

  function handleBreadcrumbClick(fullPath: string) {
    setBrowsePath(fullPath);
    setInputPath(fullPath);
  }

  function handleProjectClick(workingDir: string) {
    const path = stripExtendedPathPrefix(workingDir);
    setBrowsePath(path);
    setInputPath(path);
  }

  function handleDriveClick(drive: string) {
    // Windows drive letters need a trailing backslash to represent root (e.g. "D:\")
    const target = drive.endsWith(':') ? `${drive}\\` : drive;
    setBrowsePath(target);
    setInputPath(target);
  }

  function handleShortcutClick(shortcutPath: string) {
    const path = stripExtendedPathPrefix(shortcutPath);
    setBrowsePath(path);
    setInputPath(path);
  }

  async function handleDeleteProject(hash: string, e: MouseEvent) {
    e.stopPropagation();
    try {
      await deleteProject(hash);
      setProjects((prev) => prev.filter((p) => p.hash !== hash));
    } catch {
      setProjects((prev) => prev.filter((p) => p.hash !== hash));
    }
  }

  async function handleCreateFolder() {
    const name = newFolder.trim();
    if (!name) return;
    setMkdirError(null);
    try {
      const result = await mkdir(joinFsChild(browsePath, name));
      setBrowsePath(result.path);
      setInputPath(result.path);
      setNewFolder('');
    } catch {
      setMkdirError(t('cwd.createFailed'));
    }
  }

  async function handleConfirm() {
    const finalPath = stripExtendedPathPrefix(browsePath.trim() || inputPath.trim());
    if (!finalPath) return;
    setConfirming(true);
    try {
      if (!skipChangeDir) {
        await changeDir(finalPath);
      }
      onPick(finalPath);
      onClose();
    } catch {
      // Best-effort; still pass picked path locally
      onPick(finalPath);
      onClose();
    } finally {
      setConfirming(false);
    }
  }

  // Filtered subdirectories based on search query
  const filteredDirs = useMemo(() => {
    const query = filterQuery.trim().toLowerCase();
    if (!query) return dirs;
    return dirs.filter((d) => d.toLowerCase().includes(query));
  }, [dirs, filterQuery]);

  const crumbs = fsBreadcrumbs(browsePath);

  // Shortcut icon helper
  function getShortcutIcon(id: string) {
    switch (id) {
      case 'home':
        return '~';
      case 'desktop':
        return 'dt';
      case 'downloads':
        return '↓';
      case 'documents':
        return 'doc';
      default:
        return '/';
    }
  }

  // Check if a drive is current
  function isDriveActive(drive: string) {
    const upperBrowse = browsePath.toUpperCase();
    const upperDrive = drive.toUpperCase();
    return upperBrowse.startsWith(upperDrive);
  }

  return (
    <div
      class={'modal-overlay' + (overlayClass ? ` ${overlayClass}` : '')}
      {...backdropDismiss}
    >
      <div class="modal-card cwd-picker-modal">
        <div class="modal-header">
          <h3>{title || t('cwd.title')}</h3>
          <span class="modal-sub" style="margin-left:auto">{subtitle ?? t('cwd.affectsSession')}</span>
        </div>

        <div class="modal-body">
          {/* Path input */}
          <div class="field-group">
            <span class="modal-label">{t('cwd.path')}</span>
            <div class="field-row">
              <input
                ref={inputRef}
                type="text"
                class="menu-input"
                value={inputPath}
                onInput={(e) => setInputPath((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => {
                  // 忽略输入法组字阶段的回车（选词确认），避免误触发跳转。
                  if (e.isComposing) return;
                  if (e.key === 'Enter') handleJump();
                }}
                placeholder="~/..."
              />
              <button class="btn btn-primary" onClick={handleJump}>
                {t('cwd.jump')}
              </button>
            </div>
            <p class="field-hint">
              {t('cwd.hintBefore')} <code>~</code> {t('cwd.hintAfter')}
            </p>
          </div>

          {/* Quick access & drives bar */}
          {(shortcuts.length > 0 || drives.length > 0) && (
            <div class="cwd-quick-bar">
              {/* Storage drives */}
              {drives.map((d) => (
                <button
                  key={d}
                  type="button"
                  class={'cwd-quick-chip' + (isDriveActive(d) ? ' active' : '')}
                  title={`${t('cwd.drives')}: ${d}`}
                  onClick={() => handleDriveClick(d)}
                >
                  <span>{d}</span>
                </button>
              ))}

              {/* System shortcuts */}
              {shortcuts.map((s) => (
                <button
                  key={s.id}
                  type="button"
                  class="cwd-quick-chip"
                  title={s.path}
                  onClick={() => handleShortcutClick(s.path)}
                >
                  <span>{getShortcutIcon(s.id)}</span>
                  <span>{s.name}</span>
                </button>
              ))}
            </div>
          )}

          {/* Directory browser */}
          <div class="dir-browser">
            {/* Breadcrumb row */}
            <div class="dir-breadcrumb">
              {crumbs.map((crumb, i) => (
                <span key={i}>
                  <span
                    onClick={() => handleBreadcrumbClick(crumb.fullPath)}
                    class={'dir-crumb' + (i === crumbs.length - 1 ? ' current' : '')}
                  >
                    {crumb.label}
                  </span>
                  {i < crumbs.length - 1 && <span> / </span>}
                </span>
              ))}
            </div>

            {/* Instant Filter Bar */}
            {dirs.length > 5 && (
              <div class="dir-filter-bar">
                <span style="opacity:0.6;font-size:11px;">/</span>
                <input
                  type="text"
                  class="dir-filter-input"
                  placeholder={t('cwd.filter')}
                  value={filterQuery}
                  onInput={(e) => setFilterQuery((e.target as HTMLInputElement).value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Escape') setFilterQuery('');
                  }}
                />
                {filterQuery && (
                  <button
                    type="button"
                    style="background:none;border:none;cursor:pointer;opacity:0.6;font-size:11px;padding:0 2px;color:inherit;"
                    onClick={() => setFilterQuery('')}
                    title="Clear filter"
                  >
                    ✕
                  </button>
                )}
                <span class="dir-filter-count">
                  {filterQuery ? `${filteredDirs.length}/${dirs.length}` : `${dirs.length}`}
                </span>
              </div>
            )}

            {/* Subdirectories list */}
            <div class="dir-list">
              {dirLoading && <div class="dir-note">{t('cwd.loading')}</div>}
              {dirError && <div class="dir-note error">{dirError}</div>}
              {!dirLoading && !dirError && dirs.length === 0 && (
                <div class="dir-note">{t('cwd.noSubdirs')}</div>
              )}
              {!dirLoading && !dirError && dirs.length > 0 && filteredDirs.length === 0 && (
                <div class="dir-note">{t('cwd.noMatches')}</div>
              )}
              {!dirLoading &&
                filteredDirs.map((d) => (
                  <button key={d} class="dir-item" onClick={() => handleSubdirClick(d)}>
                    <span>/</span>
                    <span>{d}</span>
                  </button>
                ))}
            </div>

            {/* New folder creation */}
            <div class="cwd-newfolder">
              <input
                type="text"
                class="menu-input"
                placeholder={t('cwd.folderName')}
                value={newFolder}
                onInput={(e) => {
                  setNewFolder((e.target as HTMLInputElement).value);
                  setMkdirError(null);
                }}
                onKeyDown={(e) => {
                  if (e.isComposing) return;
                  if (e.key === 'Enter') handleCreateFolder();
                }}
              />
              <button class="btn btn-primary" onClick={handleCreateFolder}>
                {t('cwd.create')}
              </button>
            </div>
            {mkdirError && <div class="dir-note error">{mkdirError}</div>}
          </div>

          {/* Recent projects */}
          {projects.length > 0 && (
            <div class="field-group cwd-recent-projects">
              <span class="modal-label">{t('cwd.recentProjects')}</span>
              <div class="cwd-recent-list">
                {projects.slice(0, 6).map((p) => {
                  const cleanDir = stripExtendedPathPrefix(p.working_dir || '');
                  const isCurrent = cleanDir === browsePath;
                  return (
                    <div
                      key={p.hash}
                      class={'list-row' + (isCurrent ? ' active' : '')}
                      onClick={() => handleProjectClick(cleanDir)}
                    >
                      <span class="mono" style="flex:1;min-width:0">{cleanDir}</span>
                      {isCurrent && <span class="badge">● {t('cwd.current')}</span>}
                      <button
                        type="button"
                        title={t('cwd.removeRecent')}
                        aria-label={t('cwd.removeRecent')}
                        style="background:none;border:none;cursor:pointer;padding:2px 4px;opacity:0.6;font-size:12px;margin-left:auto;color:inherit;"
                        onClick={(e) => handleDeleteProject(p.hash, e)}
                      >
                        ✕
                      </button>
                    </div>
                  );
                })}
              </div>
            </div>
          )}
        </div>

        <div class="modal-footer">
          <button class="btn" onClick={onClose}>
            {t('cwd.cancel')}
          </button>
          <button class="btn btn-primary" onClick={handleConfirm} disabled={confirming}>
            {t('cwd.confirm')}
          </button>
        </div>
      </div>
    </div>
  );
}
