import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import PathPickerModal from "./PathPickerModal";
import { listDir } from "./api";
import type { DirListing } from "./api";

vi.mock("./api", () => ({ listDir: vi.fn(), mkdir: vi.fn() }));
const listing = (current: string): DirListing => ({ current, parent: "E:\\", items: [], shortcuts: [], drives: [] });
let renderer: ReactTestRenderer;
beforeEach(() => {
  vi.stubGlobal("localStorage", { getItem: vi.fn(), setItem: vi.fn() });
});
afterEach(() => {
  act(() => renderer?.unmount());
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

it("目录导航乱序返回时仍保持最新目录，导航中不能导出旧目录", async () => {
  let finishA!: (value: DirListing) => void;
  let finishB!: (value: DirListing) => void;
  vi.mocked(listDir).mockResolvedValueOnce(listing("E:\\start"))
    .mockReturnValueOnce(new Promise((resolve) => { finishA = resolve; }))
    .mockReturnValueOnce(new Promise((resolve) => { finishB = resolve; }));
  const onConfirm = vi.fn();
  await act(async () => { renderer = create(<PathPickerModal mode="pick-dir" onCancel={() => {}} onConfirm={onConfirm} />); });
  const input = () => renderer.root.findByProps({ className: "picker-path" });
  act(() => input().props.onChange({ target: { value: "E:\\A" } }));
  act(() => input().props.onKeyDown({ key: "Enter" }));
  const confirm = () => renderer.root.findAllByType("button").find((button) => button.props.className === "primary")!;
  expect(confirm().props.disabled).toBe(true);
  await act(async () => { await confirm().props.onClick(); });
  expect(onConfirm).not.toHaveBeenCalled();
  act(() => input().props.onChange({ target: { value: "E:\\B" } }));
  act(() => input().props.onKeyDown({ key: "Enter" }));
  await act(async () => { finishB(listing("E:\\B")); });
  await act(async () => { finishA(listing("E:\\A")); });
  expect(input().props.value).toBe("E:\\B");
  await act(async () => { await confirm().props.onClick(); });
  expect(onConfirm).toHaveBeenCalledWith("E:\\B");
  expect(localStorage.setItem).toHaveBeenLastCalledWith("lastExportDir", "E:\\B");
});
