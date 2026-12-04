/** 只移动指定滚动区，避免 scrollIntoView 连带滚动 overflow:hidden 的祖先。 */
export function scrollWithin(container: HTMLElement, target: HTMLElement, align: "start" | "nearest", inset = 0) {
  const viewport = container.getBoundingClientRect();
  const item = target.getBoundingClientRect();
  const top = viewport.top + container.clientTop;
  let delta = item.top - top - inset;
  if (align === "nearest") {
    if (item.top >= top && item.bottom <= top + container.clientHeight) return;
    delta = item.top < top ? item.top - top : item.bottom - top - container.clientHeight;
  }
  container.scrollTop = Math.max(0, Math.min(container.scrollHeight - container.clientHeight, container.scrollTop + delta));
}
