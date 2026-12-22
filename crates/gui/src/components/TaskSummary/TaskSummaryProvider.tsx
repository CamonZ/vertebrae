import type { ReactNode } from "react";
import { useTaskSummaries } from "../../hooks/useTaskSummaries";
import type { ProjectTarget } from "../../query/projectTarget";
import { TaskSummaryContext } from "./taskSummaryContext";

export function TaskSummaryProvider({ target, children }: { target?: ProjectTarget; children: ReactNode }) {
  const summaries = useTaskSummaries(target);
  return <TaskSummaryContext.Provider value={summaries}>{children}</TaskSummaryContext.Provider>;
}
