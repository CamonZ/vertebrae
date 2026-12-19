import { createContext } from "react";

export interface WorkspaceChrome {
  expanded: boolean;
  historyVisible: boolean;
  onToggleExpanded: () => void;
  onToggleHistory: () => void;
}

export const WorkspaceChromeContext = createContext<WorkspaceChrome | null>(
  null
);
