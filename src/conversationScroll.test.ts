import { expect, it } from "vitest";
import { scrollWithin } from "./conversationScroll";

function container(scrollTop = 0) {
  return { scrollTop, scrollHeight: 1200, clientHeight: 400, clientTop: 0, getBoundingClientRect: () => ({ top: 100 }) } as HTMLElement;
}
function target(top: number, bottom: number) {
  return { getBoundingClientRect: () => ({ top, bottom }) } as HTMLElement;
}

it("末条不足以顶到顶部时限制在底部，只有指定滚动区发生变化", () => {
  const body = container(600);
  scrollWithin(body, target(550, 590), "start", 14);
  expect(body.scrollTop).toBe(800);
  scrollWithin(body, target(-700, -600), "start", 14);
  expect(body.scrollTop).toBe(0);
});

it("索引跟随只做最小滚动，可见条目不移动", () => {
  const list = container(200);
  scrollWithin(list, target(200, 240), "nearest");
  expect(list.scrollTop).toBe(200);
  scrollWithin(list, target(480, 530), "nearest");
  expect(list.scrollTop).toBe(230);
  scrollWithin(list, target(80, 110), "nearest");
  expect(list.scrollTop).toBe(210);
});

it("延迟展开改变高度后，可以再次按新的位置校准", () => {
  const body = container();
  scrollWithin(body, target(600, 650), "start", 14);
  expect(body.scrollTop).toBe(486);
  scrollWithin(body, target(154, 200), "start", 14);
  expect(body.scrollTop).toBe(526);
});
