import { useEffect, useRef, useState } from "react";
import { readSession } from "./api";
import type { Message, Session } from "./api";

/** 请求序号同时约束内容、错误和 loading，关闭预览也会作废在途请求。 */
export function useSessionPreview(onError: (error: unknown) => void) {
  const [selected, setSelected] = useState<Session | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [loadingMsg, setLoadingMsg] = useState(false);
  const request = useRef(0);
  const currentKey = useRef<string | null>(null);

  useEffect(() => () => { request.current++; }, []);

  async function open(session: Session) {
    const version = ++request.current;
    currentKey.current = `${session.platform}:${session.id}`;
    setSelected(session);
    setMessages([]);
    setLoadingMsg(true);
    try {
      const data = await readSession(session.platform, session.id);
      if (request.current === version) setMessages(data);
    } catch (error) {
      if (request.current === version) onError(error);
    } finally {
      if (request.current === version) setLoadingMsg(false);
    }
  }

  function close(session?: Session) {
    if (session && currentKey.current !== `${session.platform}:${session.id}`) return;
    request.current++;
    currentKey.current = null;
    setSelected(null);
    setMessages([]);
    setLoadingMsg(false);
  }

  return { selected, setSelected, messages, loadingMsg, open, close };
}
