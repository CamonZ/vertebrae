import type { ProjectScope } from "../../bindings";
import { performTaskAction } from "../../utils/performTaskAction";
import { TASK_ACTION_LABELS, type TaskAction } from "../../utils/taskSummary";
import { Button, type ButtonVariant } from "../atoms/Button";

interface TaskActionButtonProps {
  action: TaskAction;
  taskTitle: string;
  scope?: ProjectScope | null;
  variant?: ButtonVariant;
}

export function TaskActionButton({ action, taskTitle, scope, variant = "secondary" }: TaskActionButtonProps) {
  const label = TASK_ACTION_LABELS[action.kind];

  return (
    <Button
      size="sm"
      variant={variant}
      aria-label={`${label}: ${taskTitle}`}
      data-testid="task-summary-action"
      data-action={action.kind}
      onClick={(event) => {
        event.stopPropagation();
        void performTaskAction(action, scope);
      }}
    >
      {label}
    </Button>
  );
}
