import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, describe, expect, it, vi } from "vitest";
import { listSessions, onSessionsUpdated } from "./api";
import type { SessionsPayload } from "./api";
import { useSessions } from "./useSessions";

vi.mock("./api", () => ({ listSessions: vi.fn(), onSessionsUpdated: vi.fn() }));
const payload = (count = 0): SessionsPayload => ({
  sessions: Array.from({ length: count }, (_, i) => ({ id: String(i), platform: "codex", title: `session-${i}` })) as SessionsPayload["sessions"],
  platforms: [{ platform: "codex", label: "Codex", count, error: null }],
});
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

describe("主界面刷新反馈", () => {
  let renderer: ReactTestRenderer | undefined;
  let state!: ReturnType<typeof useSessions>;
  let event!: (data: SessionsPayload) => void;
  const notify = vi.fn();
  const unsubscribe = vi.fn();

  async function mount(initial = payload()) {
    vi.mocked(listSessions).mockResolvedValueOnce(initial);
    vi.mocked(onSessionsUpdated).mockImplementation((callback) => { event = callback; return unsubscribe; });
    function Probe() { state = useSessions(notify); return null; }
    await act(async () => { renderer = create(<Probe />); });
  }
  afterEach(() => {
    act(() => renderer?.unmount());
    renderer = undefined;
    vi.resetAllMocks();
  });

  it("启动和后台扫描保持安静，手动刷新成功后明确反馈数量", async () => {
    await mount();
    act(() => event(payload(1)));
    expect(notify).not.toHaveBeenCalled();
    vi.mocked(listSessions).mockResolvedValueOnce(payload(3));
    await act(async () => { await state.refresh(); });
    expect(listSessions).toHaveBeenLastCalledWith(true);
    expect(state.refreshFeedback).toBe("刷新完成，共 3 个会话");
    expect(notify).toHaveBeenCalledOnce();
    expect(state.loading).toBe(false);
  });

  it("扫描事件早于 invoke 返回时，不丢失完成反馈也不提前恢复按钮", async () => {
    await mount();
    const request = deferred<SessionsPayload>();
    vi.mocked(listSessions).mockReturnValueOnce(request.promise);
    act(() => { void state.refresh(); });
    expect(state.refreshing).toBe(true);
    act(() => event(payload(2)));
    expect(state.sessions).toHaveLength(2);
    expect(state.loading).toBe(true);
    expect(state.refreshFeedback).toBe("");
    await act(async () => request.resolve(payload(2)));
    expect(state.refreshFeedback).toBe("刷新完成，共 2 个会话");
    expect(notify).toHaveBeenCalledOnce();
    expect(state.refreshing).toBe(false);
  });

  it("invoke 先返回时，随后的扫描事件不会重复弹完成提示", async () => {
    await mount();
    vi.mocked(listSessions).mockResolvedValueOnce(payload(2));
    await act(async () => { await state.refresh(); });
    act(() => event(payload(2)));
    expect(notify).toHaveBeenCalledOnce();
    expect(state.refreshFeedback).toContain("刷新完成");
  });

  it("刷新失败保留原列表，反馈失败而不报告成功", async () => {
    await mount(payload(2));
    vi.mocked(listSessions).mockRejectedValueOnce(new Error("disk unavailable"));
    await act(async () => { await state.refresh(); });
    expect(state.sessions).toHaveLength(2);
    expect(state.refreshFeedback).toBe("刷新失败：disk unavailable");
    expect(notify).toHaveBeenCalledWith("刷新失败：disk unavailable");
    expect(state.loading).toBe(false);
  });

  it("部分平台失败时明确说明，不显示全部成功", async () => {
    await mount();
    const result = payload(1);
    result.platforms[0].error = "database locked";
    vi.mocked(listSessions).mockResolvedValueOnce(result);
    await act(async () => { await state.refresh(); });
    expect(state.refreshFeedback).toBe("刷新完成，共 1 个会话；Codex读取失败");
  });

  it("数据没有变化时每次手动刷新仍有反馈，重复点击不会并发请求", async () => {
    await mount(payload(1));
    const request = deferred<SessionsPayload>();
    vi.mocked(listSessions).mockReturnValueOnce(request.promise);
    act(() => { void state.refresh(); void state.refresh(); });
    expect(listSessions).toHaveBeenCalledTimes(2); // startup + one refresh
    await act(async () => request.resolve(payload(1)));
    vi.mocked(listSessions).mockResolvedValueOnce(payload(1));
    await act(async () => { await state.refresh(); });
    expect(notify).toHaveBeenCalledTimes(2);
    expect(state.refreshFeedback).toBe("刷新完成，共 1 个会话");
  });

  it("后台结果先到时，较晚返回的启动快照不能覆盖它", async () => {
    const startup = deferred<SessionsPayload>();
    vi.mocked(listSessions).mockReturnValueOnce(startup.promise);
    await mount();
    act(() => event(payload(4)));
    await act(async () => startup.resolve(payload(1)));
    expect(state.sessions).toHaveLength(4);
    expect(notify).not.toHaveBeenCalled();
  });

  it("卸载后不再反馈在途刷新结果", async () => {
    await mount();
    const request = deferred<SessionsPayload>();
    vi.mocked(listSessions).mockReturnValueOnce(request.promise);
    act(() => { void state.refresh(); });
    act(() => renderer?.unmount());
    renderer = undefined;
    await act(async () => request.resolve(payload(2)));
    expect(notify).not.toHaveBeenCalled();
    expect(unsubscribe).toHaveBeenCalledOnce();
  });
});
