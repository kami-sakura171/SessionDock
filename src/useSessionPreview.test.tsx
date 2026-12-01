import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, describe, expect, it, vi } from "vitest";
import { readSession } from "./api";
import type { Message, Session } from "./api";
import { useSessionPreview } from "./useSessionPreview";

vi.mock("./api", () => ({ readSession: vi.fn() }));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
const session = (id: string) => ({ platform: "claude", id, title: id } as Session);
const message = (text: string): Message[] => [{ role: "user", text, timestamp: null }];

describe("会话预览请求生命周期", () => {
  let renderer: ReactTestRenderer | undefined;
  let preview!: ReturnType<typeof useSessionPreview>;
  const onError = vi.fn();

  function mount() {
    function Probe() { preview = useSessionPreview(onError); return null; }
    act(() => { renderer = create(<Probe />); });
  }
  afterEach(() => {
    act(() => renderer?.unmount());
    renderer = undefined;
    vi.clearAllMocks();
  });

  it("A 比 B 晚返回时，标题与消息都保持 B", async () => {
    const a = deferred<Message[]>();
    const b = deferred<Message[]>();
    vi.mocked(readSession).mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
    mount();
    act(() => { void preview.open(session("A")); void preview.open(session("B")); });
    await act(async () => { b.resolve(message("B")); });
    await act(async () => { a.resolve(message("A")); });
    expect(preview.selected?.id).toBe("B");
    expect(preview.messages).toEqual(message("B"));
    expect(preview.loadingMsg).toBe(false);
  });

  it("旧请求失败不会报错，也不会提前结束新请求的 loading", async () => {
    const a = deferred<Message[]>();
    const b = deferred<Message[]>();
    vi.mocked(readSession).mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
    mount();
    act(() => { void preview.open(session("A")); void preview.open(session("B")); });
    await act(async () => { a.reject(new Error("old error")); });
    expect(onError).not.toHaveBeenCalled();
    expect(preview.loadingMsg).toBe(true);
    await act(async () => { b.reject(new Error("current error")); });
    expect(onError).toHaveBeenCalledOnce();
    expect(preview.loadingMsg).toBe(false);
  });

  it("关闭预览会作废在途请求", async () => {
    const a = deferred<Message[]>();
    vi.mocked(readSession).mockReturnValueOnce(a.promise);
    mount();
    act(() => { void preview.open(session("A")); preview.close(); });
    await act(async () => { a.resolve(message("A")); });
    expect(preview.selected).toBeNull();
    expect(preview.messages).toEqual([]);
    expect(preview.loadingMsg).toBe(false);
  });

  it("删除 A 的异步回调不能关闭已切换到 B 的预览", async () => {
    vi.mocked(readSession).mockResolvedValue(message("B"));
    mount();
    await act(async () => { await preview.open(session("B")); });
    act(() => preview.close(session("A")));
    expect(preview.selected?.id).toBe("B");
    expect(preview.messages).toEqual(message("B"));
  });

  it("卸载后在途失败不再显示错误", async () => {
    const a = deferred<Message[]>();
    vi.mocked(readSession).mockReturnValueOnce(a.promise);
    mount();
    act(() => { void preview.open(session("A")); });
    act(() => renderer?.unmount());
    renderer = undefined;
    await act(async () => { a.reject(new Error("late error")); });
    expect(onError).not.toHaveBeenCalled();
  });
});
