import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  BIDI_AUTO_SELECTOR,
  BIDI_LTR_BOUNDARY_SELECTOR,
  BIDI_LTR_SELECTOR,
  enhanceMarkdownBidi,
} from './markdownBidi.ts';

class MockElement {
  tagName: string;
  children: MockElement[] = [];
  parent: MockElement | null = null;
  private attrs = new Map<string, string>();
  private classes = new Set<string>();

  constructor(tagName: string, classList: string[] = []) {
    this.tagName = tagName.toLowerCase();
    if (classList.length > 0) {
      for (const cls of classList) this.classes.add(cls);
      this.attrs.set('class', classList.join(' '));
    }
  }

  append(...nodes: MockElement[]): this {
    for (const node of nodes) {
      node.parent = this;
      this.children.push(node);
    }
    return this;
  }

  hasAttribute(name: string): boolean {
    return this.attrs.has(name);
  }

  getAttribute(name: string): string | null {
    return this.attrs.get(name) ?? null;
  }

  setAttribute(name: string, value: string): void {
    this.attrs.set(name, value);
    if (name === 'class') {
      this.classes = new Set(value.split(/\s+/).filter(Boolean));
    }
  }

  matchesSelectorToken(token: string): boolean {
    const trimmed = token.trim();
    if (!trimmed) return false;
    if (trimmed.startsWith('.')) {
      return this.classes.has(trimmed.slice(1));
    }
    return this.tagName === trimmed.toLowerCase();
  }

  matches(selector: string): boolean {
    return selector.split(',').some((part) => this.matchesSelectorToken(part));
  }

  closest(selector: string): MockElement | null {
    let cur: MockElement | null = this;
    while (cur) {
      if (cur.matches(selector)) return cur;
      cur = cur.parent;
    }
    return null;
  }

  querySelectorAll(selector: string): MockElement[] {
    const out: MockElement[] = [];
    const visit = (node: MockElement) => {
      for (const child of node.children) {
        if (child.matches(selector)) {
          out.push(child);
        }
        visit(child);
      }
    };
    visit(this);
    return out;
  }
}

test('sets dir="auto" on natural-language block elements and dir="ltr" on code/math/diagram containers', () => {
  const root = new MockElement('div', ['markdown-root']);
  const p = new MockElement('p');
  const inlineCode = new MockElement('code');
  const kbd = new MockElement('kbd');
  p.append(inlineCode, kbd);

  const heading = new MockElement('h2');
  const ul = new MockElement('ul');
  const li = new MockElement('li');
  ul.append(li);
  const blockquote = new MockElement('blockquote');
  const bqParagraph = new MockElement('p');
  blockquote.append(bqParagraph);

  const table = new MockElement('table');
  const tr = new MockElement('tr');
  const th = new MockElement('th');
  const td = new MockElement('td');
  tr.append(th, td);
  table.append(tr);

  const codeWrapper = new MockElement('div', ['code-block-wrapper']);
  const pre = new MockElement('pre');
  const blockCode = new MockElement('code');
  pre.append(blockCode);
  codeWrapper.append(pre);

  const katex = new MockElement('span', ['katex']);
  const mathDisplay = new MockElement('div', ['md-math-display']);
  const mermaid = new MockElement('div', ['mermaid-diagram-mount']);

  root.append(p, heading, ul, blockquote, table, codeWrapper, katex, mathDisplay, mermaid);

  enhanceMarkdownBidi(root as unknown as ParentNode);

  for (const el of [p, heading, ul, li, blockquote, bqParagraph, th, td]) {
    assert.equal(el.getAttribute('dir'), 'auto');
  }
  for (const el of [inlineCode, kbd, codeWrapper, pre, blockCode, katex, mathDisplay, mermaid]) {
    assert.equal(el.getAttribute('dir'), 'ltr');
  }
});

test('skips natural-language tags nested inside LTR boundary containers', () => {
  const root = new MockElement('div', ['markdown-root']);
  const codeWrapper = new MockElement('div', ['code-block-wrapper']);
  const codeInnerP = new MockElement('p');
  codeWrapper.append(codeInnerP);

  const pre = new MockElement('pre');
  const preInnerLi = new MockElement('li');
  pre.append(preInnerLi);

  const katex = new MockElement('span', ['katex']);
  const katexInnerP = new MockElement('p');
  katex.append(katexInnerP);

  const mermaid = new MockElement('div', ['mermaid-diagram-mount']);
  const mermaidInnerP = new MockElement('p');
  mermaid.append(mermaidInnerP);

  root.append(codeWrapper, pre, katex, mermaid);
  enhanceMarkdownBidi(root as unknown as ParentNode);

  assert.equal(codeInnerP.getAttribute('dir'), null);
  assert.equal(preInnerLi.getAttribute('dir'), null);
  assert.equal(katexInnerP.getAttribute('dir'), null);
  assert.equal(mermaidInnerP.getAttribute('dir'), null);
  assert.ok(BIDI_LTR_SELECTOR.includes('.code-block-wrapper'));
  assert.ok(BIDI_AUTO_SELECTOR.includes('blockquote'));
  assert.ok(BIDI_LTR_BOUNDARY_SELECTOR.includes('.mermaid-diagram-mount'));
});

test('preserves explicit existing dir attributes and remains idempotent', () => {
  const root = new MockElement('div', ['markdown-root']);
  const explicitLtrP = new MockElement('p');
  explicitLtrP.setAttribute('dir', 'ltr');
  const explicitRtlCode = new MockElement('code');
  explicitRtlCode.setAttribute('dir', 'rtl');
  const plainP = new MockElement('p');

  root.append(explicitLtrP, explicitRtlCode, plainP);

  enhanceMarkdownBidi(root as unknown as ParentNode);
  enhanceMarkdownBidi(root as unknown as ParentNode);

  assert.equal(explicitLtrP.getAttribute('dir'), 'ltr');
  assert.equal(explicitRtlCode.getAttribute('dir'), 'rtl');
  assert.equal(plainP.getAttribute('dir'), 'auto');
});
