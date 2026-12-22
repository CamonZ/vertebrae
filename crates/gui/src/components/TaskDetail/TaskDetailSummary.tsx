import type { ProjectScope, Task } from "../../bindings";
import type { ProjectTarget } from "../../query/projectTarget";
import { TaskActionButton } from "../TaskSummary/TaskActionButton";
import { TaskSummaryLine } from "../TaskSummary/TaskSummaryLine";
import { TaskSummaryProvider } from "../TaskSummary/TaskSummaryProvider";
import { useTaskSummary } from "../TaskSummary/taskSummaryContext";

function SummaryAction({ task, scope }: { task: Task; scope: ProjectScope }) {
  const action = useTaskSummary(task.id).summary?.need?.action;
  const isAnsweredBelow = action?.kind === "answer-gate";

  return action && !isAnsweredBelow ? <TaskActionButton action={action} taskTitle={task.title} scope={scope} /> : null;
}

export function TaskDetailSummary({ task, target, scope }: { task: Task; target: ProjectTarget; scope: ProjectScope }) {
  return (
    <TaskSummaryProvider target={target}>
      <div
        className="flex min-h-[26px] shrink-0 items-center justify-between gap-3 px-[var(--s-5)] pb-[var(--s-3)]"
        data-testid="task-detail-summary"
      >
        <TaskSummaryLine taskId={task.id} className="wraps" />
        <SummaryAction task={task} scope={scope} />
      </div>
    </TaskSummaryProvider>
  );
}
