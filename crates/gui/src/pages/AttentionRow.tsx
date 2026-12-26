import type { Task } from "../bindings";
import { Glyph, IdChip } from "../components/shared/HearthPrimitives";
import { TaskActionButton } from "../components/TaskSummary/TaskActionButton";
import { TaskSummaryLine } from "../components/TaskSummary/TaskSummaryLine";
import { useTaskSummary } from "../components/TaskSummary/taskSummaryContext";
import { openingRow, rowTargetMark } from "../panes/rows";
import { useSelectedProjectTaskId } from "../stores/uiSelectors";
import { useUIStore } from "../stores/uiStore";

export function AttentionRow({ task }: { task: Task }) {
  const openTask = useUIStore((state) => state.openTask);
  const isSelected = useSelectedProjectTaskId() === task.id;
  const action = useTaskSummary(task.id).summary?.need?.action;

  return (
    <li className={`attention-row ${isSelected ? "sel" : ""}`} data-testid="attention-row" data-task-id={task.id} {...openingRow(task.id)}>
      <span className="t-glyph">
        <Glyph level={task.level} accent={isSelected} />
      </span>
      <IdChip id={task.id} taskKey={task.key} kind="task" level={task.level} className="t-id" />
      <button
        type="button"
        {...rowTargetMark}
        className="attention-title"
        title={task.title}
        aria-current={isSelected || undefined}
        onClick={() => { openTask(task.id); }}
      >
        {task.title}
      </button>
      <TaskSummaryLine taskId={task.id} />
      <span className="attention-action">{action && <TaskActionButton action={action} taskTitle={task.title} />}</span>
    </li>
  );
}
