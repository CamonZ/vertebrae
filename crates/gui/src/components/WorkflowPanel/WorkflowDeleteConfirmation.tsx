import { skipToken, useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { commands, type PipelineWorkflow, type ProjectScope } from "../../bindings";
import { errorMessage, queryKeys, unwrapCommand } from "../../query";
import { DeleteConfirmation } from "../DeleteConfirmation";

interface WorkflowDeleteConfirmationProps {
  workflow: PipelineWorkflow;
  scope: ProjectScope | null;
  onDelete: () => Promise<void>;
  onCancel: () => void;
}

const plural = (count: number, noun: string) => `${String(count)} ${noun}${count === 1 ? "" : "s"}`;

export function assignedTasksNotice(count: number): string {
  if (count === 0) return "No tasks are assigned to this workflow.";

  return `${plural(count, "task")} ${count === 1 ? "is" : "are"} assigned to this workflow. Move ${count === 1 ? "it" : "them"} to another workflow before deleting it.`;
}

export function cascadeNotice(steps: number, routes: number): string | null {
  const counts: [number, string][] = [[steps, "step"], [routes, "route"]];
  const parts = counts.filter(([count]) => count > 0).map(([count, noun]) => plural(count, noun));
  if (parts.length === 0) return null;

  return `Its ${parts.join(" and ")} ${steps + routes === 1 ? "is" : "are"} deleted with it.`;
}

function useAssignedTaskCount(workflowId: string, scope: ProjectScope | null) {
  const query = useQuery({
    queryKey: [...queryKeys.workflows.detail(scope, workflowId), "assignedTasks"],
    queryFn: scope ? () => unwrapCommand(commands.getWorkflowWithTasks(workflowId, scope)) : skipToken,
    staleTime: 0,
  });

  return { count: query.data?.tasks.length ?? null, error: query.error ? errorMessage(query.error) : null };
}

export function WorkflowDeleteConfirmation({ workflow, scope, onDelete, onCancel }: WorkflowDeleteConfirmationProps) {
  const { count, error: countError } = useAssignedTaskCount(workflow.id, scope);
  const cascade = cascadeNotice(workflow.workflow_steps.length, workflow.transitions.length);
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const deletable = count === 0;

  const confirm = () => {
    if (!deletable) return;
    setDeleting(true);
    setError(null);
    onDelete().catch((cause: unknown) => {
      setError(errorMessage(cause));
      setDeleting(false);
    });
  };

  return (
    <DeleteConfirmation
      itemType="workflow"
      itemName={workflow.name}
      isDeleting={deleting}
      error={error ?? countError}
      onConfirm={confirm}
      onCancel={onCancel}
      testId="workflow-delete-confirmation"
      canConfirm={deletable}
    >
      <p className="text-content text-[var(--color-fg-soft)]" data-testid="workflow-delete-task-count">
        {count === null ? "Counting assigned tasks…" : assignedTasksNotice(count)}
      </p>
      {deletable && cascade && <p className="text-secondary text-[var(--color-fg-mute)]">{cascade}</p>}
    </DeleteConfirmation>
  );
}
