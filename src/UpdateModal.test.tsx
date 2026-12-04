import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import UpdateModal from "./UpdateModal";
import { checkUpdate, downloadAndApplyUpdate, onUpdateProgress, openExternalUrl } from "./api";
import type { UpdateCheckResult } from "./api";

vi.mock("./api", () => ({ checkUpdate: vi.fn(), downloadAndApplyUpdate: vi.fn(), onUpdateProgress: vi.fn(), openExternalUrl: vi.fn() }));
vi.mock("./Markdown", () => ({ default: () => null }));

const info: UpdateCheckResult = {
  currentVersion: "0.2.10", latestVersion: "0.2.11", hasUpdate: true, releaseName: "v0.2.11", notes: "fixes",
  publishedAt: null, htmlUrl: "https://github.com/kami-sakura171/SessionDock/releases/tag/v0.2.11", mode: "nsis",
  assetName: "SessionDock-Setup-0.2.11.exe", assetSize: 7343553, sha256: "c".repeat(64),
  downloadUrl: "https://github.com/kami-sakura171/SessionDock/releases/download/v0.2.11/SessionDock-Setup-0.2.11.exe",
};
let renderer: ReactTestRenderer;
beforeEach(() => {
  vi.stubGlobal("localStorage", { getItem: vi.fn(() => ""), setItem: vi.fn() });
  vi.mocked(onUpdateProgress).mockReturnValue(vi.fn());
  vi.mocked(openExternalUrl).mockResolvedValue(undefined);
});
afterEach(() => {
  act(() => renderer?.unmount());
  vi.resetAllMocks();
  vi.unstubAllGlobals();
});
async function mount() {
  await act(async () => {
    renderer = create(<UpdateModal initialInfo={info} onChecked={() => {}} onClose={() => {}} />);
    await vi.dynamicImportSettled();
  });
}
const updateButton = () => renderer.root.findAllByType("button").find((button) => button.props.className === "primary")!;

it("检查后修改镜像，不用重新检查即可按当前设置重试下载", async () => {
  vi.mocked(downloadAndApplyUpdate).mockRejectedValue(new Error("连接失败"));
  await mount();
  act(() => renderer.root.findByType("input").props.onChange({ target: { value: " https://mirror.example " } }));
  await act(async () => { await updateButton().props.onClick(); });
  expect(checkUpdate).not.toHaveBeenCalled();
  expect(downloadAndApplyUpdate).toHaveBeenCalledWith({ downloadUrl: info.downloadUrl, assetName: info.assetName, expectedSha256: info.sha256, mirror: "https://mirror.example" });
  expect(localStorage.setItem).toHaveBeenCalledWith("updateMirror", "https://mirror.example");
  expect(updateButton().props.disabled).toBe(false);
  expect(renderer.root.findAllByProps({ className: "picker-err" })[0].children).toEqual(["连接失败"]);
});

it("下载失败后保留浏览器直接下载入口，且不触发应用内安装", async () => {
  vi.mocked(downloadAndApplyUpdate).mockRejectedValue(new Error("下载超时"));
  await mount();
  await act(async () => { await updateButton().props.onClick(); });
  const browserButton = renderer.root.findAllByType("button").find((button) => button.children.includes("在浏览器中下载"))!;
  await act(async () => { await browserButton.props.onClick(); });
  expect(openExternalUrl).toHaveBeenCalledWith(info.downloadUrl);
  expect(downloadAndApplyUpdate).toHaveBeenCalledTimes(1);
  expect(renderer.toJSON()).not.toBeNull();
});
