/**
 * 判断捕获阶段的 `scroll` 事件是否应关闭固定定位的弹出菜单：
 * - 菜单自身内部的滚动不关闭；
 * - 无关面板（如主聊天画板在流式输出期间自动滚动）不关闭；
 * - 仅当滚动的容器确实包含锚点元素，或为整页文档/窗口滚动时才关闭。
 */
export function shouldDismissPopoverOnScroll(
  scrollTarget: EventTarget | null,
  anchor: { contains?: (other: any) => boolean } | null | undefined,
  menu?: { contains?: (other: any) => boolean } | null | undefined,
): boolean {
  if (!scrollTarget) return false;
  if (menu?.contains?.(scrollTarget)) return false;
  if (typeof (scrollTarget as any).contains === 'function') {
    return anchor ? Boolean((scrollTarget as any).contains(anchor)) : false;
  }
  return true;
}
