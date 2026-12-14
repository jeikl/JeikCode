/**
 * Markdown 渲染后 DOM 双向文本（BiDi）增强工具：
 * 在不改变 `markdownToHtml()` 纯 HTML 输出的前提下，按块级自然语言节点设置 `dir="auto"`，
 * 同时确保代码块、行内代码、按键、数学公式与 Mermaid 图表容器严格保持 `dir="ltr"`。
 */

export const BIDI_LTR_SELECTOR =
  '.code-block-wrapper, pre, code, kbd, .katex, .katex-display, .md-math-display, .md-math-fallback, .mermaid-diagram-mount';

export const BIDI_AUTO_SELECTOR =
  'p, h1, h2, h3, h4, h5, h6, ul, ol, li, blockquote, summary, dt, dd, th, td, figcaption';

export const BIDI_LTR_BOUNDARY_SELECTOR =
  '.code-block-wrapper, pre, .katex, .mermaid-diagram-mount';

export function enhanceMarkdownBidi(root: ParentNode): void {
  root.querySelectorAll<Element>(BIDI_LTR_SELECTOR).forEach((el) => {
    if (!el.hasAttribute('dir')) {
      el.setAttribute('dir', 'ltr');
    }
  });

  root.querySelectorAll<Element>(BIDI_AUTO_SELECTOR).forEach((el) => {
    if (el.hasAttribute('dir')) return;
    if (el.closest(BIDI_LTR_BOUNDARY_SELECTOR)) return;
    el.setAttribute('dir', 'auto');
  });
}
