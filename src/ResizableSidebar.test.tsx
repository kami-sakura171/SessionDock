import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ResizableSidebar from "./ResizableSidebar";
import ResizablePane from "./ResizablePane";

let renderer: ReactTestRenderer | undefined;
let storage: Map<string, string>;
let listeners: Map<string, () => void>;
let frames: Map<number, FrameRequestCallback>;
let save: ReturnType<typeof vi.fn>;
beforeEach(() => {
  storage = new Map();
  listeners = new Map();
  frames = new Map();
  let frameId = 0;
  save = vi.fn((key: string, value: string) => storage.set(key, value));
  vi.stubGlobal("localStorage", { getItem: (key: string) => storage.get(key) ?? null, setItem: save });
  vi.stubGlobal("window", {
    innerWidth: 1200, addEventListener: (key: string, fn: () => void) => listeners.set(key, fn), removeEventListener: (key: string) => listeners.delete(key),
    requestAnimationFrame: vi.fn((callback: FrameRequestCallback) => { frames.set(++frameId, callback); return frameId; }),
    cancelAnimationFrame: vi.fn((id: number) => frames.delete(id)),
  });
});
afterEach(() => { act(() => renderer?.unmount()); renderer = undefined; vi.unstubAllGlobals(); });
function mount() { act(() => { renderer = create(<ResizableSidebar><aside /></ResizableSidebar>); }); }
function separator() { return renderer!.root.findByProps({ role: "separator" }); }
function width() { return separator().props["aria-valuenow"]; }
function flushFrame() {
  const callbacks = [...frames.values()];
  frames.clear();
  act(() => callbacks.forEach((callback) => callback(0)));
}

it("拖动实时调整并限制边界，释放后保存，重新挂载恢复宽度", () => {
  mount();
  const target = { setPointerCapture: vi.fn(), releasePointerCapture: vi.fn() };
  act(() => separator().props.onPointerDown({ button: 0, pointerId: 1, clientX: 224, currentTarget: target, preventDefault: vi.fn() }));
  act(() => separator().props.onPointerMove({ pointerId: 1, clientX: 340 }));
  flushFrame();
  expect(width()).toBe(340);
  act(() => separator().props.onPointerMove({ pointerId: 2, clientX: 450 }));
  expect(width()).toBe(340);
  act(() => separator().props.onPointerMove({ pointerId: 1, clientX: 1000 }));
  flushFrame();
  expect(width()).toBe(480);
  act(() => separator().props.onPointerMove({ pointerId: 1, clientX: 10 }));
  flushFrame();
  expect(width()).toBe(180);
  act(() => separator().props.onPointerMove({ pointerId: 1, clientX: 340 }));
  expect(save).not.toHaveBeenCalled();
  act(() => separator().props.onPointerUp({ pointerId: 1, currentTarget: target }));
  expect(target.releasePointerCapture).toHaveBeenCalledWith(1);
  expect(storage.get("sidebarWidth")).toBe("340");
  expect(save).toHaveBeenCalledTimes(1);
  expect(frames.size).toBe(0);
  act(() => renderer!.unmount());
  mount();
  expect(width()).toBe(340);
});

it("支持键盘、双击复位，窗口缩小不覆盖原有宽度偏好", () => {
  storage.set("sidebarWidth", "400");
  mount();
  window.innerWidth = 700;
  act(() => listeners.get("resize")!());
  expect(width()).toBe(280);
  expect(storage.get("sidebarWidth")).toBe("400");
  window.innerWidth = 1200;
  act(() => listeners.get("resize")!());
  expect(width()).toBe(400);
  act(() => separator().props.onKeyDown({ key: "ArrowLeft", shiftKey: true, preventDefault: vi.fn() }));
  expect(width()).toBe(360);
  act(() => separator().props.onDoubleClick());
  expect(width()).toBe(224);
  act(() => renderer!.unmount());
  expect(listeners.has("resize")).toBe(false);
});

it("连续移动合并为一帧，取消拖动立即提交最后位置且只保存一次", () => {
  mount();
  const target = { setPointerCapture: vi.fn() };
  act(() => separator().props.onPointerDown({ button: 0, pointerId: 1, clientX: 224, currentTarget: target, preventDefault: vi.fn() }));
  for (let x = 230; x <= 350; x++) {
    act(() => separator().props.onPointerMove({ pointerId: 1, clientX: x }));
  }
  expect(window.requestAnimationFrame).toHaveBeenCalledTimes(1);
  expect(width()).toBe(224);
  expect(save).not.toHaveBeenCalled();
  flushFrame();
  expect(width()).toBe(350);
  expect(save).not.toHaveBeenCalled();
  act(() => separator().props.onPointerMove({ pointerId: 1, clientX: 370 }));
  act(() => separator().props.onPointerCancel());
  expect(width()).toBe(370);
  expect(frames.size).toBe(0);
  expect(save).toHaveBeenCalledTimes(1);
  act(() => separator().props.onLostPointerCapture());
  expect(save).toHaveBeenCalledTimes(1);
});

it("卸载取消待执行帧并保存最后位置，重新展开恢复", () => {
  mount();
  act(() => separator().props.onPointerDown({ button: 0, pointerId: 1, clientX: 224, currentTarget: { setPointerCapture: vi.fn() }, preventDefault: vi.fn() }));
  act(() => separator().props.onPointerMove({ pointerId: 1, clientX: 320 }));
  expect(frames.size).toBe(1);
  act(() => renderer!.unmount());
  expect(frames.size).toBe(0);
  expect(save).toHaveBeenCalledTimes(1);
  mount();
  expect(width()).toBe(320);
});

it("右侧预览共用逐帧更新，向左拖动变宽，内容不重复渲染，松手才保存", () => {
  storage.set("drawerWidth", "460");
  const renderContent = vi.fn();
  function Content() { renderContent(); return <aside />; }
  act(() => { renderer = create(<ResizablePane side="right"><Content /></ResizablePane>); });
  expect(width()).toBe(460);
  const target = { setPointerCapture: vi.fn(), releasePointerCapture: vi.fn() };
  act(() => separator().props.onPointerDown({ button: 0, pointerId: 1, clientX: 740, currentTarget: target, preventDefault: vi.fn() }));
  for (let x = 739; x >= 640; x--) {
    act(() => separator().props.onPointerMove({ pointerId: 1, clientX: x }));
  }
  expect(window.requestAnimationFrame).toHaveBeenCalledTimes(1);
  expect(width()).toBe(460);
  flushFrame();
  expect(width()).toBe(560);
  expect(renderContent).toHaveBeenCalledTimes(1);
  expect(save).not.toHaveBeenCalled();
  act(() => separator().props.onPointerMove({ pointerId: 1, clientX: 630 }));
  act(() => separator().props.onPointerUp({ pointerId: 1, currentTarget: target }));
  expect(width()).toBe(570);
  expect(storage.get("drawerWidth")).toBe("570");
  expect(save).toHaveBeenCalledTimes(1);
  expect(frames.size).toBe(0);
  act(() => separator().props.onDoubleClick());
  expect(width()).toBe(460);
});
