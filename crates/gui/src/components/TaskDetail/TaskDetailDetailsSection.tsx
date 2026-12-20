import type { ReactNode } from "react";
import type { Task, TaskRun } from "../../bindings";
import { NumberInput } from "../atoms/NumberInput";
import { SectionGroup } from "../molecules/SectionGroup";
import { GroupLabel } from "./FieldLabel";

function formatDateTime(isoString: string | null): string {
  if (!isoString) return "-";
  try {
    return new Date(isoString).toLocaleString(undefined, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return isoString;
  }
}

function DetailRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid grid-cols-[8rem_1fr] items-center gap-3 py-0.5">
      <span className="text-secondary text-[var(--color-fg-mute)]">{label}</span>
      <span className="min-w-0 break-all font-mono text-secondary text-[var(--color-fg-soft)]">{children}</span>
    </div>
  );
}

export interface TaskDetailDetailsSectionProps {
  taskData: Task;
  activeRun: TaskRun | null;
  showMaxConcurrencyInput: boolean;
  maxConcurrencyInput: string;
  onMaxConcurrencyChange: (value: string) => void;
  runWorkflowDisabled: boolean;
}

function RunSettingsBlock({
  activeRun,
  showMaxConcurrencyInput,
  maxConcurrencyInput,
  onMaxConcurrencyChange,
  runWorkflowDisabled,
}: Pick<
  TaskDetailDetailsSectionProps,
  "activeRun" | "showMaxConcurrencyInput" | "maxConcurrencyInput" | "onMaxConcurrencyChange" | "runWorkflowDisabled"
>) {
  return (
    <>
      {activeRun && (
        <DetailRow label="Max concurrency">
          <span data-testid="task-detail-run-max-concurrency">{activeRun.max_concurrency ?? "global"}</span>
        </DetailRow>
      )}
      {showMaxConcurrencyInput && (
        <div className="grid grid-cols-[8rem_1fr] items-center gap-3 py-0.5">
          <label htmlFor="task-detail-max-concurrency" className="text-secondary text-[var(--color-fg-mute)]" title="Leave blank to use Sacrum's global execution limit" data-testid="task-detail-max-concurrency-label">
            Max concurrency
          </label>
          <NumberInput id="task-detail-max-concurrency" data-testid="task-detail-max-concurrency" size="compact" min={1} max={2147483647} value={maxConcurrencyInput} onValueChange={onMaxConcurrencyChange} placeholder="∞" aria-label="Maximum concurrency" className="font-mono" disabled={runWorkflowDisabled} />
        </div>
      )}
    </>
  );
}

export function TaskDetailDetailsSection(props: TaskDetailDetailsSectionProps) {
  const { taskData } = props;

  return (
    <SectionGroup
      className="accordion"
      label={<GroupLabel>Details</GroupLabel>}
      testId="details-section"
      ariaLabel="Toggle Details section"
    >
      <div className="py-1">
        <RunSettingsBlock {...props} />
        <DetailRow label="Created">{formatDateTime(taskData.created_at ?? null)}</DetailRow>
        <DetailRow label="Updated">{formatDateTime(taskData.updated_at ?? null)}</DetailRow>
        {taskData.started_at && <DetailRow label="Started">{formatDateTime(taskData.started_at)}</DetailRow>}
        {taskData.completed_at && <DetailRow label="Completed">{formatDateTime(taskData.completed_at)}</DetailRow>}
        {taskData.worktree && <DetailRow label="Worktree">{taskData.worktree}</DetailRow>}
      </div>
    </SectionGroup>
  );
}
