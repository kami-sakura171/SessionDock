import { act, create } from "react-test-renderer";
import { afterEach, expect, it, vi } from "vitest";
import Markdown from "./Markdown";
import { openExternalUrl, openMessagePath } from "./api";

vi.mock("./api", () => ({ openExternalUrl: vi.fn(), openMessagePath: vi.fn() }));

afterEach(() => { vi.resetAllMocks(); });

function mount() {
  const flash = vi.fn();
  const renderer = create(<Markdown text="" cwd="C:/work" flash={flash} />);
  const md = renderer.root.findByProps({ className: "md" });
  async function activate(href: string, event = "onClick", button = 0) {
    const preventDefault = vi.fn();
    const target = { closest: () => ({ getAttribute: () => href }) };
    const input = event === "onKeyDown" ? { type: "keydown", key: "Enter" } : { type: event.slice(2).toLowerCase(), button };
    await act(async () => { md.props[event]({ target, preventDefault, ...input }); });
    expect(preventDefault).toHaveBeenCalledOnce();
  }
  return { activate, flash };
}

it("routes nested clicks, middle clicks and Enter once, ignoring right clicks", async () => {
  const { activate, flash } = mount();
  await activate("https://example.org");
  await activate("tel:+123", "onAuxClick", 1);
  await activate("mailto:a@b.com", "onKeyDown");
  await activate("https://example.org", "onAuxClick", 2);
  expect(vi.mocked(openExternalUrl).mock.calls.flat()).toEqual(["https://example.org/", "tel:+123", "mailto:a@b.com"]);
  expect(flash).not.toHaveBeenCalled();
});

it("passes cwd and reports reveal, missing paths and opener errors", async () => {
  const { activate, flash } = mount();
  vi.mocked(openMessagePath).mockResolvedValueOnce("revealed").mockRejectedValueOnce("missing");
  vi.mocked(openExternalUrl).mockRejectedValueOnce(new Error("no handler"));
  await activate("src/tool.cmd:4:5");
  expect(openMessagePath).toHaveBeenCalledWith("src/tool.cmd", "C:/work");
  expect(flash).toHaveBeenCalledWith(expect.stringContaining("定位"));
  await activate("missing.md");
  await activate("https://example.com");
  expect(flash).toHaveBeenCalledWith(expect.stringContaining("missing"));
  expect(flash).toHaveBeenCalledWith(expect.stringContaining("no handler"));
});

it("never invokes either opener for internal, dangerous or fragment links", async () => {
  const { activate, flash } = mount();
  for (const link of ["#missing", "conversation://id", "javascript:alert(0)", "http://"]) await activate(link);
  expect(flash).toHaveBeenCalledTimes(4);
  expect(openExternalUrl).not.toHaveBeenCalled();
  expect(openMessagePath).not.toHaveBeenCalled();
});
