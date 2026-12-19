import type { KeyboardEvent, ReactNode } from "react";
import type { Task, TaskRun } from "../../bindings";
import { InlineEditField } from "./InlineEditField";
import { NumberInput } from "../atoms/NumberInput";
import { SectionGroup } from "../molecules/SectionGroup";
import { Text } from "../atoms/Text";
import type { EditableHeaderField } from "./TaskDetailHeader";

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
    <div className="flex items-center justify-between py-2">
      <span className="t-label text-[var(--color-fg-mute)]">{label}</span>
      <span className="font-mono text-secondary text-[var(--color-fg)]">{children}</span>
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
  editingField: EditableHeaderField | null;
  editPriority: string | null;
  editLevel: string;
  fieldError: string | null;
  isSubmitting: boolean;
  onStartEdit: (field: EditableHeaderField) => void;
  onFieldChange: (field: EditableHeaderField, value: string) => void;
  onFieldSave: (field: EditableHeaderField, overrideValue?: string) => void;
  onFieldKeyDown: (
    e: KeyboardEvent<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>,
    field: EditableHeaderField,
  ) => void;
  onUpdateTags: (tags: string[]) => Promise<void>;
}

const LEVELS = ["epic", "ticket", "task"] as const;

function PriorityAndLevel({
  taskData,
  editingField,
  editPriority,
  editLevel,
  fieldError,
  isSubmitting,
  onStartEdit,
  onFieldChange,
  onFieldSave,
  onFieldKeyDown,
}: Pick<
  TaskDetailDetailsSectionProps,
  | "taskData"
  | "editingField"
  | "editPriority"
  | "editLevel"
  | "fieldError"
  | "isSubmitting"
  | "onStartEdit"
  | "onFieldChange"
  | "onFieldSave"
  | "onFieldKeyDown"
>) {
  return (
    <>
      <div className="py-3">
        <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">Priority</h4>
        {editingField === "priority" ? (
          <div className="space-y-2">
            <select
              value={editPriority || ""}
              onChange={(e) => { onFieldChange("priority", e.target.value); }}
              onKeyDown={(e) => { onFieldKeyDown(e, "priority"); }}
              onBlur={() => { onFieldSave("priority"); }}
              autoFocus
              disabled={isSubmitting}
              className="w-full rounded-[var(--radius-md)] border border-[var(--color-accent)] bg-[var(--color-bg-1)] px-2 py-1.5 text-content text-[var(--color-fg)] disabled:cursor-not-allowed disabled:opacity-50"
            >
              <option value="">None</option>
              <option value="low">Low</option>
              <option value="medium">Medium</option>
              <option value="high">High</option>
              <option value="critical">Critical</option>
            </select>
            {fieldError && <p className="text-secondary text-[var(--color-err)]">{fieldError}</p>}
          </div>
        ) : (
          <p
            onClick={() => { onStartEdit("priority"); }}
            className="cursor-pointer rounded-[var(--radius-sm)] p-2 text-content text-[var(--color-fg-soft)] hover:bg-[var(--color-bg-2)]"
          >
            {taskData.priority || "None"}
          </p>
        )}
      </div>

      <div className="py-3">
        <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">Level</h4>
        {editingField === "level" ? (
          <div className="space-y-2">
            <div className="flex gap-2">
              {LEVELS.map((level) => (
                <button
                  key={level}
                  type="button"
                  onClick={() => {
                    onFieldChange("level", level);
                    onFieldSave("level", level);
                  }}
                  disabled={isSubmitting}
                  className={`flex-1 cursor-pointer rounded-[var(--radius-md)] px-3 py-1.5 text-content font-medium transition-colors ${
                    editLevel === level
                      ? "bg-[var(--color-accent)] text-[var(--color-bg)]"
                      : "border border-[var(--color-line-strong)] bg-[var(--color-bg-1)] text-[var(--color-fg-soft)] hover:bg-[var(--color-bg-2)]"
                  } disabled:cursor-not-allowed disabled:opacity-50`}
                >
                  {level.charAt(0).toUpperCase() + level.slice(1)}
                </button>
              ))}
            </div>
            {fieldError && <p className="text-secondary text-[var(--color-err)]">{fieldError}</p>}
          </div>
        ) : (
          <p
            onClick={() => { onStartEdit("level"); }}
            className="cursor-pointer rounded-[var(--radius-sm)] p-2 text-content text-[var(--color-fg-soft)] hover:bg-[var(--color-bg-2)]"
          >
            {taskData.level.charAt(0).toUpperCase() + taskData.level.slice(1)}
          </p>
        )}
      </div>
    </>
  );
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
  if (!activeRun && !showMaxConcurrencyInput) return null;
  return (
    <div className="py-3">
      <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">Run settings</h4>
      <div className="space-y-1">
        {activeRun && (
          <DetailRow label="Max concurrency">
            <span data-testid="task-detail-run-max-concurrency">{activeRun.max_concurrency ?? "global"}</span>
          </DetailRow>
        )}
        {showMaxConcurrencyInput && (
          <div className="flex items-center justify-between py-2">
            <label htmlFor="task-detail-max-concurrency" className="t-label text-[var(--color-fg-mute)]" title="Leave blank to use Sacrum's global execution limit" data-testid="task-detail-max-concurrency-label">
              Max concurrency
            </label>
            <NumberInput id="task-detail-max-concurrency" data-testid="task-detail-max-concurrency" size="compact" min={1} max={2147483647} value={maxConcurrencyInput} onValueChange={onMaxConcurrencyChange} placeholder="∞" aria-label="Maximum concurrency" className="font-mono" disabled={runWorkflowDisabled} />
          </div>
        )}
      </div>
    </div>
  );
}

export function TaskDetailDetailsSection(props: TaskDetailDetailsSectionProps) {
  const { taskData } = props;

  return (
    <SectionGroup
      className="accordion"
      label={<Text variant="eyebrow" color="tertiary">Details</Text>}
      testId="details-section"
      ariaLabel="Toggle Details section"
    >
      <div className="divide-y divide-[var(--color-line)] py-2">
        <RunSettingsBlock {...props} />
        <PriorityAndLevel {...props} />

        <div className="py-3">
          <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">Tags</h4>
          <InlineEditField
            value={(taskData.tags ?? []).join(", ")}
            placeholder="Click to add tags (comma-separated)"
            onSave={(value) =>
              props.onUpdateTags(value.split(",").map((t) => t.trim()).filter(Boolean))
            }
          />
        </div>

        <div className="py-3">
          <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">Timeline</h4>
          <div className="space-y-1">
            <DetailRow label="Created">{formatDateTime(taskData.created_at ?? null)}</DetailRow>
            <DetailRow label="Updated">{formatDateTime(taskData.updated_at ?? null)}</DetailRow>
            {taskData.started_at && <DetailRow label="Started">{formatDateTime(taskData.started_at)}</DetailRow>}
            {taskData.completed_at && <DetailRow label="Completed">{formatDateTime(taskData.completed_at)}</DetailRow>}
          </div>
        </div>

        {taskData.worktree && (
          <div className="py-3">
            <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">Worktree</h4>
            <p className="break-all font-mono text-secondary text-[var(--color-fg-soft)]">{taskData.worktree}</p>
          </div>
        )}
      </div>
    </SectionGroup>
  );
}
