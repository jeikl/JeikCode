import DOMPurify from 'dompurify';
import { fileUriToPath, preserveFileLinks } from '../lib/markdownFileUri';
import { useMemo, useRef, useEffect, useLayoutEffect, useState } from 'preact/hooks';
import { render } from 'preact';
import { createPortal } from 'preact/compat';
import { markdownToHtml } from '../lib/markdownRender';
import { highlightCode } from '../lib/codeHighlight';
import { isCommitHash } from '../lib/markdownCommit';
import { enhanceMarkdownTables } from '../lib/markdownTables';
import { MermaidDiagram } from './MermaidDiagram';
import { useSettings } from '../settings';
import { showToast } from './Toast';
import { isLoopbackHost, parseFilePathAndLines } from '../lib/displayPath';
import { revealInFileExplorer, revealInFileExplorerWithFallback, openFileWithOs } from '../api';
import { morphMarkdownRoot, stampEnhancedTableSnapshots } from '../lib/markdownMorph';
import { enhanceMarkdownBidi } from '../lib/markdownBidi';
import { getPageZoom } from '../lib/pageZoom';
import { shouldDismissPopoverOnScroll } from '../lib/scrollDismiss';
import { recordPerfSpan, reportPerfCrash } from '../lib/perfMonitor';
import { copyTextToClipboard } from '../lib/clipboard';
import {
  isFilePathSnippet,
  isLikelyDirPath,
  isSystemDefaultAppFile,
  computeFileContextMenuPosition,
} from '../lib/markdownPathSnippet';

export {
  isFilePathSnippet,
  isLikelyDirPath,
  isSystemDefaultAppFile,
  computeFileContextMenuPosition,
} from '../lib/markdownPathSnippet';

export { preprocessMarkdown, markdownToHtml } from '../lib/markdownRender';

export function highlightHtml(html: string, search: string, activeIdx?: number): { html: string; count: number } {
  if (!search.trim()) return { html, count: 0 };
  const parser = new DOMParser();
  const doc = parser.parseFromString(html, 'text/html');
  const walk = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT, null);
  const nodes: Text[] = [];
  let node: Node | null;
  while ((node = walk.nextNode())) {
    nodes.push(node as Text);
  }
  const searchLower = search.toLowerCase();
  let matchCount = 0;
  for (const textNode of nodes) {
    const text = textNode.nodeValue ?? '';
    if (!text.toLowerCase().includes(searchLower)) continue;

    const parent = textNode.parentNode;
    if (!parent) continue;

    const parentTag = (parent as HTMLElement).tagName?.toLowerCase();
    if (parentTag === 'script' || parentTag === 'style') continue;

    const newFragment = doc.createDocumentFragment();
    let lastIndex = 0;
    let index = text.toLowerCase().indexOf(searchLower);
    while (index !== -1) {
      if (index > lastIndex) {
        newFragment.appendChild(doc.createTextNode(text.substring(lastIndex, index)));
      }
      const mark = doc.createElement('mark');
      const isCurrent = activeIdx !== undefined && matchCount === activeIdx;
      mark.className = 'msg-search-highlight' + (isCurrent ? ' is-current-match' : '');
      mark.setAttribute('data-match-idx', String(matchCount));
      mark.textContent = text.substring(index, index + search.length);
      newFragment.appendChild(mark);
      matchCount++;
      lastIndex = index + search.length;
      index = text.toLowerCase().indexOf(searchLower, lastIndex);
    }
    if (lastIndex < text.length) {
      newFragment.appendChild(doc.createTextNode(text.substring(lastIndex)));
    }
    parent.replaceChild(newFragment, textNode);
  }
  return { html: doc.body.innerHTML, count: matchCount };
}

// 路径归一化函数：兼容 Windows 盘符路径与 POSIX 路径
function normalizePath(rawPath: string): string {
  const norm = rawPath.trim().replace(/^['"`]|['"`]$/g, '').replace(/\\/g, '/');
  const lineCleaned = norm.replace(/:\d+(?::\d+)?$/, '');
  const hasDrive = /^[a-zA-Z]:/.test(lineCleaned);
  const parts = lineCleaned.split('/');
  const stack: string[] = [];
  for (const p of parts) {
    if (!p || p === '.') continue;
    if (p === '..') stack.pop();
    else stack.push(p);
  }
  return (hasDrive ? '' : lineCleaned.startsWith('/') ? '/' : '') + stack.join('/');
}

// 转换为项目相对路径
function toRelativePath(absPath: string, cwd?: string): string {
  const normAbs = absPath.trim().replace(/\\/g, '/');
  if (!cwd) return normAbs;
  const normCwd = cwd.trim().replace(/\\/g, '/').replace(/\/+$/, '');
  if (normAbs.toLowerCase().startsWith(normCwd.toLowerCase() + '/')) {
    return normAbs.slice(normCwd.length + 1);
  }
  return normAbs;
}

// 解析目标文件路径 (全面支持 Windows/POSIX 绝对路径与基于 basePath / cwd 的相对路径)
function resolveTargetFile(href: string, basePath?: string, cwd?: string): string {
  const clean = href.trim().replace(/^['"`]|['"`]$/g, '').replace(/\\/g, '/');
  const hasDrive = /^[a-zA-Z]:/.test(clean);
  const isPosixAbs = clean.startsWith('/') && !clean.startsWith('//');

  // 1. 如果是绝对路径
  if (hasDrive || isPosixAbs) {
    return normalizePath(clean);
  }

  // 2. 如果是相对路径
  let anchorDir = '';
  if (basePath) {
    const normBase = basePath.replace(/\\/g, '/');
    anchorDir = normBase.substring(0, normBase.lastIndexOf('/'));
  } else if (cwd) {
    anchorDir = cwd.replace(/\\/g, '/');
  }

  if (anchorDir) {
    return normalizePath(anchorDir + '/' + clean.replace(/^\.\//, ''));
  }
  return normalizePath(clean);
}

// 在 HTML 注入 DOM 之前，统一将相对图片 src 预重写为 /fs/raw 流式接口，根治离开久了图片 404 与休眠裂图问题！
function rewriteImageSources(html: string, basePath?: string, cwd?: string): string {
  // 纯文本/代码块消息不含 <img> 时直接跳过 DOMParser，避免每次渲染分配整棵虚拟 DOM
  if (!html.includes('<img')) return html;
  const parser = new DOMParser();
  const doc = parser.parseFromString(html, 'text/html');
  const imgNodes = doc.querySelectorAll('img');
  if (imgNodes.length === 0) return html;

  imgNodes.forEach((img) => {
    const src = img.getAttribute('src');
    if (!src || /^(https?:|data:|\/\/|\/fs\/raw|fs\/raw)/i.test(src)) return;
    const resolvedAbs = resolveTargetFile(src, basePath, cwd);
    img.setAttribute('src', `/fs/raw?path=${encodeURIComponent(resolvedAbs)}`);
    img.setAttribute('loading', 'lazy');
  });
  return doc.body.innerHTML;
}

function commitHashForCode(code: HTMLElement, root: HTMLElement): string | null {
  if (code.closest('pre, a') || !root.contains(code)) return null;
  const block = code.closest('p, li, td, th, blockquote, h1, h2, h3, h4, h5, h6') || code.parentElement;
  if (!block) return null;
  const before = document.createRange();
  before.selectNodeContents(block);
  before.setEndBefore(code);
  const after = document.createRange();
  after.selectNodeContents(block);
  after.setStartAfter(code);
  const hash = (code.textContent || '').trim();
  return isCommitHash(hash, before.toString(), after.toString()) ? hash : null;
}

/** Deepest trailing text node of a rendered markdown root (append target). */
function lastTextNode(root: Element): Text | null {
  let node: Node | null = root.lastChild;
  while (node) {
    if (node.nodeType === Node.TEXT_NODE) return node as Text;
    if (node.lastChild) {
      node = node.lastChild;
      continue;
    }
    while (node && node !== root && !node.previousSibling) node = node.parentNode;
    if (!node || node === root) return null;
    node = node.previousSibling;
  }
  return null;
}

export function Markdown({
  content,
  search,
  basePath,
  cwd,
  activeSearchIndex,
  onMatchCountChange,
  targetContext = 'chat',
}: {
  content: string;
  search?: string;
  basePath?: string;
  cwd?: string;
  activeSearchIndex?: number;
  onMatchCountChange?: (count: number) => void;
  targetContext?: 'main' | 'right' | 'chat';
}) {
  const { theme, effectiveTheme, lang, t } = useSettings();
  const isDark = effectiveTheme ? effectiveTheme === 'dark' : (theme === 'dark');

  const rootRef = useRef<HTMLDivElement>(null);
  // 表格列宽拖拽的 a11y 文案：用 ref 传给命令式增强器，避免语言切换时重建表格。
  const tableLabelsRef = useRef({ resize: '', reset: '' });
  tableLabelsRef.current = {
    resize: t('markdown.resizeColumn'),
    reset: t('markdown.resetColumnWidth'),
  };

  const { renderedHtml, matchCount } = useMemo(() => {
    const raw = markdownToHtml(content ?? '', { highlight: true });
    // SECURITY: model output is untrusted — sanitize before injecting as HTML.
    const sanitized = DOMPurify.sanitize(preserveFileLinks(raw), {
      ADD_TAGS: ['mark', 'math', 'annotation', 'semantics', 'mrow', 'mi', 'mo', 'mn', 'ms', 'mtext', 'mspace', 'mfrac', 'msqrt', 'mroot', 'msub', 'msup', 'msubsup', 'munder', 'mover', 'munderover', 'mtable', 'mtr', 'mtd', 'mstyle'],
      ADD_ATTR: ['data-match-idx', 'id', 'data-alt-id', 'data-copy', 'data-mermaid-code', 'class', 'checked', 'disabled', 'type', 'align', 'start', 'colspan', 'rowspan', 'style', 'aria-hidden', 'encoding', 'target', 'rel'],
    });

    // 在 HTML 渲染前将相对图片直转为 /fs/raw 绝对地址
    const prepped = rewriteImageSources(sanitized, basePath, cwd);

    if (search && search.trim()) {
      const res = highlightHtml(prepped, search);
      return { renderedHtml: res.html, matchCount: res.count };
    }
    return { renderedHtml: prepped, matchCount: 0 };
  }, [content, search, basePath, cwd]);

  /**
   * Streaming markdown must NOT replace the whole subtree on every token.
   * A plain-text append only extends the last text node; keeping the nodes
   * (and their layout) intact is what stops the per-character vertical
   * jitter, the collapsed images, and the "formatting flickers while
   * streaming" symptom. Structural changes still fall back to innerHTML.
   */
  const appliedHtmlRef = useRef<string | null>(null);
  const pendingClickRef = useRef<{
    x: number;
    y: number;
    fileUri: string | null;
    href: string | null;
    codeText: string | null;
    commitHash: string | null;
  } | null>(null);
  useLayoutEffect(() => {
    const root = rootRef.current;
    if (!root) return;
    const next = renderedHtml;
    const prev = appliedHtmlRef.current;
    appliedHtmlRef.current = next;
    if (prev === null) {
      const t0 = performance.now();
      try {
        root.innerHTML = next;
        enhanceMarkdownTables(root, tableLabelsRef.current);
        stampEnhancedTableSnapshots(root);
        enhanceMarkdownBidi(root);
      } catch (err) {
        reportPerfCrash('markdown_render', err instanceof Error ? err.message : String(err), err instanceof Error ? err.stack || '' : '');
      }
      const elapsed = performance.now() - t0;
      if (elapsed >= 5 || next.length >= 32 * 1024) {
        recordPerfSpan('markdown_inner_html', elapsed, next.length);
      }
      return;
    }
    if (prev === next) return;
    // Pure append of inactive text: extend the trailing text node only.
    if (prev.length > 0 && next.startsWith(prev) && prev[prev.length - 1] !== '>') {
      const suffix = next.slice(prev.length);
      if (suffix && suffix.length <= 64 && !/[<>&"'*_`\[\]#|~{}$\\]/.test(suffix)) {
        const tail = lastTextNode(root);
        if (tail) {
          tail.appendData(suffix);
          return;
        }
      }
    }
    // 增量修补 DOM：保留未变更的链接/胶囊/段落节点，避免流式输出期间点击丢失。
    if (morphMarkdownRoot(root, next)) {
      enhanceMarkdownTables(root, tableLabelsRef.current);
      stampEnhancedTableSnapshots(root);
    }
    enhanceMarkdownBidi(root);
  }, [renderedHtml]);

  useEffect(() => {
    onMatchCountChange?.(matchCount);
  }, [matchCount, onMatchCountChange]);

  // 语言切换后刷新已有列宽拖拽把手的提示文案（表格 DOM 本身不重建）。
  useEffect(() => {
    const root = rootRef.current;
    if (!root) return;
    root.querySelectorAll<HTMLElement>('.md-col-resizer').forEach((handle) => {
      handle.setAttribute('aria-label', tableLabelsRef.current.resize);
      handle.title = tableLabelsRef.current.reset;
    });
  }, [lang]);

  // 当前激活选中的匹配项切换时，添加 .is-current-match 并平滑滚动居中定位！
  useEffect(() => {
    if (!rootRef.current) return;
    const marks = rootRef.current.querySelectorAll<HTMLElement>('.msg-search-highlight');
    marks.forEach((m, idx) => {
      if (activeSearchIndex !== undefined && idx === activeSearchIndex) {
        m.classList.add('is-current-match');
        m.scrollIntoView({ behavior: 'smooth', block: 'center' });
      } else {
        m.classList.remove('is-current-match');
      }
    });
  }, [activeSearchIndex, renderedHtml]);

  // 水合挂载 MermaidDiagram 交互矢量图组件
  useEffect(() => {
    if (!rootRef.current) return;

    const mountNodes = rootRef.current.querySelectorAll<HTMLElement>('.mermaid-diagram-mount');
    const mountedElements: HTMLElement[] = [];

    mountNodes.forEach((node) => {
      const rawCode = node.getAttribute('data-mermaid-code');
      if (!rawCode) return;
      try {
        const decoded = decodeURIComponent(rawCode);
        render(
          <MermaidDiagram code={decoded} isDark={isDark} t={t} />,
          node,
        );
        mountedElements.push(node);
      } catch (err) {
        console.warn('[Markdown] Failed to mount MermaidDiagram:', err);
      }
    });

    return () => {
      for (const node of mountedElements) {
        try {
          render(null, node);
        } catch {}
      }
    };
  }, [renderedHtml, isDark, lang, basePath]);

  // 智能扫描并标记画布上的文件引用胶囊徽章与 Web 链接，赋予高级胶囊动效、手形与无障碍聚焦
  // useLayoutEffect：类名必须在本次绘制前落好，否则每个 token 会先画一帧无徽章、
  // 再画一帧有徽章（两帧布局差 = 流式期间的“格式抖动”）。
  useLayoutEffect(() => {
    if (!rootRef.current) return;
    const codes = rootRef.current.querySelectorAll<HTMLElement>(':not(pre) > code');
    codes.forEach((code) => {
      const text = (code.textContent || '').trim();
      const commitHash = targetContext === 'chat' ? commitHashForCode(code, rootRef.current!) : null;
      if (code.classList.contains('commit-hash-badge') && !commitHash) {
        code.classList.remove('commit-hash-badge', 'file-path-badge');
        code.removeAttribute('title');
        code.removeAttribute('tabindex');
        code.removeAttribute('role');
      }
      if (commitHash) {
        code.classList.add('file-path-badge', 'commit-hash-badge');
        code.setAttribute('title', `${t('commit.files')}: ${commitHash}`);
        code.setAttribute('tabindex', '0');
        code.setAttribute('role', 'link');
      } else if (/^(https?:|\/\/)/i.test(text) || /^www\./i.test(text)) {
        code.classList.add('file-path-badge', 'web-link-badge');
        code.setAttribute('title', `${text} (${t('preview.clickToOpenExternal')})`);
        code.setAttribute('tabindex', '0');
        code.setAttribute('role', 'link');
      } else if (isFilePathSnippet(text)) {
        code.classList.add('file-path-badge');
        const isDir = isLikelyDirPath(text);
        if (isDir) {
          code.classList.add('dir-path-badge');
          code.setAttribute(
            'title',
            t('preview.dirBadgeTooltip', { text, action: t('preview.clickToOpenDir') }) ||
              `${text} (${t('preview.clickToOpenDir')})`,
          );
        } else if (isSystemDefaultAppFile(text)) {
          code.classList.add('system-app-badge');
          code.setAttribute(
            'title',
            t('preview.systemAppBadgeTooltip', {
              text,
              action: t('preview.openWithDefaultApp'),
            }) || `${text} (${t('preview.openWithDefaultApp')})`,
          );
        } else {
          code.setAttribute(
            'title',
            t('preview.fileBadgeTooltip', {
              text,
              preview: t('preview.clickToPreview'),
              main: t('preview.openInMain'),
            }) || `${text} (${t('preview.clickToPreview')}, Ctrl+Click: ${t('preview.openInMain')})`,
          );
        }
        code.setAttribute('tabindex', '0');
        code.setAttribute('role', 'button');
      }
    });

    const links = rootRef.current.querySelectorAll<HTMLElement>('a[href], a[data-file-uri]');
    links.forEach((a) => {
      a.classList.add('markdown-link-pill');
      const fileUri = a.dataset.fileUri;
      const href = fileUri ? (fileUriToPath(fileUri) || '') : (a.getAttribute('href') || '');
      if (fileUri ? !!href : (href && !href.startsWith('#') && !/^(https?:|mailto:|\/\/)/i.test(href))) {
        const isDir = isLikelyDirPath(href);
        if (isDir) {
          a.classList.add('dir-path-badge');
          a.setAttribute(
            'title',
            t('preview.dirBadgeTooltip', { text: href, action: t('preview.clickToOpenDir') }) ||
              `${href} (${t('preview.clickToOpenDir')})`,
          );
        } else if (isSystemDefaultAppFile(href)) {
          a.classList.add('system-app-badge');
          a.setAttribute(
            'title',
            t('preview.systemAppBadgeTooltip', {
              text: href,
              action: t('preview.openWithDefaultApp'),
            }) || `${href} (${t('preview.openWithDefaultApp')})`,
          );
        } else {
          a.setAttribute(
            'title',
            t('preview.fileBadgeTooltip', {
              text: href,
              preview: t('preview.clickToPreview'),
              main: t('preview.openInMain'),
            }) || `${href} (${t('preview.clickToPreview')}, Ctrl+Click: ${t('preview.openInMain')})`,
          );
        }
      }
    });
  }, [renderedHtml, lang, t, targetContext]);

  // 离屏代码块高亮节点延迟回收：视口上下 600px 之外且非流式/非搜索的历史代码块
  // 暂将 `<span class="hl-*">` 合并为单文本节点（字体/行高/Copy 按钮不变，零滚动跳动与视觉削减）；
  // 滚动靠近视口时立即按原语言重新高亮，直接压掉数千个离屏 `<SPAN>` DOM 节点。
  useEffect(() => {
    const root = rootRef.current;
    if (!root || typeof IntersectionObserver === 'undefined') return;
    if (search && search.trim()) {
      root.querySelectorAll<HTMLElement>('pre > code[data-hl-deferred="1"]').forEach((code) => {
        const langMatch = code.className.match(/\blanguage-([\w+-]+)/);
        const langName = langMatch?.[1] ?? 'txt';
        const rawText = code.textContent ?? '';
        const safe = DOMPurify.sanitize(highlightCode(rawText, `snippet.${langName}`), {
          ALLOWED_TAGS: ['span'],
          ALLOWED_ATTR: ['class'],
        });
        code.innerHTML = safe;
        delete code.dataset.hlDeferred;
      });
      return;
    }
    if (root.closest('.is-live, .is-last, .is-search-open')) return;
    const codeNodes = Array.from(
      root.querySelectorAll<HTMLElement>('.code-block-wrapper pre > code[class*="language-"]'),
    ).filter((code) => code.childElementCount > 0 || code.dataset.hlDeferred === '1');
    if (codeNodes.length === 0) return;

    const scrollRoot = root.closest('.messages-container') || null;
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const code = entry.target as HTMLElement;
          if (code.closest('.is-live, .is-last, .is-search-open')) continue;
          if (entry.isIntersecting) {
            if (code.dataset.hlDeferred === '1') {
              const langMatch = code.className.match(/\blanguage-([\w+-]+)/);
              const langName = langMatch?.[1] ?? 'txt';
              const rawText = code.textContent ?? '';
              const safe = DOMPurify.sanitize(highlightCode(rawText, `snippet.${langName}`), {
                ALLOWED_TAGS: ['span'],
                ALLOWED_ATTR: ['class'],
              });
              code.innerHTML = safe;
              delete code.dataset.hlDeferred;
            }
          } else if (
            !document.hidden &&
            (scrollRoot ? scrollRoot.getClientRects().length > 0 : root.getClientRects().length > 0) &&
            code.dataset.hlDeferred !== '1' &&
            code.childElementCount > 0 &&
            !code.querySelector('mark')
          ) {
            code.textContent = code.textContent ?? '';
            code.dataset.hlDeferred = '1';
          }
        }
      },
      { root: scrollRoot, rootMargin: '600px 0px' },
    );
    for (const code of codeNodes) observer.observe(code);
    return () => observer.disconnect();
  }, [renderedHtml, search]);

  // 监听鼠标长按拖拽划词事件：拖选文字时光标自适应切换为点击形 (text)，松开即恢复；
  // 同步记录按下时的可点击目标快照，避免流式重排恰好在按下-松开间替换节点导致点击丢失。
  useEffect(() => {
    const root = rootRef.current;
    if (!root) return;

    let isMouseDown = false;
    let downX = 0;
    let downY = 0;
    let activeBadge: HTMLElement | null = null;

    const handleMouseDown = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      const clickable = target?.closest('a[data-file-uri], a[href], .file-preview-link, .file-path-badge, code') as HTMLElement | null;
      if (e.button === 0 && clickable) {
        pendingClickRef.current = {
          x: e.clientX,
          y: e.clientY,
          fileUri: clickable.dataset.fileUri || null,
          href: clickable.getAttribute('href') || clickable.dataset.filePath || null,
          codeText: clickable.tagName?.toLowerCase() === 'code' ? (clickable.textContent || '').trim() : null,
          commitHash: clickable.classList.contains('commit-hash-badge') ? (clickable.textContent || '').trim() : null,
        };
      } else {
        pendingClickRef.current = null;
      }

      const badge = target?.closest('.file-path-badge, a[href], a[data-file-uri]') as HTMLElement | null;
      if (badge) {
        isMouseDown = true;
        downX = e.clientX;
        downY = e.clientY;
        activeBadge = badge;
      }
    };

    const handleMouseMove = (e: MouseEvent) => {
      if (!isMouseDown || !activeBadge) return;
      const dx = Math.abs(e.clientX - downX);
      const dy = Math.abs(e.clientY - downY);
      if (dx > 3 || dy > 3) {
        activeBadge.classList.add('is-selecting');
      }
    };

    const handleMouseUp = () => {
      isMouseDown = false;
      if (activeBadge) {
        activeBadge.classList.remove('is-selecting');
        activeBadge = null;
      }
      setTimeout(() => {
        pendingClickRef.current = null;
      }, 0);
    };

    root.addEventListener('mousedown', handleMouseDown);
    window.addEventListener('mousemove', handleMouseMove);
    window.addEventListener('mouseup', handleMouseUp);

    return () => {
      root.removeEventListener('mousedown', handleMouseDown);
      window.removeEventListener('mousemove', handleMouseMove);
      window.removeEventListener('mouseup', handleMouseUp);
    };
  }, []);

  function openResolvedPreview(resolved: string, fileName: string, startLine?: number, endLine?: number) {
    if (targetContext === 'right') {
      // 右侧预览区点击：在右侧标签区打开，绝不跳去中间主舞台，互不干扰！
      window.dispatchEvent(new CustomEvent('jeikcode:preview:open_file', {
        detail: { filePath: resolved, fileName, startLine, endLine }
      }));
    } else if (targetContext === 'main') {
      // 中间主预览区点击：在中间主标签区打开，绝不跳去右侧，互不干扰！
      window.dispatchEvent(new CustomEvent('jeikcode:open_file', {
        detail: { path: resolved, startLine, endLine }
      }));
    } else {
      // 聊天主画布：交给 Chat 统一按「智能路由 + 模型回答修改文件默认动作」决定
      // 打开到右侧预览、右侧 diff、主编辑器或主舞台 working diff，并保留行定位。
      window.dispatchEvent(new CustomEvent('jeikcode:chat_open_file', {
        detail: { filePath: resolved, fileName, startLine, endLine }
      }));
    }
  }

  function handleLocalFileClick(rawHref: string, e: MouseEvent) {
    const { filePath: cleanHref, startLine, endLine } = parseFilePathAndLines(rawHref);
    const resolved = resolveTargetFile(cleanHref, basePath, cwd);
    const fileName = resolved.split(/[\\/]/).pop() || resolved;
    const isDir = isLikelyDirPath(cleanHref);
    const isLocalEnv = typeof window !== 'undefined' && isLoopbackHost(window.location.hostname);
    const previewFile = () => openResolvedPreview(resolved, fileName, startLine, endLine);

    // Ctrl / Cmd + 左键：本机（非 SSH/无头）一律打开系统资源管理器定位，异地或不可用环境保持预览
    if (e.ctrlKey || e.metaKey) {
      void revealInFileExplorerWithFallback({
        isLoopback: isLocalEnv,
        path: resolved,
        cwd,
        onRevealed: () => {
          showToast(t('preview.revealDirSuccess', { path: isDir ? cleanHref : fileName }), 'success');
        },
        onFallback: () => {
          if (!isDir) previewFile();
        },
        onError: (error) => {
          showToast(t('preview.revealDirFailed', { error: String(error) }), 'error');
        },
      });
      return;
    }

    if (e.altKey && !isDir) {
      window.dispatchEvent(new CustomEvent('jeikcode:open_file', {
        detail: { path: resolved, startLine, endLine }
      }));
      return;
    }

    // (B.1) 目录路径点击：本机在系统资源管理器中打开，远端/SSH 环境静默跳过
    if (isDir) {
      void revealInFileExplorerWithFallback({
        isLoopback: isLocalEnv,
        path: resolved,
        cwd,
        onRevealed: () => {
          showToast(t('preview.revealDirSuccess', { path: cleanHref }), 'success');
        },
        onFallback: () => {},
      });
      return;
    }

    // (B.2) 系统默认应用打开的文件 (.exe, .zip, .rar, .iso, .doc, .ppt, .xlsx 等程序/归档/办公文档/镜像)
    if (isSystemDefaultAppFile(cleanHref)) {
      if (!isLocalEnv) {
        previewFile();
        return;
      }
      void openFileWithOs(resolved, cwd)
        .then(() => {
          showToast(t('preview.openWithDefaultAppSuccess', { path: fileName }), 'success');
        })
        .catch((err: any) => {
          if (err?.unavailable) previewFile();
        });
      return;
    }

    previewFile();
  }

  function resolveClickableHref(el: HTMLElement): string {
    if (el.dataset.fileUri) {
      return fileUriToPath(el.dataset.fileUri) || '';
    }
    let href = el.getAttribute('href') || el.dataset.filePath || '';
    if (!href && el.tagName?.toLowerCase() === 'code') {
      const text = (el.textContent || '').trim();
      if (/^(https?:|\/\/)/i.test(text) || /^www\./i.test(text) || isFilePathSnippet(text)) {
        href = text;
      }
    }
    return href;
  }

  function onClick(e: MouseEvent) {
    const targetEl = e.target as HTMLElement;
    const pending = pendingClickRef.current;
    pendingClickRef.current = null;

    const clickable = targetEl?.closest('a[data-file-uri], a[href], .file-preview-link, code') as HTMLElement | null;
    let isFileUriTarget = !!clickable?.dataset.fileUri;
    let href = clickable ? resolveClickableHref(clickable) : '';

    if (!clickable && pending) {
      const dx = Math.abs(e.clientX - pending.x);
      const dy = Math.abs(e.clientY - pending.y);
      if (dx <= 4 && dy <= 4) {
        if (pending.fileUri) {
          isFileUriTarget = true;
          href = fileUriToPath(pending.fileUri) || '';
        } else if (pending.href) {
          href = pending.href;
        } else if (pending.codeText && (/^(https?:|\/\/)/i.test(pending.codeText) || /^www\./i.test(pending.codeText) || isFilePathSnippet(pending.codeText))) {
          href = pending.codeText;
        }
      }
    }

    const commitHash = targetContext === 'chat' && clickable?.tagName?.toLowerCase() === 'code'
      ? commitHashForCode(clickable, rootRef.current!)
      : !clickable && pending && Math.abs(e.clientX - pending.x) <= 4 && Math.abs(e.clientY - pending.y) <= 4
        ? pending.commitHash : null;
    if (commitHash && targetContext === 'chat') {
      if (window.getSelection()?.toString().trim()) return;
      e.preventDefault();
      e.stopPropagation();
      window.dispatchEvent(new CustomEvent('jeikcode:open_commit', { detail: { hash: commitHash, cwd } }));
      return;
    }

    if (isFileUriTarget) {
      if (window.getSelection()?.toString().trim()) return;
      e.preventDefault();
      e.stopPropagation();
      if (href) {
        handleLocalFileClick(href, e);
      }
      return;
    }

    // 1. 处理内部锚点平滑跳转（如 [中文更新日志](#-中文更新日志-chinese)）
    const anchor = (clickable?.matches('a[href^="#"]') ? clickable : targetEl?.closest('a[href^="#"]')) as HTMLAnchorElement | null;
    if (anchor || (!clickable && href.startsWith('#'))) {
      const rawHash = (anchor?.getAttribute('href') ?? href).slice(1);
      if (rawHash) {
        e.preventDefault();
        const hash = decodeURIComponent(rawHash);
        const altHash = hash.startsWith('-') ? hash.slice(1) : `-${hash}`;
        const container = (e.currentTarget as HTMLElement)?.closest('.messages-container') || document;
        let target = container.querySelector(`[id="${CSS.escape(hash)}"]`) ||
          container.querySelector(`[id="${CSS.escape(altHash)}"]`) ||
          container.querySelector(`[data-alt-id="${CSS.escape(hash)}"]`) ||
          container.querySelector(`[data-alt-id="${CSS.escape(altHash)}"]`);
        if (!target && container !== document) {
          target = document.querySelector(`[id="${CSS.escape(hash)}"]`) ||
            document.querySelector(`[id="${CSS.escape(altHash)}"]`);
        }
        if (target) {
          target.scrollIntoView({ behavior: 'smooth', block: 'start' });
        }
      }
      return;
    }

    // 2. 拦截文件引用链接、Markdown超链接与行内代码路径/链接识别
    if (href) {
      // (A) 外部 Web 链接：在系统默认原始浏览器中弹出打开 (Tauri 桌面壳自动由 on_new_window 接管)
      if (/^(https?:|\/\/)/i.test(href) || /^www\./i.test(href)) {
        const sel = window.getSelection()?.toString().trim();
        if (sel && sel.length > 0) {
          return;
        }

        e.preventDefault();
        e.stopPropagation();

        let targetUrl = href.trim();
        if (targetUrl.startsWith('//')) {
          targetUrl = 'https:' + targetUrl;
        } else if (/^www\./i.test(targetUrl)) {
          targetUrl = 'https://' + targetUrl;
        }

        try {
          window.open(targetUrl, '_blank', 'noopener,noreferrer');
        } catch {}
        return;
      }

      // (B) 本地文件路径引用：在预览或资源管理器打开
      if (!href.startsWith('#') && !/^(https?:|mailto:|\/\/)/i.test(href)) {
        // 如果用户正在划词选择复制文字，或者刚刚拖选了文字，绝不触发打开文件，保护复制体验
        const sel = window.getSelection()?.toString().trim();
        if (sel && sel.length > 0) {
          return;
        }

        e.preventDefault();
        e.stopPropagation();
        handleLocalFileClick(href, e);
        return;
      }
    }

    // 2. 点击图片：在全屏相册级灯箱中打开大图浏览，支持手机双指缩放与自由拖拽看细节
    const imgEl = targetEl?.closest('img') as HTMLImageElement | null;
    if (imgEl && imgEl.src) {
      e.preventDefault();
      e.stopPropagation();
      window.dispatchEvent(new CustomEvent('jeikcode:preview:image', {
        detail: { src: imgEl.src }
      }));
      return;
    }

    // 3. 处理代码块 Copy 按钮
    const copyBtn = targetEl?.closest('.copy-button') as HTMLElement | null;
    if (copyBtn?.dataset.copy) {
      const text = decodeURIComponent(copyBtn.dataset.copy);
      const prev = copyBtn.textContent;
      const mark = (ok: boolean) => {
        copyBtn.textContent = ok ? 'Copied' : 'Failed';
        setTimeout(() => {
          copyBtn.textContent = prev;
        }, 1200);
      };
      void copyTextToClipboard(text).then(mark);
    }
  }

  function onKeyDown(e: KeyboardEvent) {
    if (e.key === 'Enter') {
      const targetEl = e.target as HTMLElement;
      if (targetEl?.classList.contains('file-path-badge')) {
        targetEl.click();
      }
    }
  }

  const [fileBadgeMenu, setFileBadgeMenu] = useState<{
    x: number;
    y: number;
    filePath: string;
    relPath: string;
    fileName: string;
    isDir: boolean;
    isSystemApp?: boolean;
    startLine?: number;
    endLine?: number;
  } | null>(null);

  useEffect(() => {
    if (!fileBadgeMenu) return;
    const close = () => setFileBadgeMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setFileBadgeMenu(null);
    };
    const onScroll = (e: Event) => {
      if (shouldDismissPopoverOnScroll(e.target, rootRef.current)) {
        close();
      }
    };
    window.addEventListener('click', close);
    window.addEventListener('contextmenu', close);
    window.addEventListener('keydown', onKey);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', close);
    window.addEventListener('jeikcode:zoom_change', close);
    return () => {
      window.removeEventListener('click', close);
      window.removeEventListener('contextmenu', close);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', close);
      window.removeEventListener('jeikcode:zoom_change', close);
    };
  }, [fileBadgeMenu]);

  function onContextMenu(e: MouseEvent) {
    const targetEl = e.target as HTMLElement;
    // 无论是文件/目录胶囊、文件链接、还是 Markdown 文本中的相对/绝对路径，均完整支持右键上下文菜单
    const clickable = targetEl?.closest('a[href], .file-path-badge, .file-preview-link, code') as HTMLElement | null;
    if (clickable) {
      const fileUri = clickable.dataset.fileUri;
      let href = fileUri ? (fileUriToPath(fileUri) || '') : (clickable.getAttribute('href') || clickable.dataset.filePath || '');
      if (!href && clickable.tagName?.toLowerCase() === 'code') {
        const text = (clickable.textContent || '').trim();
        if (isFilePathSnippet(text)) {
          href = text;
        }
      }
      if (href && !href.startsWith('#') && !/^(https?:|\/\/)/i.test(href)) {
        e.preventDefault();
        e.stopPropagation();
        const { filePath: cleanHref, startLine, endLine } = parseFilePathAndLines(href);
        const resolved = resolveTargetFile(cleanHref, basePath, cwd);
        const fileName = resolved.split(/[\\/]/).pop() || resolved;
        const isDir = isLikelyDirPath(cleanHref);
        const isSystemApp = !isDir && isSystemDefaultAppFile(cleanHref);
        const relPath = toRelativePath(resolved, cwd);

        // 缩放比例感知与视口边界保护，杜绝缩放或高 DPR 下右键菜单位置漂移
        const zoom = getPageZoom() || 1.0;
        const pos = computeFileContextMenuPosition(
          e.clientX,
          e.clientY,
          zoom,
          isDir,
          window.innerWidth || 1024,
          window.innerHeight || 768,
        );

        setFileBadgeMenu({
          x: pos.x,
          y: pos.y,
          filePath: resolved,
          relPath,
          fileName,
          isDir,
          isSystemApp,
          startLine,
          endLine,
        });
      }
    }
  }

  /** 文件路径气泡右键菜单的复制条目（使用 HTTP-safe 剪贴板封装，支持远程非 HTTPS 访问）。 */
  const renderFileBadgeCopyItems = (relPath: string, filePath: string) => (
    <>
      <button
        type="button"
        class="context-menu-btn"
        onClick={() => {
          void copyTextToClipboard(relPath).then((ok) => {
            showToast(ok ? t('explorer.copyRelativePath') : t('copy.failed'), ok ? 'success' : 'error');
          });
          setFileBadgeMenu(null);
        }}
      >
        <span>{t('explorer.copyRelativePath')}</span>
      </button>
      <button
        type="button"
        class="context-menu-btn"
        onClick={() => {
          void copyTextToClipboard(filePath).then((ok) => {
            showToast(ok ? t('explorer.copyFullPath') : t('copy.failed'), ok ? 'success' : 'error');
          });
          setFileBadgeMenu(null);
        }}
      >
        <span>{t('explorer.copyFullPath')}</span>
      </button>
    </>
  );

  return (
    <>
      <div
        ref={rootRef}
        class="markdown-root assistant-message-content"
        onClick={onClick}
        onContextMenu={onContextMenu}
        onKeyDown={onKeyDown}
      />
      {fileBadgeMenu && typeof document !== 'undefined' && createPortal(
        <div
          class="file-context-menu"
          style={{ top: `${fileBadgeMenu.y}px`, left: `${fileBadgeMenu.x}px` }}
          onClick={(e) => e.stopPropagation()}
        >
          {fileBadgeMenu.isDir ? (
            <>
              <button
                type="button"
                class="context-menu-btn"
                onClick={() => {
                  revealInFileExplorer(fileBadgeMenu.filePath, cwd)
                    .then(() => {
                      showToast(t('preview.revealDirSuccess', { path: fileBadgeMenu.fileName }), 'success');
                    })
                    .catch(() => {
                      // 系统外壳调用失败时静默忽略
                    });
                  setFileBadgeMenu(null);
                }}
              >
                <span>{t('preview.openDirInExplorer')}</span>
              </button>
              <div class="context-menu-divider" />
              {renderFileBadgeCopyItems(fileBadgeMenu.relPath, fileBadgeMenu.filePath)}
            </>
          ) : fileBadgeMenu.isSystemApp ? (
            <>
              <button
                type="button"
                class="context-menu-btn"
                onClick={() => {
                  openFileWithOs(fileBadgeMenu.filePath, cwd)
                    .then(() => {
                      showToast(t('preview.openWithDefaultAppSuccess', { path: fileBadgeMenu.fileName }), 'success');
                    })
                    .catch(() => {
                      // 系统外壳调用失败时静默忽略
                    });
                  setFileBadgeMenu(null);
                }}
              >
                <span>{t('preview.openWithDefaultApp')}</span>
              </button>
              <button
                type="button"
                class="context-menu-btn"
                onClick={() => {
                  revealInFileExplorer(fileBadgeMenu.filePath, cwd)
                    .then(() => {
                      showToast(t('explorer.revealInOs'), 'success');
                    })
                    .catch(() => {
                      // 系统外壳调用失败时静默忽略
                    });
                  setFileBadgeMenu(null);
                }}
              >
                <span>{t('preview.revealFileInExplorer')}</span>
              </button>
              <button
                type="button"
                class="context-menu-btn"
                onClick={() => {
                  window.dispatchEvent(new CustomEvent('jeikcode:preview:open_file', {
                    detail: {
                      filePath: fileBadgeMenu.filePath,
                      fileName: fileBadgeMenu.fileName,
                      startLine: fileBadgeMenu.startLine,
                      endLine: fileBadgeMenu.endLine,
                    }
                  }));
                  window.dispatchEvent(new CustomEvent('jeikcode:switch_right_tab', {
                    detail: 'preview'
                  }));
                  setFileBadgeMenu(null);
                }}
              >
                <span>{t('preview.openInRight')}</span>
              </button>
              <button
                type="button"
                class="context-menu-btn"
                onClick={() => {
                  window.dispatchEvent(new CustomEvent('jeikcode:open_file', {
                    detail: {
                      path: fileBadgeMenu.filePath,
                      startLine: fileBadgeMenu.startLine,
                      endLine: fileBadgeMenu.endLine,
                    }
                  }));
                  setFileBadgeMenu(null);
                }}
              >
                <span>{t('preview.openInMain')}</span>
              </button>
              <div class="context-menu-divider" />
              {renderFileBadgeCopyItems(fileBadgeMenu.relPath, fileBadgeMenu.filePath)}
            </>
          ) : (
            <>
              <button
                type="button"
                class="context-menu-btn"
                onClick={() => {
                  window.dispatchEvent(new CustomEvent('jeikcode:preview:open_file', {
                    detail: {
                      filePath: fileBadgeMenu.filePath,
                      fileName: fileBadgeMenu.fileName,
                      startLine: fileBadgeMenu.startLine,
                      endLine: fileBadgeMenu.endLine,
                    }
                  }));
                  window.dispatchEvent(new CustomEvent('jeikcode:switch_right_tab', {
                    detail: 'preview'
                  }));
                  setFileBadgeMenu(null);
                }}
              >
                <span>{t('preview.openInRight')}</span>
              </button>
              <button
                type="button"
                class="context-menu-btn"
                onClick={() => {
                  window.dispatchEvent(new CustomEvent('jeikcode:open_file', {
                    detail: {
                      path: fileBadgeMenu.filePath,
                      startLine: fileBadgeMenu.startLine,
                      endLine: fileBadgeMenu.endLine,
                    }
                  }));
                  setFileBadgeMenu(null);
                }}
              >
                <span>{t('preview.openInMain')}</span>
              </button>
              <button
                type="button"
                class="context-menu-btn"
                onClick={() => {
                  openFileWithOs(fileBadgeMenu.filePath, cwd)
                    .then(() => {
                      showToast(t('preview.openWithDefaultAppSuccess', { path: fileBadgeMenu.fileName }), 'success');
                    })
                    .catch(() => {
                      // 系统外壳调用失败时静默忽略
                    });
                  setFileBadgeMenu(null);
                }}
              >
                <span>{t('preview.openWithDefaultApp')}</span>
              </button>
              <button
                type="button"
                class="context-menu-btn"
                onClick={() => {
                  revealInFileExplorer(fileBadgeMenu.filePath, cwd)
                    .then(() => {
                      showToast(t('explorer.revealInOs'), 'success');
                    })
                    .catch(() => {
                      // 系统外壳调用失败时静默忽略
                    });
                  setFileBadgeMenu(null);
                }}
              >
                <span>{t('preview.revealFileInExplorer')}</span>
              </button>
              <div class="context-menu-divider" />
              {renderFileBadgeCopyItems(fileBadgeMenu.relPath, fileBadgeMenu.filePath)}
            </>
          )}
        </div>,
        document.body
      )}
    </>
  );
}
