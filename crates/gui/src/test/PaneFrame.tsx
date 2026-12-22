import type { ReactNode } from "react";
import { PAGE_PANE_ID, paneAttributes } from "../panes/paneAttributes";
import { onRowsKeyDown } from "../panes/rows";

export function PaneFrame({ children }: { children: ReactNode }) {
  return (
    <div {...paneAttributes(PAGE_PANE_ID)} onKeyDown={onRowsKeyDown}>
      {children}
    </div>
  );
}
