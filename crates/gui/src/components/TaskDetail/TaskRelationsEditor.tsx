import { useState } from "react";
import { commands, type CommandError, type ProjectScope, type Result, type Task } from "../../bindings";
import { errorMessage, queryClient, queryKeys, unwrapCommand } from "../../query";
import { IdentityBadge } from "../shared/EntityId";
import { FieldLabel } from "./FieldLabel";
import { TaskSearchPicker } from "./TaskSearchPicker";

export type RelationKind = "blockedBy" | "blocking";

interface RelationSpec {
  kind: RelationKind;
  label: string;
  noun: string;
  ids: readonly string[];
}

interface TaskRelationsEditorProps {
  task: Task;
  scope: ProjectScope;
  allTasks: readonly Task[];
  dependentIds: readonly string[];
  picking: RelationKind | null;
  onPickingChange: (kind: RelationKind | null) => void;
  onTaskSelect?: ((taskId: string) => void) | undefined;
  onChanged: () => void;
}

function relationSpecs(task: Task, dependentIds: readonly string[]): RelationSpec[] {
  return [
    { kind: "blockedBy", label: "Blocked by", noun: "blocker", ids: task.dependency_ids ?? [] },
    { kind: "blocking", label: "Blocking", noun: "blocked task", ids: dependentIds },
  ];
}

function link(scope: ProjectScope, task: Task, kind: RelationKind, otherId: string) {
  if (kind === "blockedBy") return commands.addDependency(scope, task.id, otherId);
  return commands.addDependency(scope, otherId, task.id);
}

function unlink(scope: ProjectScope, task: Task, kind: RelationKind, otherId: string) {
  if (kind === "blockedBy") return commands.removeDependency(scope, task.id, otherId);
  return commands.removeDependency(scope, otherId, task.id);
}

function RelatedTask({
  id,
  related,
  noun,
  onOpen,
  onRemove,
}: {
  id: string;
  related: Task | undefined;
  noun: string;
  onOpen?: ((taskId: string) => void) | undefined;
  onRemove: () => void;
}) {
  return (
    <li className="group flex items-center gap-2">
      <button
        type="button"
        onClick={() => onOpen?.(id)}
        className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-[var(--radius-md)] px-2 py-1 text-left hover:bg-[var(--color-bg-2)]"
        data-testid={`relation-task-${id}`}
      >
        <IdentityBadge id={id} taskKey={related?.key} kind="task" level={related?.level ?? null} copyable={false} />
        <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg-soft)]">{related?.title ?? "Unknown task"}</span>
      </button>
      <button
        type="button"
        aria-label={`Remove ${noun}: ${related?.title ?? id}`}
        title={`Remove ${noun}`}
        onClick={onRemove}
        className="inline-flex h-6 w-6 flex-shrink-0 cursor-pointer items-center justify-center rounded-[var(--radius-md)] text-[var(--color-fg-mute)] opacity-0 transition-opacity hover:bg-[var(--color-bg-2)] hover:text-[var(--color-fg)] focus-visible:opacity-100 group-focus-within:opacity-100 group-hover:opacity-100"
      >
        ×
      </button>
    </li>
  );
}

export function TaskRelationsEditor({ task, scope, allTasks, dependentIds, picking, onPickingChange, onTaskSelect, onChanged }: TaskRelationsEditorProps) {
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const byId = new Map<string, Task>();
  for (const candidate of task.blockers ?? []) byId.set(candidate.id, candidate);
  for (const candidate of task.dependents ?? []) byId.set(candidate.id, candidate);
  for (const candidate of allTasks) byId.set(candidate.id, candidate);
  const specs = relationSpecs(task, dependentIds).filter((spec) => spec.ids.length > 0 || spec.kind === picking);

  const run = async (work: Promise<Result<null, CommandError>>) => {
    setPending(true);
    setError(null);

    try {
      await unwrapCommand(work);
      onPickingChange(null);
      onChanged();
      void queryClient.invalidateQueries({ queryKey: queryKeys.tasks.lists(scope) });
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setPending(false);
    }
  };

  if (specs.length === 0 && !error) return null;

  return (
    <div className="space-y-5" data-testid="task-relations">
      {specs.map((spec) => {
        const excluded = new Set([task.id, ...spec.ids]);
        const candidates = allTasks.filter((candidate) => !excluded.has(candidate.id));

        return (
          <section key={spec.kind} className="space-y-1" data-testid={`relation-${spec.kind}`}>
            <FieldLabel>{spec.label}</FieldLabel>

            {spec.ids.length > 0 && (
              <ul className="-mx-2 space-y-0.5">
                {spec.ids.map((id) => (
                  <RelatedTask
                    key={id}
                    id={id}
                    related={byId.get(id)}
                    noun={spec.noun}
                    onOpen={onTaskSelect}
                    onRemove={() => { void run(unlink(scope, task, spec.kind, id)); }}
                  />
                ))}
              </ul>
            )}

            {picking === spec.kind && (
              <TaskSearchPicker
                label={`Add ${spec.noun}`}
                candidates={candidates}
                onCancel={() => { onPickingChange(null); }}
                onPick={(picked) => { if (!pending) void run(link(scope, task, spec.kind, picked.id)); }}
              />
            )}
          </section>
        );
      })}

      {error && (
        <p role="alert" className="text-secondary text-[var(--color-err)]">
          {error}
        </p>
      )}
    </div>
  );
}
