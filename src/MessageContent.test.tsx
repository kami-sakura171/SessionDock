import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, expect, it, vi } from "vitest";
import MessageContent from "./MessageContent";

const rendered = vi.hoisted(() => vi.fn());
vi.mock("./Markdown", () => ({ default: ({ text }: { text: string }) => {
  rendered(text);
  return <span>{text}</span>;
} }));

let renderer: ReactTestRenderer;
afterEach(() => {
  act(() => renderer?.unmount());
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

it("远处消息不解析 Markdown，接近视口后才挂载且不会反复卸载", async () => {
  let intersect!: IntersectionObserverCallback;
  const disconnect = vi.fn();
  vi.stubGlobal("IntersectionObserver", class {
    constructor(callback: IntersectionObserverCallback) { intersect = callback; }
    observe() {}
    disconnect = disconnect;
  });
  act(() => {
    renderer = create(<MessageContent text="**message**" />, { createNodeMock: () => ({ closest: () => null }) });
  });
  expect(rendered).not.toHaveBeenCalled();
  await act(async () => {
    intersect([{ isIntersecting: true }] as IntersectionObserverEntry[], {} as IntersectionObserver);
    await vi.dynamicImportSettled();
  });
  expect(rendered).toHaveBeenCalledWith("**message**");
  expect(disconnect).toHaveBeenCalledOnce();
  act(() => intersect([{ isIntersecting: false }] as IntersectionObserverEntry[], {} as IntersectionObserver));
  expect(renderer.root.findByType("span").children).toEqual(["**message**"]);
});
