import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { shouldDismissPopoverOnScroll } from './scrollDismiss.ts';

function makeNode(children: any[] = []) {
  const node: any = {
    children,
    contains(target: any) {
      if (target === node) return true;
      return node.children.some((child: any) => child.contains(target));
    },
  };
  return node;
}

test('shouldDismissPopoverOnScroll ignores unrelated chat stream scroll containers', () => {
  const skillsBtn = makeNode();
  const sidebarScroll = makeNode([skillsBtn]);
  const chatScroll = makeNode([makeNode()]);
  const skillsMenu = makeNode([makeNode()]);

  // 主画板流式输出触发的自动滚动不应折叠侧栏 Skills/MCP 菜单
  assert.equal(shouldDismissPopoverOnScroll(chatScroll, skillsBtn, skillsMenu), false);
  // 菜单自身列表滚动也不应关闭
  assert.equal(shouldDismissPopoverOnScroll(skillsMenu, skillsBtn, skillsMenu), false);
  assert.equal(shouldDismissPopoverOnScroll(skillsMenu.children[0], skillsBtn, skillsMenu), false);
  // 包含锚点按钮的侧栏容器或窗口滚动应关闭菜单，防止错位漂移
  assert.equal(shouldDismissPopoverOnScroll(sidebarScroll, skillsBtn, skillsMenu), true);
  assert.equal(shouldDismissPopoverOnScroll({} as EventTarget, skillsBtn, skillsMenu), true);
});
