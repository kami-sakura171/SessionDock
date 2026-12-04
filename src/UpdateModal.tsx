import { Suspense, lazy, useEffect, useState } from "react";
import { checkUpdate, downloadAndApplyUpdate, onUpdateProgress, openExternalUrl } from "./api";
import type { UpdateCheckResult, UpdateProgress } from "./api";

const Markdown = lazy(() => import("./Markdown"));

type Props = {
  initialInfo: UpdateCheckResult | null;
  onChecked: (info: UpdateCheckResult) => void;
  onClose: () => void;
};

const fmtMB = (bytes: number | null) =>
  bytes == null ? "—" : `${(bytes / 1048576).toFixed(2)} MB`;

const fmtDate = (iso: string | null) => {
  if (!iso) return "";
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return "";
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
};

export default function UpdateModal({ initialInfo, onChecked, onClose }: Props) {
  const [mirror, setMirror] = useState(() => localStorage.getItem("updateMirror") || "");
  const [info, setInfo] = useState<UpdateCheckResult | null>(initialInfo);
  const [checking, setChecking] = useState(!initialInfo);
  const [err, setErr] = useState("");
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const [updating, setUpdating] = useState(false);

  async function runCheck(customMirror?: string) {
    const m = (customMirror ?? mirror).trim();
    localStorage.setItem("updateMirror", m);
    setChecking(true);
    setErr("");
    try {
      const res = await checkUpdate(m || undefined);
      setInfo(res);
      onChecked(res);
    } catch (e) {
      setErr(String((e as Error)?.message ?? e));
    } finally {
      setChecking(false);
    }
  }

  useEffect(() => {
    if (!initialInfo) void runCheck();
  }, []);

  useEffect(() => {
    return onUpdateProgress((p) => setProgress(p));
  }, []);

  async function handleUpdate() {
    if (!info?.downloadUrl || !info.assetName || updating) return;
    setUpdating(true);
    setErr("");
    localStorage.setItem("updateMirror", mirror.trim());
    setProgress({ stage: "downloading", downloaded: 0, total: info.assetSize });
    try {
      await downloadAndApplyUpdate({
        downloadUrl: info.downloadUrl,
        assetName: info.assetName,
        expectedSha256: info.sha256,
        mirror: mirror.trim() || undefined,
      });
    } catch (e) {
      setErr(String((e as Error)?.message ?? e));
      setUpdating(false);
      setProgress(null);
    }
  }

  const pct =
    progress && progress.total && progress.total > 0
      ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
      : null;

  return (
    <div className="overlay" onClick={() => !updating && onClose()}>
      <div className="modal updater" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <b>检查更新</b>
          <div style={{ flex: 1 }} />
          <button className="icon-btn" disabled={updating} onClick={onClose} title="关闭">✕</button>
        </div>

        <div className="updater-body">
          <div className="updater-mirror">
            <span className="hint" style={{ flex: "none" }}>镜像前缀</span>
            <input
              type="text"
              disabled={updating || checking}
              value={mirror}
              onChange={(e) => setMirror(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void runCheck();
              }}
              placeholder="可选（直连失败时加速，如 https://gh-proxy.com/）"
            />
            {mirror && (
              <button
                type="button"
                disabled={updating || checking}
                onClick={() => {
                  setMirror("");
                  void runCheck("");
                }}
              >
                清空
              </button>
            )}
            <button type="button" disabled={updating || checking} onClick={() => void runCheck()}>
              {checking ? "检查中…" : "重新检查"}
            </button>
          </div>

          {err && <div className="picker-err" style={{ borderRadius: 8 }}>{err}</div>}
          {err && info?.downloadUrl && <div className="hint">可检查系统代理，或填写镜像前缀后重试；也可通过浏览器下载后手动安装。</div>}

          {checking && !info && <div className="empty">正在从 GitHub Releases 获取最新版本信息…</div>}

          {info && (
            <>
              <div className="updater-summary">
                <div className="updater-vers">
                  <span className="ver-pill">当前 v{info.currentVersion}</span>
                  <span className="hint">→</span>
                  <span className={`ver-pill ${info.hasUpdate ? "new" : ""}`}>
                    最新 v{info.latestVersion}
                  </span>
                  <span className={`badge ${info.hasUpdate ? "claude" : ""}`}>
                    {info.hasUpdate ? "有可用更新" : "已是最新版本"}
                  </span>
                </div>
                <div className="hint" style={{ marginTop: 6 }}>
                  {info.releaseName}
                  {info.publishedAt ? ` · 发布于 ${fmtDate(info.publishedAt)}` : ""}
                  {info.assetName ? ` · ${info.assetName} (${fmtMB(info.assetSize)})` : ""}
                </div>
              </div>

              <div className="updater-notes">
                <Suspense fallback={<div className="md" style={{ whiteSpace: "pre-wrap" }}>{info.notes}</div>}>
                  <Markdown text={info.notes || "该版本未附带更新说明。"} />
                </Suspense>
              </div>
            </>
          )}

          {progress && (
            <div className="updater-prog">
              <div className="updater-prog-top">
                <span>
                  {progress.stage === "downloading"
                    ? "正在下载更新…"
                    : progress.stage === "verifying"
                      ? "正在校验 SHA-256…"
                      : "正在应用更新并重启…"}
                </span>
                <span className="mono">
                  {fmtMB(progress.downloaded)}
                  {progress.total ? ` / ${fmtMB(progress.total)}` : ""}
                  {pct !== null ? ` (${pct}%)` : ""}
                </span>
              </div>
              <div className="updater-bar">
                <div className="updater-bar-fill" style={{ width: `${pct ?? 100}%` }} />
              </div>
            </div>
          )}
        </div>

        <div className="modal-actions">
          {info?.htmlUrl && (
            <button
              type="button"
              onClick={() => {
                void openExternalUrl(info.htmlUrl).catch((e) =>
                  setErr(`无法打开浏览器：${String((e as Error)?.message ?? e)}`)
                );
              }}
            >
              在浏览器中查看
            </button>
          )}
          {info?.downloadUrl && (
            <button type="button" disabled={updating} onClick={() => {
              void openExternalUrl(info.downloadUrl!).catch((e) => setErr(`无法打开浏览器：${String((e as Error)?.message ?? e)}`));
            }}>
              在浏览器中下载
            </button>
          )}
          <div style={{ flex: 1 }} />
          <button type="button" disabled={updating} onClick={onClose}>
            {info?.hasUpdate ? "暂不更新" : "关闭"}
          </button>
          {info?.hasUpdate && info.downloadUrl && (
            <button type="button" className="primary" disabled={updating || checking} onClick={() => void handleUpdate()}>
              {updating
                ? "更新中…"
                : info.mode === "portable" && !info.assetName?.toLowerCase().includes("setup")
                  ? "下载并热替换重启"
                  : "下载并安装更新"}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
