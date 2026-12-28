import type { ProjectScope } from "../../bindings";
import { useChatReview } from "../ChatWindow/useChatReview";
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
  const review = useChatReview(action.kind === "review-changes" ? action.sessionId : null);
  const run = () => {
    if (action.kind === "review-changes") review?.open();
    else void performTaskAction(action, scope);
  };

  return (
    <>
      <Button
        size="sm"
        loading={review?.opening ?? false}
        variant={variant}
        aria-label={`${label}: ${taskTitle}`}
        data-testid="task-summary-action"
        data-action={action.kind}
        onClick={(event) => {
          event.stopPropagation();
          run();
        }}
      >
        {label}
      </Button>
      {review?.error && (
        <span role="alert" className="text-secondary text-[var(--color-err)]">
          {review.error}
        </span>
      )}
    </>
  );
}
