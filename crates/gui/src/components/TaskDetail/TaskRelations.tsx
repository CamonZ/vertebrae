"use client";

import type { ProjectScope } from "../../bindings";
import { useState, useEffect, useMemo, useCallback, type ReactNode } from "react";
import { commands } from "../../bindings";
import { useQuery } from "@tanstack/react-query";
import { taskListOptions } from "../../query/taskListOptions";
import { errorMessage, queryClient } from "../../query";
import { NavigableReference, ScanIdentifier } from "../shared/EntityId";
import { Badge } from "../atoms/Badge";

interface TaskRelationsProps {
  scope: ProjectScope;
  taskId?: string | undefined;
  parentId: string | null;
  childrenIds: string[];
  dependsOnIds: string[];
  dependentIds: string[];
  onTaskSelect?: ((taskId: string) => void) | undefined;
  onRelationshipChange?: (() => void) | undefined;
}

const PICKER_INPUT = "w-full rounded-[var(--radius-sm)] border border-[var(--color-line)] bg-[var(--color-bg-1)] px-3 py-2 text-content text-[var(--color-fg)] placeholder-[var(--color-fg-faint)]";
const EDITABLE_ROW = "cursor-pointer rounded-[var(--radius-sm)] p-2 hover:bg-[var(--color-bg-2)] transition-colors";
const ICON_BTN = "p-1.5 rounded-[var(--radius-sm)] text-[var(--color-fg-mute)] transition-colors cursor-pointer";

const Icon = ({ d, className = "h-4 w-4", strokeWidth = 2 }: { d: string; className?: string; strokeWidth?: number }) => (
  <svg className={className} fill="none" stroke="currentColor" viewBox="0 0 24 24">
    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={strokeWidth} d={d} />
  </svg>
);

function TaskLink({ taskId, onClick }: { taskId: string; onClick?: ((taskId: string) => void) | undefined }) {
  return (
    <span
      role="button"
      tabIndex={0}
      onClick={() => onClick?.(taskId)}
      onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick?.(taskId); } }}
      className="inline-flex items-center rounded-[var(--radius-sm)] bg-[var(--color-bg-2)] px-2 py-1 font-mono text-secondary text-[var(--color-fg-soft)] transition-colors hover:bg-[var(--color-accent-wash)] hover:text-[var(--color-accent)] cursor-pointer"
      title={`View task ${taskId}`}
    >
      <NavigableReference id={taskId} kind="task" testId="task-relation-id" />
    </span>
  );
}

function RelationSection({
  title,
  icon,
  taskIds,
  emptyMessage,
  onTaskSelect,
}: {
  title: string;
  icon: ReactNode;
  taskIds: string[];
  emptyMessage: string;
  onTaskSelect?: ((taskId: string) => void) | undefined;
}) {
  return (
    <div className="border-b border-[var(--color-line)] pb-3 last:border-b-0 last:pb-0">
      <div className="mb-2 flex items-center gap-2">
        <span className="text-[var(--color-fg-mute)]">{icon}</span>
        <span className="text-content font-medium text-[var(--color-fg)]">{title}</span>
        <Badge count={taskIds.length} intent="neutral" bordered />
      </div>
      {taskIds.length > 0 ? (
        <div className="flex flex-wrap gap-2">
          {taskIds.map((id) => <TaskLink key={id} taskId={id} onClick={onTaskSelect} />)}
        </div>
      ) : (
        <p className="text-content text-[var(--color-fg-mute)]">{emptyMessage}</p>
      )}
    </div>
  );
}

function TaskPickerShell({
  scope,
  taskId,
  actions,
  renderList,
}: {
  scope: ProjectScope;
  taskId: string;
  actions: ReactNode;
  renderList: (tasks: Array<{ id: string; title: string }>) => ReactNode;
}) {
  const [query, setQuery] = useState("");
  const { data: tasks, isLoading, error } = useQuery(taskListOptions(scope), queryClient);
  const filtered = useMemo(() => {
    const q = query.toLowerCase();
    return (tasks ?? []).filter(
      (t) => t.id !== taskId && (t.title.toLowerCase().includes(q) || t.id.toLowerCase().includes(q)),
    );
  }, [tasks, taskId, query]);

  return (
    <div className="flex items-start gap-2">
      <span className="mt-2.5 h-2 w-2 flex-shrink-0 rounded-full bg-[var(--color-warn)]" />
      <div className="flex-1 min-w-0 space-y-2">
        <input type="text" placeholder="Search tasks..." value={query} onChange={(e) => { setQuery(e.target.value); }} autoFocus className={PICKER_INPUT} />
        {error && <div className="rounded-[var(--radius-sm)] bg-[var(--color-err-wash)] p-2 text-secondary text-[var(--color-err)]">{errorMessage(error)}</div>}
        {isLoading ? (
          <div className="text-center text-secondary text-[var(--color-fg-mute)] py-4">Loading tasks...</div>
        ) : filtered.length === 0 ? (
          <div className="text-center text-secondary text-[var(--color-fg-mute)] py-4">No tasks found</div>
        ) : (
          <div className="max-h-48 overflow-y-auto space-y-1 rounded-[var(--radius-sm)] border border-[var(--color-line)] bg-[var(--color-bg-2)] p-1">
            {renderList(filtered)}
          </div>
        )}
      </div>
      <div className="flex-shrink-0 flex items-center gap-1 mt-1.5">{actions}</div>
    </div>
  );
}

const CancelButton = ({ onClick }: { onClick: () => void }) => (
  <button type="button" onClick={onClick} className={`${ICON_BTN} hover:bg-[var(--color-bg-2)] hover:text-[var(--color-fg)]`} title="Cancel (Esc)" aria-label="Cancel">
    <Icon d="M6 18L18 6M6 6l12 12" />
  </button>
);

function DependencyPicker({
  scope,
  taskId,
  currentDependencies,
  onSave,
  onCancel,
}: {
  scope: ProjectScope;
  taskId: string;
  currentDependencies: string[];
  onSave: (dependencyIds: string[]) => void;
  onCancel: () => void;
}) {
  const [selected, setSelected] = useState<string[]>(currentDependencies);
  const hasChanges =
    selected.length !== currentDependencies.length || !selected.every((id) => currentDependencies.includes(id));

  return (
    <TaskPickerShell
      scope={scope}
      taskId={taskId}
      actions={
        <>
          <button type="button" onClick={() => { onSave(selected); }} disabled={!hasChanges} className="p-1.5 rounded-[var(--radius-sm)] text-[var(--color-warn)] hover:bg-[var(--color-warn-wash)] transition-colors disabled:opacity-50 cursor-pointer disabled:cursor-not-allowed" title="Save changes" aria-label="Save">
            <Icon d="M5 13l4 4L19 7" />
          </button>
          <CancelButton onClick={onCancel} />
        </>
      }
      renderList={(tasks) =>
        tasks.map((task) => (
          <label key={task.id} className="flex items-start gap-2 rounded-[var(--radius-sm)] px-3 py-2 cursor-pointer hover:bg-[var(--color-accent-wash)] transition-colors">
            <input
              type="checkbox"
              checked={selected.includes(task.id)}
              onChange={() => {
                setSelected((prev) => (prev.includes(task.id) ? prev.filter((id) => id !== task.id) : [...prev, task.id]));
              }}
              className="mt-0.5 rounded-[var(--radius-xs)] border-[var(--color-line)] cursor-pointer"
            />
            <div className="flex-1 min-w-0">
              <ScanIdentifier id={task.id} kind="task" className="text-meta" testId="dependency-picker-task-id" />
              <div className="truncate text-content text-[var(--color-fg)]">{task.title}</div>
            </div>
          </label>
        ))
      }
    />
  );
}

export function TaskRelations({
  scope,
  taskId,
  parentId,
  childrenIds,
  dependsOnIds,
  dependentIds,
  onTaskSelect,
  onRelationshipChange,
}: TaskRelationsProps) {
  const [editing, setEditing] = useState<"parent" | "deps" | null>(null);
  const [isSaving, setIsSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const runMutation = useCallback(
    async (
      op: () => Promise<{ status: "ok"; data: unknown } | { status: "error"; error: { message: string } }>,
      fallbackError: string,
    ) => {
      setIsSaving(true);
      setError(null);
      try {
        const result = await op();
        if (result.status === "error") { setError(result.error.message); return; }
        setEditing(null);
        onRelationshipChange?.();
      } catch (err) {
        setError(err instanceof Error ? err.message : fallbackError);
      } finally {
        setIsSaving(false);
      }
    },
    [onRelationshipChange],
  );

  useEffect(() => {
    if (!editing) return;
    const onKeyDown = (e: KeyboardEvent) => { if (e.key === "Escape") setEditing(null); };
    document.addEventListener("keydown", onKeyDown);
    return () => { document.removeEventListener("keydown", onKeyDown); };
  }, [editing]);

  if (!taskId) {
    return <div className="p-4 text-secondary text-[var(--color-fg-mute)]">No task selected</div>;
  }

  return (
    <div className="space-y-4 p-4">
      {error && (
        <div className="rounded-[var(--radius-sm)] bg-[var(--color-err-wash)] p-3 text-secondary text-[var(--color-err)]">
          <div className="font-medium">Error:</div>
          <div>{error}</div>
        </div>
      )}

      <div className="border-b border-[var(--color-line)] pb-3">
        <div className="mb-2 flex items-center gap-2">
          <Icon d="M5 10l7-7m0 0l7 7m-7-7v18" className="h-4 w-4 text-[var(--color-fg-mute)]" />
          <span className="text-content font-medium text-[var(--color-fg)]">Parent</span>
        </div>
        {editing === "parent" ? (
          <TaskPickerShell
            scope={scope}
            taskId={taskId}
            actions={
              <>
                <CancelButton onClick={() => { setEditing(null); }} />
                {parentId && (
                  <button
                    type="button"
                    onClick={() => { void runMutation(() => commands.removeParent(scope, taskId), "Failed to remove parent"); }}
                    className={`${ICON_BTN} hover:bg-[var(--color-err-wash)] hover:text-[var(--color-err)]`}
                    title="Remove parent"
                    aria-label="Remove parent"
                  >
                    <Icon d="M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16" strokeWidth={1.5} />
                  </button>
                )}
              </>
            }
            renderList={(tasks) =>
              tasks.map((task) => (
                <button
                  key={task.id}
                  type="button"
                  onClick={() => { void runMutation(() => commands.setParent(scope, taskId, task.id), "Failed to update parent"); }}
                  className="block w-full rounded-[var(--radius-sm)] px-3 py-2 text-left text-content text-[var(--color-fg)] hover:bg-[var(--color-accent-wash)] hover:text-[var(--color-accent)] transition-colors cursor-pointer"
                >
                  <ScanIdentifier id={task.id} kind="task" className="text-meta" testId="parent-picker-task-id" />
                  <div className="truncate">{task.title}</div>
                </button>
              ))
            }
          />
        ) : (
          <div onClick={() => { if (!isSaving) setEditing("parent"); }} className={EDITABLE_ROW} title="Click to edit">
            {parentId ? <TaskLink taskId={parentId} onClick={onTaskSelect} /> : <p className="text-content text-[var(--color-fg-mute)] italic">No parent (root task)</p>}
          </div>
        )}
      </div>

      <RelationSection title="Children" icon={<Icon d="M19 14l-7 7m0 0l-7-7m7 7V3" />} taskIds={childrenIds} emptyMessage="No child tasks" onTaskSelect={onTaskSelect} />

      <div className="border-b border-[var(--color-line)] pb-3 last:border-b-0 last:pb-0">
        <div className="mb-2 flex items-center gap-2">
          <Icon d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" className="h-4 w-4 text-[var(--color-warn)]" />
          <span className="text-content font-medium text-[var(--color-fg)]">Blocked By</span>
          <Badge count={dependsOnIds.length} intent="neutral" bordered />
        </div>
        {editing === "deps" ? (
          <DependencyPicker
            scope={scope}
            taskId={taskId}
            currentDependencies={dependsOnIds}
            onSave={(ids) => { void runMutation(() => commands.syncDependencies(scope, taskId, ids), "Failed to update dependencies"); }}
            onCancel={() => { setEditing(null); }}
          />
        ) : (
          <div onClick={() => { if (!isSaving) setEditing("deps"); }} className={EDITABLE_ROW} title="Click to edit">
            {dependsOnIds.length > 0 ? (
              <div className="flex flex-wrap gap-2">
                {dependsOnIds.map((id) => <TaskLink key={id} taskId={id} onClick={onTaskSelect} />)}
              </div>
            ) : (
              <p className="text-content text-[var(--color-fg-mute)] italic">No blockers</p>
            )}
          </div>
        )}
      </div>

      <RelationSection title="Blocks" icon={<Icon d="M13 7h8m0 0v8m0-8l-8 8-4-4-6 6" className="h-4 w-4 text-[var(--color-info)]" />} taskIds={dependentIds} emptyMessage="No dependent tasks" onTaskSelect={onTaskSelect} />
    </div>
  );
}
