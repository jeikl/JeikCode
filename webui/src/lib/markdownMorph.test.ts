import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { morphChildren } from './markdownMorph.ts';

class MockText {
  nodeType = 3;
  nodeValue: string;
  parentNode: MockElement | null = null;
  constructor(val: string) {
    this.nodeValue = val;
  }
  get nextSibling(): MockNode | null {
    if (!this.parentNode) return null;
    const idx = this.parentNode.childNodes.indexOf(this);
    return idx >= 0 && idx + 1 < this.parentNode.childNodes.length ? this.parentNode.childNodes[idx + 1] : null;
  }
  appendData(s: string) {
    this.nodeValue += s;
  }
  cloneNode() {
    return new MockText(this.nodeValue);
  }
}

class MockElement {
  nodeType = 1;
  tagName: string;
  childNodes: MockNode[] = [];
  parentNode: MockElement | null = null;
  private attrs = new Map<string, string>();
  private classes = new Set<string>();

  constructor(tagName: string) {
    this.tagName = tagName.toUpperCase();
  }
  get firstChild(): MockNode | null {
    return this.childNodes[0] ?? null;
  }
  get nextSibling(): MockNode | null {
    if (!this.parentNode) return null;
    const idx = this.parentNode.childNodes.indexOf(this);
    return idx >= 0 && idx + 1 < this.parentNode.childNodes.length ? this.parentNode.childNodes[idx + 1] : null;
  }
  get attributes() {
    return Array.from(this.attrs.entries()).map(([name, value]) => ({ name, value }));
  }
  get classList() {
    return {
      contains: (c: string) => this.classes.has(c),
      add: (c: string) => { this.classes.add(c); },
    };
  }
  hasAttribute(name: string) {
    return this.attrs.has(name);
  }
  getAttribute(name: string) {
    return this.attrs.get(name) ?? null;
  }
  setAttribute(name: string, value: string) {
    this.attrs.set(name, value);
    if (name === 'class') {
      this.classes = new Set(value.split(/\s+/).filter(Boolean));
    }
  }
  removeAttribute(name: string) {
    this.attrs.delete(name);
    if (name === 'class') {
      this.classes.clear();
    }
  }
  appendChild(node: MockNode) {
    node.parentNode = this;
    this.childNodes.push(node);
    return node;
  }
  replaceChild(next: MockNode, old: MockNode) {
    const idx = this.childNodes.indexOf(old);
    if (idx >= 0) {
      old.parentNode = null;
      next.parentNode = this;
      this.childNodes[idx] = next;
    }
    return old;
  }
  removeChild(node: MockNode) {
    const idx = this.childNodes.indexOf(node);
    if (idx >= 0) {
      node.parentNode = null;
      this.childNodes.splice(idx, 1);
    }
    return node;
  }
  querySelector() {
    return null;
  }
  cloneNode(deep?: boolean): MockElement {
    const copy = new MockElement(this.tagName);
    for (const [k, v] of this.attrs.entries()) copy.setAttribute(k, v);
    for (const c of this.classes) copy.classes.add(c);
    if (deep) {
      for (const ch of this.childNodes) copy.appendChild(ch.cloneNode(true));
    }
    return copy;
  }
}

type MockNode = MockText | MockElement;

const mockDoc = {
  importNode: (node: MockNode, deep: boolean) => node.cloneNode(deep),
} as unknown as Document;

test('morphChildren preserves existing link and badge nodes across streaming updates', () => {
  const root = new MockElement('div');
  const p1 = new MockElement('p');
  const link = new MockElement('a');
  link.setAttribute('href', '#');
  link.setAttribute('data-file-uri', 'file:///C:/src/app.ts');
  link.classList.add('markdown-link-pill');
  link.setAttribute('tabindex', '0');
  link.appendChild(new MockText('app.ts'));
  const tail = new MockText(' initial');
  p1.appendChild(link);
  p1.appendChild(tail);
  root.appendChild(p1);

  const nextRoot = new MockElement('div');
  const nextP1 = new MockElement('p');
  const nextLink = new MockElement('a');
  nextLink.setAttribute('href', '#');
  nextLink.setAttribute('data-file-uri', 'file:///C:/src/app.ts');
  nextLink.appendChild(new MockText('app.ts'));
  nextP1.appendChild(nextLink);
  nextP1.appendChild(new MockText(' initial streaming more'));
  const nextP2 = new MockElement('p');
  nextP2.appendChild(new MockText('second paragraph'));
  nextRoot.appendChild(nextP1);
  nextRoot.appendChild(nextP2);

  morphChildren(root as unknown as Node, nextRoot as unknown as Node, mockDoc);

  assert.equal(root.childNodes.length, 2);
  assert.equal(root.childNodes[0], p1);
  assert.equal(p1.childNodes[0], link);
  assert.equal(link.classList.contains('markdown-link-pill'), true);
  assert.equal(link.getAttribute('tabindex'), '0');
  assert.equal(tail.nodeValue, ' initial streaming more');
  assert.equal((root.childNodes[1] as MockElement).tagName, 'P');
});

test('morphChildren preserves runtime dir="auto" and dir="ltr" attributes across streaming updates', () => {
  const root = new MockElement('div');
  const p = new MockElement('p');
  p.setAttribute('dir', 'auto');
  const pText = new MockText('مرحبا ');
  const code = new MockElement('code');
  code.setAttribute('dir', 'ltr');
  code.appendChild(new MockText('foo()'));
  p.appendChild(pText);
  p.appendChild(code);
  root.appendChild(p);

  const nextRoot = new MockElement('div');
  const nextP = new MockElement('p');
  const nextCode = new MockElement('code');
  nextCode.appendChild(new MockText('foo()'));
  nextP.appendChild(new MockText('مرحبا بالعالم '));
  nextP.appendChild(nextCode);
  nextRoot.appendChild(nextP);

  morphChildren(root as unknown as Node, nextRoot as unknown as Node, mockDoc);

  assert.equal(p.getAttribute('dir'), 'auto');
  assert.equal(code.getAttribute('dir'), 'ltr');
  assert.equal(pText.nodeValue, 'مرحبا بالعالم ');
});
