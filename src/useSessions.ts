import { useEffect, useRef, useState } from "react";
import { listSessions, onSessionsUpdated } from "./api";
import type { PlatformInfo, Session } from "./api";

/** 扫描事件可能早于 invoke 返回：事件更新列表，手动刷新的完成状态由请求确认。 */
export function useSessions(notify: (message: string) => void) {
  const [sessions, setSessions] = useState<Session[]>([]);
  const [platforms, setPlatforms] = useState<PlatformInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshFeedback, setRefreshFeedback] = useState("");
  const version = useRef(0);
  const eventRevision = useRef(0);
  const active = useRef<number | null>(null);
  const notifyRef = useRef(notify);
  notifyRef.current = notify;

  async function load(force = false, manual = false) {
    if (manual && active.current !== null) return;
    const token = ++version.current;
    const revision = eventRevision.current;
    active.current = token;
    setLoading(true);
    setRefreshing(manual);
    if (manual) setRefreshFeedback("");
    try {
      const data = await listSessions(force);
      if (token !== version.current) return;
      if (force || revision === eventRevision.current) {
        setSessions(data.sessions);
        setPlatforms(data.platforms);
      }
      if (manual) {
        const failed = data.platforms.filter((platform) => platform.error);
        const message = failed.length
          ? `刷新完成，共 ${data.sessions.length} 个会话；${failed.map((p) => p.label).join("、")}读取失败`
          : `刷新完成，共 ${data.sessions.length} 个会话`;
        setRefreshFeedback(message);
        notifyRef.current(message);
      }
    } catch (error) {
      if (token !== version.current) return;
      const detail = String((error as Error)?.message ?? error).replace(/^Error:\s*/, "");
      const message = `${manual ? "刷新失败" : "读取失败"}：${detail}`;
      if (manual) setRefreshFeedback(message);
      notifyRef.current(message);
    } finally {
      if (token === version.current) {
        active.current = null;
        setLoading(false);
        setRefreshing(false);
      }
    }
  }

  useEffect(() => {
    let disposed = false;
    const off = onSessionsUpdated((data) => {
      if (disposed) return;
      eventRevision.current++;
      setSessions(data.sessions);
      setPlatforms(data.platforms);
      if (active.current === null) setLoading(false);
    });
    void load(false);
    return () => { disposed = true; version.current++; active.current = null; off(); };
  }, []);

  return { sessions, setSessions, platforms, loading, refreshing, refreshFeedback, load, refresh: () => load(true, true) };
}
