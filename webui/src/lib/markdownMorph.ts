/**
 * 流式 Markdown DOM 增量修补工具：
 * 在流式输出期间尽可能保留未变化的既有节点（尤其是链接 `<a>`、文件胶囊 `<code>`、
 * 已挂载的 Mermaid 图与表格），避免每次 `root.innerHTML = next` 重建整棵子树
 * 导致用户按下鼠标到松开之间链接节点被销毁、点击无反应。
 */

const RUNTIME_BADGE_CLASSES = [
  'file-path-badge',
  'web-link-badge',
  'dir-path-badge',
  'system-app-badge',
  'markdown-link-pill',
  'is-selecting',
];

const RUNTIME_ONLY_ATTRS = new Set(['tabindex', 'role', 'data-md-table-key', 'dir']);

function syncElementAttributes(cur: Element, next: Element): void {
  const curRuntimeClasses = RUNTIME_BADGE_CLASSES.filter((cls) => cur.classList?.contains(cls));
  const preservedTitle = !next.hasAttribute('title') && cur.hasAttribute('title') && curRuntimeClasses.length > 0
    ? cur.getAttribute('title')
    : null;

  const toRemove: string[] = [];
  for (let i = 0; i < cur.attributes.length; i += 1) {
    const attr = cur.attributes[i];
    if (!attr) continue;
    if (!next.hasAttribute(attr.name) && !RUNTIME_ONLY_ATTRS.has(attr.name)) {
      toRemove.push(attr.name);
    }
  }
  for (const name of toRemove) {
    cur.removeAttribute(name);
  }

  for (let i = 0; i < next.attributes.length; i += 1) {
    const attr = next.attributes[i];
    if (!attr) continue;
    if (cur.getAttribute(attr.name) !== attr.value) {
      cur.setAttribute(attr.name, attr.value);
    }
  }

  for (const cls of curRuntimeClasses) {
    cur.classList?.add(cls);
  }
  if (preservedTitle !== null) {
    cur.setAttribute('title', preservedTitle);
  }
}

function isEnhancedTableWrapper(node: Node): node is Element {
  return (
    node.nodeType === 1 &&
    (node as Element).classList?.contains('md-table-scroll') &&
    !!(node as Element).querySelector(':scope > table')
  );
}

/**
 * 递归比对并增量修补 `curParent` 与 `nextParent` 的子节点。
 * 返回是否包含新增或变更的 `<table>`，以便调用方按需刷新表格增强器。
 */
export function morphChildren(curParent: Node, nextParent: Node, doc: Document): boolean {
  let tablesChanged = false;
  let curNode: Node | null = curParent.firstChild;
  let nextNode: Node | null = nextParent.firstChild;

  while (nextNode) {
    const nextSibling: Node | null = nextNode.nextSibling;

    if (!curNode) {
      const cloned = doc.importNode ? doc.importNode(nextNode, true) : nextNode.cloneNode(true);
      curParent.appendChild(cloned);
      if (cloned.nodeType === 1) {
        const el = cloned as Element;
        if (el.tagName?.toUpperCase() === 'TABLE' || el.querySelector?.('table')) {
          tablesChanged = true;
        }
      }
      nextNode = nextSibling;
      continue;
    }

    const curAfter: Node | null = curNode.nextSibling;

    // 已增强的表格被包裹在 `<div class="md-table-scroll">` 中：若表头/表体 HTML 未变则整块保留。
    if (
      isEnhancedTableWrapper(curNode) &&
      nextNode.nodeType === 1 &&
      (nextNode as Element).tagName?.toUpperCase() === 'TABLE'
    ) {
      const nextTableEl = nextNode as Element;
      const rawSnapshot = nextTableEl.outerHTML;
      if ((curNode as HTMLElement).dataset?.mdRawHtml === rawSnapshot) {
        curNode = curAfter;
        nextNode = nextSibling;
        continue;
      }
      const replacement = doc.importNode ? doc.importNode(nextNode, true) : nextNode.cloneNode(true);
      curParent.replaceChild(replacement, curNode);
      tablesChanged = true;
      curNode = curAfter;
      nextNode = nextSibling;
      continue;
    }

    if (curNode.nodeType === 3 && nextNode.nodeType === 3) {
      const curVal = curNode.nodeValue ?? '';
      const nextVal = nextNode.nodeValue ?? '';
      if (curVal !== nextVal) {
        if (nextVal.startsWith(curVal) && typeof (curNode as Text).appendData === 'function') {
          (curNode as Text).appendData(nextVal.slice(curVal.length));
        } else {
          curNode.nodeValue = nextVal;
        }
      }
      curNode = curAfter;
      nextNode = nextSibling;
      continue;
    }

    if (curNode.nodeType === 1 && nextNode.nodeType === 1) {
      const curEl = curNode as Element;
      const nextEl = nextNode as Element;
      if (curEl.tagName?.toUpperCase() === nextEl.tagName?.toUpperCase()) {
        // Mermaid 图表挂载节点在代码未变时保持原地不动，避免流式期间反复重绘闪烁。
        if (
          curEl.classList?.contains('mermaid-diagram-mount') &&
          nextEl.classList?.contains('mermaid-diagram-mount') &&
          curEl.getAttribute('data-mermaid-code') === nextEl.getAttribute('data-mermaid-code')
        ) {
          curNode = curAfter;
          nextNode = nextSibling;
          continue;
        }

        if (curEl.tagName?.toUpperCase() === 'TABLE') {
          tablesChanged = true;
        }

        syncElementAttributes(curEl, nextEl);
        if (morphChildren(curEl, nextEl, doc)) {
          tablesChanged = true;
        }
        curNode = curAfter;
        nextNode = nextSibling;
        continue;
      }
    }

    const replacement = doc.importNode ? doc.importNode(nextNode, true) : nextNode.cloneNode(true);
    curParent.replaceChild(replacement, curNode);
    if (replacement.nodeType === 1) {
      const el = replacement as Element;
      if (el.tagName?.toUpperCase() === 'TABLE' || el.querySelector?.('table')) {
        tablesChanged = true;
      }
    }
    curNode = curAfter;
    nextNode = nextSibling;
  }

  while (curNode) {
    const nextSibling: Node | null = curNode.nextSibling;
    curParent.removeChild(curNode);
    curNode = nextSibling;
  }

  return tablesChanged;
}

/**
 * 将 `nextHtml` 增量修补进 `root`，并给新建/更新的表格记录原始 HTML 快照，
 * 以便后续流式帧跳过未改动的表格重建。
 */
export function morphMarkdownRoot(root: HTMLElement, nextHtml: string): boolean {
  const tpl = root.ownerDocument.createElement('template');
  tpl.innerHTML = nextHtml;
  const rawTables: string[] = [];
  tpl.content.querySelectorAll('table').forEach((tbl) => {
    rawTables.push(tbl.outerHTML);
  });

  const tablesChanged = morphChildren(root, tpl.content, root.ownerDocument);
  if (tablesChanged && rawTables.length > 0) {
    const domTables = root.querySelectorAll<HTMLElement>('table');
    domTables.forEach((tbl, idx) => {
      if (idx >= rawTables.length) return;
      const wrapper = tbl.parentElement;
      if (wrapper?.classList.contains('md-table-scroll')) {
        wrapper.dataset.mdRawHtml = rawTables[idx];
      } else {
        tbl.dataset.mdPendingRawHtml = rawTables[idx];
      }
    });
  }
  return tablesChanged;
}

/** 在 `enhanceMarkdownTables` 执行后，把裸表格的原始快照转移到 `.md-table-scroll` 容器。 */
export function stampEnhancedTableSnapshots(root: HTMLElement): void {
  root.querySelectorAll<HTMLElement>('.md-table-scroll').forEach((wrapper) => {
    const table = wrapper.querySelector<HTMLElement>(':scope > table');
    if (table?.dataset.mdPendingRawHtml) {
      wrapper.dataset.mdRawHtml = table.dataset.mdPendingRawHtml;
      delete table.dataset.mdPendingRawHtml;
    } else if (!wrapper.dataset.mdRawHtml && table) {
      wrapper.dataset.mdRawHtml = table.outerHTML;
    }
  });
}
