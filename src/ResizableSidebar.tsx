import type { ReactNode } from "react";
import ResizablePane from "./ResizablePane";

export default function ResizableSidebar({ children }: { children: ReactNode }) {
  return <ResizablePane side="left">{children}</ResizablePane>;
}
