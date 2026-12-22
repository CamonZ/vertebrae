import { createContext, useContext } from "react";
import type { TaskSummaries } from "../../hooks/useTaskSummaries";
import type { TaskSummary } from "../../utils/taskSummary";

const NO_SUMMARIES: Pick<TaskSummaries, "summaries" | "now"> = { summaries: new Map(), now: 0 };

export const TaskSummaryContext = createContext(NO_SUMMARIES);

export function useTaskSummary(taskId: string): { summary: TaskSummary | null; now: number } {
  const { summaries, now } = useContext(TaskSummaryContext);
  return { summary: summaries.get(taskId) ?? null, now };
}
