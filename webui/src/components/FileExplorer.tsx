import { useState, useEffect, useCallback, useMemo, useRef } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { ChevronRight, LoaderCircle } from 'lucide-react';
import {
  fetchFsTree,
  fetchFsSearch,
  fetchFsLocate,
  revealInFileExplorer,
  fetchFsAction,
  type FsEntry,
  type FsSearchResult,
  type FsLocateItem,
} from '../api';
import { useSettings } from '../settings';
import { showToast } from './Toast';
import { ConfirmDialog } from './ConfirmDialog';
import { FileTypeIcon } from './FileIcons';
import { menuPointFromEvent } from '../lib/menuPosition';
import { isLoopbackHost } from '../lib/displayPath';
import { copyTextToClipboard } from '../lib/clipboard';
import { getCachedDirectoryTree, saveCachedDirectoryTree } from '../lib/sessionCache';

export interface FileExplorerProps {
  cwd?: string;
  onOpenFile?: (filePath: string, line?: number) => void;
  activeFilePath?: string | null;
}

interface TreeNode {
  name: string;
  path: string;
  is_dir: boolean;
  expanded?: boolean;
  loading?: boolean;
  children?: TreeNode[];
  loaded?: boolean;
  is_ignored?: boolean;
}

// 模块级内存热缓存（按 cwd 索引，提供 0ms 瞬间秒开）
const explorerMemoryCache = new Map<string, TreeNode[]>();
const STORAGE_PREFIX = 'jeikcode:explorer_tree:';
const STORAGE_KEY_EXPANDED_PATHS = 'jeikcode:explorer_expanded:';
const STORAGE_KEY_SELECTED_PATHS = 'jeikcode:explorer_selected:';

function getSavedExpandedPaths(rootPath: string): Set<string> {
  try {
    const raw = localStorage.getItem(STORAGE_KEY_EXPANDED_PATHS + rootPath);
    if (raw) {
      const list = JSON.parse(raw);
      if (Array.isArray(list)) return new Set(list);
    }
  } catch {}
  return new Set();
}

function saveExpandedPaths(rootPath: string, set: Set<string>) {
  try {
    localStorage.setItem(STORAGE_KEY_EXPANDED_PATHS + rootPath, JSON.stringify(Array.from(set)));
  } catch {}
}

function getSavedSelectedPaths(rootPath: string): { paths: string[]; lastPath: string | null } | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY_SELECTED_PATHS + rootPath);
    if (raw) {
      const parsed = JSON.parse(raw);
      if (parsed && Array.isArray(parsed.paths)) return parsed;
    }
  } catch {}
  return null;
}

function saveSelectedPaths(rootPath: string, paths: string[], lastPath: string | null) {
  try {
    localStorage.setItem(STORAGE_KEY_SELECTED_PATHS + rootPath, JSON.stringify({ paths, lastPath }));
  } catch {}
}

function getCachedTree(cwd: string): TreeNode[] | null {
  const mem = explorerMemoryCache.get(cwd);
  if (mem) return mem;
  try {
    if (typeof window !== 'undefined' && window.sessionStorage) {
      const raw = window.sessionStorage.getItem(STORAGE_PREFIX + cwd);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed)) {
          explorerMemoryCache.set(cwd, parsed);
          return parsed;
        }
      }
    }
  } catch {}
  return null;
}

function setCachedTree(cwd: string, tree: TreeNode[]) {
  explorerMemoryCache.set(cwd, tree);
  try {
    if (typeof window !== 'undefined' && window.sessionStorage) {
      window.sessionStorage.setItem(STORAGE_PREFIX + cwd, JSON.stringify(tree));
    }
  } catch {}
}

interface GroupedSearchResults {
  file: string;
  fileName: string;
  items: FsSearchResult[];
  expanded: boolean;
}

export function FileExplorer({ cwd, onOpenFile, activeFilePath }: FileExplorerProps) {
  const { t } = useSettings();
  const rootPath = cwd || '.';

  const [tree, setTree] = useState<TreeNode[]>(() => getCachedTree(rootPath) || []);
  const [loading, setLoading] = useState(false);
  const [filterQuery, setFilterQuery] = useState('');
  const [searchMode, setSearchMode] = useState<'tree' | 'search'>('tree');

  // 高性能全项目文件/目录定位与相对路径搜索状态
  const [locateResults, setLocateResults] = useState<FsLocateItem[]>([]);
  const [locateLoading, setLocateLoading] = useState(false);
  const [selectedLocateIdx, setSelectedLocateIdx] = useState(0);

  // VSCode 经典搜索与替换控件状态
  const [searchQuery, setSearchQuery] = useState('');
  const [replaceQuery, setReplaceQuery] = useState('');
  const [replaceOpen, setReplaceOpen] = useState(false);
  const [matchCase, setMatchCase] = useState(false);
  const [matchWholeWord, setMatchWholeWord] = useState(false);
  const [useRegex, setUseRegex] = useState(false);
  const [preserveCase, setPreserveCase] = useState(false);

  // 搜索结果
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchResults, setSearchResults] = useState<FsSearchResult[]>([]);
  const [expandedFiles, setExpandedFiles] = useState<Set<string>>(new Set());

  const searchInputRef = useRef<HTMLInputElement>(null);
  const replaceInputRef = useRef<HTMLInputElement>(null);
  const containerRef = useRef<HTMLDivElement>(null);

  // 右键上下文菜单与多选状态 (支持持久化记忆选中项与展开项)
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    node: TreeNode;
    targets: string[];
  } | null>(null);
  const [expandedPaths, setExpandedPaths] = useState<Set<string>>(() => getSavedExpandedPaths(rootPath));
  const savedSelected = useMemo(() => getSavedSelectedPaths(rootPath), [rootPath]);
  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(() => {
    if (savedSelected?.paths && savedSelected.paths.length > 0) {
      return new Set(savedSelected.paths);
    }
    if (activeFilePath) return new Set([activeFilePath]);
    return new Set();
  });
  const [lastSelectedPath, setLastSelectedPath] = useState<string | null>(() => {
    return savedSelected?.lastPath || activeFilePath || null;
  });
  const [deleteModal, setDeleteModal] = useState<{
    open: boolean;
    paths: string[];
  }>({ open: false, paths: [] });
  const [renameModal, setRenameModal] = useState<{
    open: boolean;
    node: TreeNode | null;
    currentName: string;
  }>({ open: false, node: null, currentName: '' });

  // 选区变化时同步持久化
  useEffect(() => {
    saveSelectedPaths(rootPath, Array.from(selectedPaths), lastSelectedPath);
  }, [selectedPaths, lastSelectedPath, rootPath]);

  // 高性能文件/目录全量索引与相对路径搜索过滤 (支持绝对/相对路径定位与文件名搜索双模)
  useEffect(() => {
    const q = filterQuery.trim();
    if (!q) {
      setLocateResults([]);
      setLocateLoading(false);
      return;
    }
    let cancelled = false;
    setLocateLoading(true);
    const timer = setTimeout(() => {
      fetchFsLocate(q, rootPath)
        .then((res) => {
          if (!cancelled) {
            setLocateResults(res.results || []);
            setSelectedLocateIdx(0);
          }
        })
        .catch(() => {
          if (!cancelled) setLocateResults([]);
        })
        .finally(() => {
          if (!cancelled) setLocateLoading(false);
        });
    }, 80);

    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [filterQuery, rootPath]);

  // 响应外部传入的激活文件路径
  useEffect(() => {
    if (activeFilePath) {
      setSelectedPaths((prev) => {
        const next = new Set(prev);
        next.add(activeFilePath);
        return next;
      });
      setLastSelectedPath(activeFilePath);
    }
  }, [activeFilePath]);

  // 智能递归轻量同步已展开的各层节点（对齐 Git 面板的 Single-flight 与 0ms 热恢复机制）
  const treeRef = useRef(tree);
  treeRef.current = tree;

  const refreshTree = useCallback(async (isSilent = true) => {
    if (!isSilent) setLoading(true);
    try {
      const res = await fetchFsTree(rootPath);
      const currentTree = treeRef.current;

      const syncNodes = async (entries: FsEntry[], oldNodes: TreeNode[], parentIgnored = false): Promise<TreeNode[]> => {
        const result: TreeNode[] = [];
        for (const e of entries) {
          const old = oldNodes.find((n) => n.path === e.path);
          const isExpanded = Boolean(old?.expanded);
          let children = old?.children;
          let loaded = Boolean(old?.loaded);

          const isBuiltinIgnored = e.name === 'target' || e.name === 'node_modules' || e.name === 'dist' || e.name.startsWith('.');
          const isIgnored = e.is_ignored === true
            ? true
            : e.is_ignored === false
              ? false
              : (parentIgnored || isBuiltinIgnored);

          if (e.is_dir && isExpanded) {
            try {
              const subRes = await fetchFsTree(e.path);
              children = await syncNodes(subRes.entries, old?.children || [], isIgnored);
              loaded = true;
            } catch {}
          }

          result.push({
            name: e.name,
            path: e.path,
            is_dir: e.is_dir,
            expanded: isExpanded,
            loading: false,
            children: e.is_dir ? (children || []) : undefined,
            loaded,
            is_ignored: isIgnored,
          });
        }
        return result;
      };

      const updated = await syncNodes(res.entries, currentTree);
      setTree(updated);
      setCachedTree(rootPath, updated);
    } catch {
      // 容错静默
    } finally {
      if (!isSilent) setLoading(false);
    }
  }, [rootPath]);

  // 对齐 Git 面板：监听窗口回焦 (focus)、页面可见性恢复 (visibilitychange)、Agent 写文件完成 (jeikcode:worktree_touch)、.gitignore 变动 (jeikcode:gitignore_touch)
  useEffect(() => {
    let timer: number | null = null;
    const scheduleRefresh = (forceCleanCache = false) => {
      if (typeof document !== 'undefined' && document.visibilityState !== 'visible') return;
      if (timer !== null) window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        timer = null;
        if (forceCleanCache) {
          setCachedTree(rootPath, []);
          void saveCachedDirectoryTree(rootPath, []);
        }
        void refreshTree(true);
      }, forceCleanCache ? 200 : 500); // 针对 gitignore 变更给予 200ms 高优先级刷新
    };

    const onWorktreeOrFocus = () => scheduleRefresh(false);
    const onGitIgnoreTouch = () => scheduleRefresh(true);

    window.addEventListener('focus', onWorktreeOrFocus);
    document.addEventListener('visibilitychange', onWorktreeOrFocus);
    window.addEventListener('jeikcode:worktree_touch', onWorktreeOrFocus);
    window.addEventListener('jeikcode:gitignore_touch', onGitIgnoreTouch);

    return () => {
      if (timer !== null) window.clearTimeout(timer);
      window.removeEventListener('focus', onWorktreeOrFocus);
      document.removeEventListener('visibilitychange', onWorktreeOrFocus);
      window.removeEventListener('jeikcode:worktree_touch', onWorktreeOrFocus);
      window.removeEventListener('jeikcode:gitignore_touch', onGitIgnoreTouch);
    };
  }, [refreshTree, rootPath]);

  // 加载根目录
  const loadRoot = useCallback(async (force = false) => {
    if (!force) {
      const cached = getCachedTree(rootPath);
      if (cached && cached.length > 0) {
        setTree(cached);
        return;
      }
      void getCachedDirectoryTree<TreeNode[]>(rootPath).then((idbTree) => {
        if (idbTree && idbTree.length > 0) {
          setTree(idbTree);
          setLoading(false);
        }
      });
    }
    setLoading(true);
    try {
      const res = await fetchFsTree(rootPath);
      const populateNodes = async (entries: FsEntry[], parentIgnored = false): Promise<TreeNode[]> => {
        const list: TreeNode[] = [];
        for (const e of entries) {
          const isBuiltinIgnored = e.name === 'target' || e.name === 'node_modules' || e.name === 'dist' || e.name.startsWith('.');
          // 若父目录被忽略，子项默认继承忽略；若后端显式返回 is_ignored === false (命中 ! 白名单)，则恢复正常色
          const isIgnored = e.is_ignored === true
            ? true
            : e.is_ignored === false
              ? false
              : (parentIgnored || isBuiltinIgnored);

          const isExp = e.is_dir && expandedPaths.has(e.path);
          let subChildren: TreeNode[] | undefined = e.is_dir ? [] : undefined;
          let isLoaded = false;
          if (isExp) {
            try {
              const subRes = await fetchFsTree(e.path);
              subChildren = await populateNodes(subRes.entries, isIgnored);
              isLoaded = true;
            } catch {}
          }
          list.push({
            name: e.name,
            path: e.path,
            is_dir: e.is_dir,
            expanded: isExp,
            loading: false,
            children: subChildren,
            loaded: isLoaded,
            is_ignored: isIgnored,
          });
        }
        return list;
      };

      const nodes = await populateNodes(res.entries);
      setTree(nodes);
      setCachedTree(rootPath, nodes);
      void saveCachedDirectoryTree(rootPath, nodes);
    } catch (err: any) {
      showToast(err?.message || 'Failed to load file tree', 'error');
    } finally {
      setLoading(false);
    }
  }, [rootPath]);

  useEffect(() => {
    void loadRoot();
  }, [loadRoot]);

  // 节点展开 / 折叠
  const toggleNode = async (node: TreeNode) => {
    if (!node.is_dir) {
      onOpenFile?.(node.path);
      return;
    }

    if (node.expanded) {
      node.expanded = false;
      setExpandedPaths((prev) => {
        const next = new Set(prev);
        next.delete(node.path);
        saveExpandedPaths(rootPath, next);
        return next;
      });
      const nextTree = [...tree];
      setTree(nextTree);
      setCachedTree(rootPath, nextTree);
      return;
    }

    node.expanded = true;
    setExpandedPaths((prev) => {
      const next = new Set(prev);
      next.add(node.path);
      saveExpandedPaths(rootPath, next);
      return next;
    });
    if (!node.loaded) {
      node.loading = true;
      setTree([...tree]);
      try {
        const res = await fetchFsTree(node.path);
        const parentIgnored = Boolean(node.is_ignored);
        node.children = res.entries.map((e) => {
          const isBuiltinIgnored = e.name === 'target' || e.name === 'node_modules' || e.name === 'dist' || e.name.startsWith('.');
          const isIgnored = e.is_ignored === true
            ? true
            : e.is_ignored === false
              ? false
              : (parentIgnored || isBuiltinIgnored);
          return {
            name: e.name,
            path: e.path,
            is_dir: e.is_dir,
            expanded: false,
            loading: false,
            children: e.is_dir ? [] : undefined,
            loaded: false,
            is_ignored: isIgnored,
          };
        });
        node.loaded = true;
      } catch (err: any) {
        showToast(err?.message || 'Failed to read directory', 'error');
      } finally {
        node.loading = false;
      }
    }
    const nextTree = [...tree];
    setTree(nextTree);
    setCachedTree(rootPath, nextTree);
    void saveCachedDirectoryTree(rootPath, nextTree);
  };

  const revealAndExpandToPath = useCallback(
    async (targetPath: string, isDir: boolean) => {
      const normTarget = targetPath.replace(/\\/g, '/');
      const normRoot = rootPath.replace(/\\/g, '/').replace(/\/+$/, '');

      // 选中目标
      setSelectedPaths(new Set([normTarget]));
      setLastSelectedPath(normTarget);

      if (normTarget.startsWith(normRoot)) {
        const rel = normTarget.slice(normRoot.length).replace(/^\/+/, '');
        const segments = rel.split('/');
        const dirSegments = isDir ? segments : segments.slice(0, -1);

        const pathsToExpand = new Set(expandedPaths);
        let curr = normRoot;
        for (const seg of dirSegments) {
          curr = `${curr}/${seg}`;
          pathsToExpand.add(curr);
        }
        setExpandedPaths(pathsToExpand);
        saveExpandedPaths(rootPath, pathsToExpand);
        void refreshTree(true);
      }

      setTimeout(() => {
        const el = containerRef.current?.querySelector(`[title*="${normTarget}"]`) as HTMLElement | null;
        if (el) {
          el.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
        }
      }, 180);
    },
    [rootPath, expandedPaths, refreshTree],
  );

  const handleSelectLocateItem = useCallback(
    async (item: FsLocateItem) => {
      if (!item.is_dir) {
        onOpenFile?.(item.path);
      }
      await revealAndExpandToPath(item.path, item.is_dir);
    },
    [onOpenFile, revealAndExpandToPath],
  );

  // 快捷键监听：仅当焦点在资源管理器范围内时，按 Ctrl+F 调出搜索，Ctrl+H 调出替换
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      const root = containerRef.current;
      if (!root) return;
      const target = e.target as HTMLElement | null;
      const isInside = Boolean(
        (target && root.contains(target)) ||
        (document.activeElement && root.contains(document.activeElement))
      );
      if (!isInside) return;

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f' && !e.shiftKey) {
        e.preventDefault();
        e.stopPropagation();
        setSearchMode('search');
        setTimeout(() => searchInputRef.current?.focus(), 50);
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'h') {
        e.preventDefault();
        e.stopPropagation();
        setSearchMode('search');
        setReplaceOpen(true);
        setTimeout(() => replaceInputRef.current?.focus(), 50);
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, []);

  // 执行全局搜索
  const executeGlobalSearch = useCallback(async () => {
    if (!searchQuery.trim()) return;
    setSearchLoading(true);
    try {
      const res = await fetchFsSearch(searchQuery.trim(), rootPath);
      const results = res.results || [];
      setSearchResults(results);
      // 默认全部展开各个文件
      const allFilePaths = new Set(results.map((r) => r.file));
      setExpandedFiles(allFilePaths);
    } catch (err: any) {
      showToast(err?.message || 'Search failed', 'error');
    } finally {
      setSearchLoading(false);
    }
  }, [searchQuery, rootPath]);

  // 按文件对搜索结果进行分组
  const groupedResults = useMemo(() => {
    const map = new Map<string, FsSearchResult[]>();
    for (const r of searchResults) {
      const list = map.get(r.file) || [];
      list.push(r);
      map.set(r.file, list);
    }
    const groups: GroupedSearchResults[] = [];
    for (const [file, items] of map.entries()) {
      groups.push({
        file,
        fileName: file.split(/[\\/]/).pop() || file,
        items,
        expanded: expandedFiles.has(file),
      });
    }
    return groups;
  }, [searchResults, expandedFiles]);

  const toggleGroupExpand = (file: string) => {
    setExpandedFiles((prev) => {
      const next = new Set(prev);
      if (next.has(file)) next.delete(file);
      else next.add(file);
      return next;
    });
  };

  // 收集当前树中所有展开可见的节点（用于 Shift 连续范围选择）
  const collectVisibleNodes = useCallback((nodes: TreeNode[], acc: TreeNode[] = []): TreeNode[] => {
    for (const node of nodes) {
      acc.push(node);
      if (node.is_dir && node.expanded && node.children) {
        collectVisibleNodes(node.children, acc);
      }
    }
    return acc;
  }, []);

  const handleRowClick = (node: TreeNode, e: MouseEvent) => {
    if (e.ctrlKey || e.metaKey) {
      // Ctrl + 左键：多选切换，绝不在画布打开文件或折叠文件夹
      e.preventDefault();
      e.stopPropagation();
      setSelectedPaths((prev) => {
        const next = new Set(prev);
        if (next.has(node.path)) {
          next.delete(node.path);
        } else {
          next.add(node.path);
        }
        return next;
      });
      setLastSelectedPath(node.path);
      return;
    }

    if (e.shiftKey && lastSelectedPath) {
      // Shift + 左键：连续范围选择
      e.preventDefault();
      e.stopPropagation();
      const visible = collectVisibleNodes(tree);
      const startIdx = visible.findIndex((n) => n.path === lastSelectedPath);
      const endIdx = visible.findIndex((n) => n.path === node.path);
      if (startIdx !== -1 && endIdx !== -1) {
        const from = Math.min(startIdx, endIdx);
        const to = Math.max(startIdx, endIdx);
        const rangePaths = visible.slice(from, to + 1).map((n) => n.path);
        setSelectedPaths((prev) => {
          const next = new Set(prev);
          for (const p of rangePaths) next.add(p);
          return next;
        });
        return;
      }
    }

    // Alt + 左键：显式主编辑器入口，绕过智能路由。
    if (e.altKey && !node.is_dir) {
      e.preventDefault();
      e.stopPropagation();
      setSelectedPaths(new Set([node.path]));
      setLastSelectedPath(node.path);
      onOpenFile?.(node.path);
      return;
    }

    // 普通左键单击：选中单项；文件交给全局智能路由，目录则展开/折叠
    setSelectedPaths(new Set([node.path]));
    setLastSelectedPath(node.path);
    if (node.is_dir) {
      void toggleNode(node);
    } else {
      // Chat 根据欢迎页/右侧折叠/移动端常驻面板决定打开到主编辑器还是右侧预览。
      window.dispatchEvent(new CustomEvent('jeikcode:explorer_open_file', {
        detail: { filePath: node.path, fileName: node.name },
      }));
    }
  };

  // 双击文件始终进主编辑器；单击已经打开智能预览，双击再定位到可编辑标签。
  const handleRowDoubleClick = (node: TreeNode, e: MouseEvent) => {
    if (node.is_dir) return;
    e.preventDefault();
    e.stopPropagation();
    onOpenFile?.(node.path);
  };

  const handleContextMenu = (node: TreeNode, e: MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    let currentSelected = selectedPaths;
    if (!selectedPaths.has(node.path)) {
      currentSelected = new Set([node.path]);
      setSelectedPaths(currentSelected);
      setLastSelectedPath(node.path);
    }
    const { left: x, top: y } = menuPointFromEvent(e.clientX, e.clientY, 190, 220);

    setContextMenu({
      x,
      y,
      node,
      targets: Array.from(currentSelected),
    });
  };

  const triggerRename = (node: TreeNode) => {
    setContextMenu(null);
    setRenameModal({
      open: true,
      node,
      currentName: node.name,
    });
  };

  const executeRename = async (node: TreeNode, newName: string) => {
    const trimmed = (newName || '').trim();
    if (!trimmed || trimmed === node.name) {
      setRenameModal({ open: false, node: null, currentName: '' });
      return;
    }
    if (/[\\/:*?"<>|]/.test(trimmed)) {
      showToast(t('explorer.invalidName'), 'error');
      return;
    }
    try {
      await fetchFsAction('rename', {
        path: node.path,
        new_name: trimmed,
      });
      setRenameModal({ open: false, node: null, currentName: '' });
      showToast(t('explorer.renameSuccess', { name: trimmed }), 'success');
      void refreshTree(true);
      window.dispatchEvent(new CustomEvent('jeikcode:worktree_touch'));
    } catch (err: any) {
      showToast(t('explorer.renameFailed', { error: err?.message || err }), 'error');
    }
  };

  const triggerDeleteConfirm = (paths: string[]) => {
    if (paths.length === 0) return;
    setContextMenu(null);
    setDeleteModal({
      open: true,
      paths,
    });
  };

  const executeDelete = async (paths: string[]) => {
    setDeleteModal({ open: false, paths: [] });
    let successCount = 0;
    let failCount = 0;
    for (const p of paths) {
      try {
        await fetchFsAction('delete', { path: p });
        successCount += 1;
      } catch {
        failCount += 1;
      }
    }
    setSelectedPaths(new Set());
    setLastSelectedPath(null);
    if (successCount > 0) {
      showToast(t('explorer.deleteSuccess', { n: successCount }), 'success');
      void refreshTree(true);
      window.dispatchEvent(new CustomEvent('jeikcode:worktree_touch'));
    }
    if (failCount > 0) {
      showToast(t('explorer.deleteFailed', { n: failCount }), 'error');
    }
  };

  // 快捷键监听：按 Delete 或 Ctrl+D 触发删除，按 F2 触发重命名
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      const activeTag = (document.activeElement?.tagName || '').toLowerCase();
      if (activeTag === 'input' || activeTag === 'textarea') return;

      if (e.key === 'F2') {
        const targetPath = lastSelectedPath || (selectedPaths.size === 1 ? Array.from(selectedPaths)[0] : null);
        if (targetPath) {
          const visible = collectVisibleNodes(tree);
          const found = visible.find((n) => n.path === targetPath);
          if (found) {
            e.preventDefault();
            e.stopPropagation();
            triggerRename(found);
            return;
          }
        }
      }

      const isDeleteKey = e.key === 'Delete';
      const isCtrlD = (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'd' && !e.shiftKey && !e.altKey;
      if (isDeleteKey || isCtrlD) {
        if (selectedPaths.size > 0) {
          e.preventDefault();
          e.stopPropagation();
          triggerDeleteConfirm(Array.from(selectedPaths));
        }
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [selectedPaths, lastSelectedPath, tree, collectVisibleNodes]);

  // 关闭右键菜单
  useEffect(() => {
    const handleClose = () => setContextMenu(null);
    window.addEventListener('click', handleClose);
    window.addEventListener('jeikcode:zoom_change', handleClose);
    return () => {
      window.removeEventListener('click', handleClose);
      window.removeEventListener('jeikcode:zoom_change', handleClose);
    };
  }, []);

  // 递归渲染树节点
  const renderNode = (node: TreeNode, depth = 0) => {
    const isSelected = selectedPaths.has(node.path);
    const isActive = activeFilePath === node.path;
    const isIgnored = Boolean(node.is_ignored);
    return (
      <div key={node.path} class="file-tree-item-wrap">
        <div
          class={
            'file-tree-row' +
            (isSelected ? ' selected' : '') +
            (isActive ? ' active' : '') +
            (isIgnored ? ' is-ignored' : '')
          }
          style={{ paddingLeft: `${8 + depth * 14}px` }}
          draggable={!node.is_dir}
          onDragStart={(e) => {
            if (node.is_dir) return;
            const ext = node.name.split('.').pop() || 'FILE';
            const data = {
              id: `editor_${node.path}`,
              filePath: node.path,
              fileName: node.name,
              fileStatus: ext.slice(0, 3).toUpperCase(),
            };
            (window as any).__jeikcode_dragged_tab = data;
            e.dataTransfer?.setData('application/jeikcode-tab', JSON.stringify(data));
            e.dataTransfer?.setData('text/plain', node.path);
            if (e.dataTransfer) {
              e.dataTransfer.effectAllowed = 'all';
            }
          }}
          onDragEnd={() => {
            (window as any).__jeikcode_dragged_tab = null;
          }}
          onClick={(e) => handleRowClick(node, e)}
          onDblClick={(e) => handleRowDoubleClick(node, e)}
          onContextMenu={(e) => handleContextMenu(node, e)}
          title={isIgnored ? `${node.path} (git-ignored)` : node.path}
        >
          {node.is_dir && (
            <span class={'file-tree-caret' + (node.expanded ? ' expanded' : '')}>
              {node.loading ? (
                <LoaderCircle size={12} strokeWidth={2} class="file-tree-spinner" aria-hidden="true" />
              ) : (
                <ChevronRight size={12} strokeWidth={2} aria-hidden="true" />
              )}
            </span>
          )}
          {!node.is_dir && <span class="file-tree-caret-empty" />}
          <span class="file-tree-icon">
            <FileTypeIcon name={node.name} isDir={node.is_dir} expanded={Boolean(node.expanded)} size={15} />
          </span>
          <span class="file-tree-name">{node.name}</span>
        </div>
        {node.is_dir && node.expanded && node.children && (
          <div class="file-tree-children">
            {node.children.map((c) => renderNode(c, depth + 1))}
          </div>
        )}
      </div>
    );
  };

  return (
    <div class="file-explorer-root" ref={containerRef} tabIndex={0}>
      {/* 资源管理器内部顶部栏 */}
      <div class="file-explorer-header">
        <div class="file-explorer-title-row">
          <span class="file-explorer-title">
            {searchMode === 'search' ? (t('explorer.search') || '搜索') : (t('explorer.title') || '资源管理器')}
          </span>
          <div class="file-explorer-header-actions">
            <button
              type="button"
              class={'explorer-mode-btn' + (searchMode === 'tree' ? ' active' : '')}
              onClick={() => setSearchMode('tree')}
              title={t('explorer.files') || '文件列表'}
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" aria-hidden="true">
                <path d="M1.8 4c0-.55.45-1 1-1h3l1.4 1.5h5c.55 0 1 .45 1 1V12c0 .55-.45 1-1 1h-9.4c-.55 0-1-.45-1-1V4z" />
              </svg>
            </button>
            <button
              type="button"
              class={'explorer-mode-btn' + (searchMode === 'search' ? ' active' : '')}
              onClick={() => {
                setSearchMode('search');
                setTimeout(() => searchInputRef.current?.focus(), 50);
              }}
              title="全局搜索与替换 (Ctrl+F / Ctrl+H)"
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true">
                <circle cx="7" cy="7" r="4.5" />
                <path d="M10.5 10.5L14 14" />
              </svg>
            </button>
            <button
              type="button"
              class="explorer-mode-btn"
              onClick={() => {
                setCachedTree(rootPath, []);
                void saveCachedDirectoryTree(rootPath, []);
                void loadRoot(true);
              }}
              title="刷新文件树"
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9" />
                <path d="M13.5 2.5V6h-3.5" />
              </svg>
            </button>
          </div>
        </div>

        {/* 树视图下的文件名快速过滤与相对路径定位 */}
        {searchMode === 'tree' && (
          <div class="file-filter-box">
            <div class="search-input-wrapper">
              <input
                type="text"
                class="vscode-search-field"
                placeholder={t('explorer.filterPlaceholder') || '按名称或相对路径快速过滤定位…'}
                value={filterQuery}
                onInput={(e) => setFilterQuery((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => {
                  if (e.key === 'ArrowDown') {
                    e.preventDefault();
                    setSelectedLocateIdx((i) => Math.min(locateResults.length - 1, i + 1));
                  } else if (e.key === 'ArrowUp') {
                    e.preventDefault();
                    setSelectedLocateIdx((i) => Math.max(0, i - 1));
                  } else if (e.key === 'Enter') {
                    e.preventDefault();
                    if (locateResults[selectedLocateIdx]) {
                      void handleSelectLocateItem(locateResults[selectedLocateIdx]);
                    }
                  } else if (e.key === 'Escape') {
                    setFilterQuery('');
                  }
                }}
              />
              {filterQuery && (
                <div class="search-field-actions">
                  <button
                    type="button"
                    class="search-clear-btn"
                    onClick={() => setFilterQuery('')}
                    title="清空输入"
                  >
                    ×
                  </button>
                </div>
              )}
            </div>
          </div>
        )}

        {/* VSCode 经典高保真全局搜索与替换面板 (对齐用户截图) */}
        {searchMode === 'search' && (
          <div class="vscode-search-panel-box">
            {/* 搜索行 */}
            <div class="search-input-wrapper">
              <input
                ref={searchInputRef}
                type="text"
                class="vscode-search-field"
                placeholder="搜索 (使用 ↑↓ 查看历史记录)"
                value={searchQuery}
                onInput={(e) => setSearchQuery((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => e.key === 'Enter' && void executeGlobalSearch()}
              />
              <div class="search-field-actions">
                {searchQuery && (
                  <button
                    type="button"
                    class="search-clear-btn"
                    onClick={() => {
                      setSearchQuery('');
                      setSearchResults([]);
                      searchInputRef.current?.focus();
                    }}
                    title="清空输入"
                  >
                    ×
                  </button>
                )}
                <button
                  type="button"
                  class={'search-toggle-btn' + (matchCase ? ' active' : '')}
                  onClick={() => setMatchCase((v) => !v)}
                  title="区分大小写 (Alt+C)"
                >
                  Aa
                </button>
                <button
                  type="button"
                  class={'search-toggle-btn' + (matchWholeWord ? ' active' : '')}
                  onClick={() => setMatchWholeWord((v) => !v)}
                  title="全字匹配 (Alt+W)"
                >
                  ab
                </button>
                <button
                  type="button"
                  class={'search-toggle-btn' + (useRegex ? ' active' : '')}
                  onClick={() => setUseRegex((v) => !v)}
                  title="使用正则表达式 (Alt+R)"
                >
                  .*
                </button>
              </div>
            </div>

            {/* 替换行折叠控制 */}
            <div class="replace-toggle-row">
              <button
                type="button"
                class="replace-arrow-btn"
                onClick={() => setReplaceOpen((v) => !v)}
                title="切换替换"
              >
                <ChevronRight
                  size={12}
                  strokeWidth={2}
                  class={'explorer-chevron' + (replaceOpen ? ' expanded' : '')}
                  aria-hidden="true"
                />
              </button>
              {replaceOpen && (
                <div class="search-input-wrapper" style={{ flex: 1 }}>
                  <input
                    ref={replaceInputRef}
                    type="text"
                    class="vscode-search-field"
                    placeholder="替换"
                    value={replaceQuery}
                    onInput={(e) => setReplaceQuery((e.target as HTMLInputElement).value)}
                  />
                  <div class="search-field-actions">
                    {replaceQuery && (
                      <button
                        type="button"
                        class="search-clear-btn"
                        onClick={() => {
                          setReplaceQuery('');
                          replaceInputRef.current?.focus();
                        }}
                        title="清空输入"
                      >
                        ×
                      </button>
                    )}
                    <button
                      type="button"
                      class={'search-toggle-btn' + (preserveCase ? ' active' : '')}
                      onClick={() => setPreserveCase((v) => !v)}
                      title="保留大小写 (Alt+P)"
                    >
                      AB
                    </button>
                    <button
                      type="button"
                      class="search-toggle-btn"
                      onClick={() => showToast(t('editor.replaceAllSuccess', { n: 0 }), 'success')}
                      title="全部替换 (Ctrl+Alt+Enter)"
                    >
                      ALL
                    </button>
                  </div>
                </div>
              )}
            </div>
          </div>
        )}
      </div>

      {/* 核心内容区 */}
      <div class="file-explorer-body">
        {searchMode === 'tree' ? (
          filterQuery.trim() ? (
            locateLoading ? (
              <div class="file-tree-loading">
                <span class="git-spinner" />
                <span>正在高性能搜索与路径定位中...</span>
              </div>
            ) : locateResults.length > 0 ? (
              <div class="file-locate-list">
                <div class="file-locate-summary">
                  <span>共找到 {locateResults.length} 个匹配项 (按 Enter 即可快速定位/打开)</span>
                </div>
                {locateResults.map((item, idx) => {
                  const isSelected = idx === selectedLocateIdx;
                  return (
                    <div
                      key={item.path}
                      class={'file-locate-row' + (isSelected ? ' selected' : '')}
                      onClick={() => void handleSelectLocateItem(item)}
                      title={`${item.path} (点击打开并定位)`}
                    >
                      <span class="file-tree-icon">
                        <FileTypeIcon name={item.name} isDir={item.is_dir} size={15} />
                      </span>
                      <span class="file-locate-name">{item.name}</span>
                      <span class="file-locate-relpath" title={item.rel_path}>{item.rel_path}</span>
                      <span class="file-locate-badge">{item.is_dir ? 'DIR' : 'FILE'}</span>
                    </div>
                  );
                })}
              </div>
            ) : (
              <div class="file-tree-empty">未找到匹配的文件或路径</div>
            )
          ) : loading ? (
            <div class="file-tree-loading">
              <span class="git-spinner" />
              <span>加载文件列表中...</span>
            </div>
          ) : (
            <div class="file-tree-list">
              {tree.map((n) => renderNode(n, 0))}
              {tree.length === 0 && <div class="file-tree-empty">无匹配文件</div>}
            </div>
          )
        ) : (
          /* VSCode 经典树状搜索结果展示 (按文件折叠，带匹配总数徽标与行高亮) */
          <div class="vscode-search-results-tree">
            {searchLoading ? (
              <div class="file-tree-loading">
                <span class="git-spinner" />
                <span>全局搜索匹配中...</span>
              </div>
            ) : searchResults.length > 0 ? (
              <>
                <div class="search-summary-bar">
                  <span>{`${groupedResults.length} 文件中有 ${searchResults.length} 个结果`}</span>
                  <a
                    class="search-summary-action"
                    onClick={() => {
                      if (searchResults[0]) onOpenFile?.(searchResults[0].file, searchResults[0].line);
                    }}
                  >
                    在编辑器中打开
                  </a>
                </div>

                <div class="search-groups-container">
                  {groupedResults.map((group) => (
                    <div key={group.file} class="search-file-group">
                      <div
                        class="search-file-group-header"
                        draggable={true}
                        onDragStart={(e) => {
                          const ext = group.fileName.split('.').pop() || 'FILE';
                          const data = {
                            id: `editor_${group.file}`,
                            filePath: group.file,
                            fileName: group.fileName,
                            fileStatus: ext.slice(0, 3).toUpperCase(),
                          };
                          (window as any).__jeikcode_dragged_tab = data;
                          e.dataTransfer?.setData('application/jeikcode-tab', JSON.stringify(data));
                          e.dataTransfer?.setData('text/plain', group.file);
                          if (e.dataTransfer) {
                            e.dataTransfer.effectAllowed = 'all';
                          }
                        }}
                        onDragEnd={() => {
                          (window as any).__jeikcode_dragged_tab = null;
                        }}
                        onClick={() => toggleGroupExpand(group.file)}
                      >
                        <span class={'group-caret' + (group.expanded ? ' expanded' : '')}>
                          <ChevronRight size={12} strokeWidth={2} aria-hidden="true" />
                        </span>
                        <span class="group-file-icon">
                          <FileTypeIcon name={group.fileName} size={14} />
                        </span>
                        <span class="group-file-name" title={group.file}>{group.fileName}</span>
                        <span class="group-match-count">{group.items.length}</span>
                      </div>

                      {group.expanded && (
                        <div class="search-file-items">
                          {group.items.map((item, idx) => (
                            <div
                              key={idx}
                              class="search-match-line-row"
                              onClick={() => onOpenFile?.(item.file, item.line)}
                              title={`${item.file}:${item.line}`}
                            >
                              <span class="match-line-num">{item.line}</span>
                              <span class="match-line-text">{item.content}</span>
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  ))}
                </div>
              </>
            ) : (
              <div class="file-tree-empty">
                {searchQuery ? '未找到任何匹配结果' : '输入搜索词并按 Enter 开始全局搜索'}
              </div>
            )}
          </div>
        )}
      </div>

      {/* 右键上下文菜单 (createPortal 挂在 document.body，防溢出且防缩放坐标漂移) */}
      {contextMenu && typeof document !== 'undefined' && createPortal(
        <div
          class="file-context-menu"
          style={{ top: `${contextMenu.y}px`, left: `${contextMenu.x}px` }}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            class="context-menu-btn"
            onClick={async () => {
              const targetPath = contextMenu.node.path;
              setContextMenu(null);
              try {
                await revealInFileExplorer(targetPath);
                showToast(t('explorer.revealInOs'), 'success');
              } catch {
                // 系统外壳调用失败时静默忽略
              }
            }}
          >
            {t('explorer.revealInOs')}
          </button>
          <button
            type="button"
            class="context-menu-btn"
            onClick={() => {
              const normFull = contextMenu.node.path.replace(/\\/g, '/');
              const normBase = rootPath.replace(/\\/g, '/');
              let rel = normFull;
              if (normFull === normBase) {
                rel = '.';
              } else if (normFull.startsWith(normBase + '/')) {
                rel = normFull.slice(normBase.length + 1);
              } else if (normFull.startsWith(normBase)) {
                rel = normFull.slice(normBase.length).replace(/^\//, '');
              }
              void copyTextToClipboard(rel).then((ok) => {
                showToast(ok ? t('explorer.copyRelativePath') : t('copy.failed'), ok ? 'success' : 'error');
              });
              setContextMenu(null);
            }}
          >
            {t('explorer.copyRelativePath')}
          </button>
          <button
            type="button"
            class="context-menu-btn"
            onClick={() => {
              const fullPath = contextMenu.node.path;
              void copyTextToClipboard(fullPath).then((ok) => {
                showToast(ok ? t('explorer.copyFullPath') : t('copy.failed'), ok ? 'success' : 'error');
              });
              setContextMenu(null);
            }}
          >
            {t('explorer.copyFullPath')}
          </button>
          <button
            type="button"
            class="context-menu-btn"
            onClick={() => {
              const name = contextMenu.node.name;
              const successLabel = contextMenu.node.is_dir ? t('explorer.copyFolderName') : t('explorer.copyFileName');
              void copyTextToClipboard(name).then((ok) => {
                showToast(ok ? successLabel : t('copy.failed'), ok ? 'success' : 'error');
              });
              setContextMenu(null);
            }}
          >
            {contextMenu.node.is_dir ? t('explorer.copyFolderName') : t('explorer.copyFileName')}
          </button>
          <button
            type="button"
            class="context-menu-btn"
            onClick={() => triggerRename(contextMenu.node)}
          >
            <span>{t('explorer.rename')}</span>
          </button>
          <div class="context-menu-divider" />
          <button
            type="button"
            class="context-menu-btn context-menu-danger"
            onClick={() => triggerDeleteConfirm(contextMenu.targets || [contextMenu.node.path])}
          >
            <span>{contextMenu.targets && contextMenu.targets.length > 1 ? t('explorer.deleteCount', { n: String(contextMenu.targets.length) }) : t('explorer.delete')}</span>
          </button>
        </div>,
        document.body,
      )}

      {/* 重命名弹窗 */}
      {renameModal.open && renameModal.node && (
        <ConfirmDialog
          title={renameModal.node.is_dir ? t('explorer.renameFolderTitle') : t('explorer.renameFileTitle')}
          body={t('explorer.renamePrompt')}
          icon="edit"
          confirmLabel={t('common.confirm') || '确定'}
          cancelLabel={t('common.cancel') || '取消'}
          danger={false}
          input={{
            defaultValue: renameModal.currentName,
            placeholder: t('explorer.renamePlaceholder'),
          }}
          onConfirm={(val) => {
            if (renameModal.node) {
              void executeRename(renameModal.node, val || '');
            }
          }}
          onClose={() => setRenameModal({ open: false, node: null, currentName: '' })}
        />
      )}

      {/* 删除确认弹窗 */}
      {deleteModal.open && (
        <ConfirmDialog
          title={t('explorer.deleteConfirmTitle')}
          body={
            deleteModal.paths.length > 1
              ? t('explorer.deleteMultiConfirm', { n: String(deleteModal.paths.length) })
              : t('explorer.deleteSingleConfirm', { name: deleteModal.paths[0]?.split(/[\\/]/).pop() || deleteModal.paths[0] })
          }
          confirmLabel={t('explorer.delete')}
          cancelLabel={t('common.cancel') || '取消'}
          danger={true}
          onConfirm={() => executeDelete(deleteModal.paths)}
          onClose={() => setDeleteModal({ open: false, paths: [] })}
        />
      )}
    </div>
  );
}
