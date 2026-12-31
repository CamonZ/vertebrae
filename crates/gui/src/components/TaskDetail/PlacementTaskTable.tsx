import type { PlacementOutcome, PlacementResult, Task, TaskPlacement } from "../../bindings";
import { IdentityBadge } from "../shared/EntityId";
import { eligibilityOf, explainOutcome, requestedLabel, resolvedLabel } from "./placement";
import { ERROR, NOTE, SUCCESS, WARNING } from "./placementStyles";

const HEADING = "px-2 pb-1 text-left font-medium text-[var(--color-fg-mute)]";

function PlacementNotes({ placement }: { placement: TaskPlacement }) {
  const { state, text } = eligibilityOf(placement);

  return (
    <>
      {placement.requirements.length > 0 && (
        <span className={`block ${NOTE}`}>Requires {placement.requirements.join(", ")}</span>
      )}
      <span className={`block ${state === "blocked" ? WARNING : NOTE}`}>{text}</span>
    </>
  );
}

function PlacementCells({ placement }: { placement: TaskPlacement | undefined }) {
  const requested = placement ? requestedLabel(placement) : "…";
  const resolved = placement ? resolvedLabel(placement) : "…";

  return (
    <>
      <td className="px-2 py-2 text-content">{requested}</td>
      <td className="py-2 pl-2 text-content">
        {resolved ?? <span className="text-[var(--color-fg-mute)]">Not yet</span>}
      </td>
    </>
  );
}

interface TaskRowProps {
  task: Task;
  placement: TaskPlacement | undefined;
  outcome: PlacementOutcome | undefined;
  selected: boolean;
  onToggle: () => void;
}

function TaskRow({ task, placement, outcome, selected, onToggle }: TaskRowProps) {
  return (
    <tr className="border-t border-[var(--color-line)] align-top" data-testid={`placement-row-${task.id}`}>
      <td className="py-2 pr-2">
        <label className="flex cursor-pointer items-start gap-2">
          <input
            type="checkbox"
            className="mt-1 disabled:opacity-40"
            aria-label={task.key ?? task.title}
            checked={selected}
            disabled={!placement || placement.has_active_run}
            onChange={onToggle}
          />
          <span className="min-w-0 space-y-0.5">
            <span className="flex items-start gap-2">
              <span className="shrink-0 whitespace-nowrap">
                <IdentityBadge id={task.id} taskKey={task.key} kind="task" level={task.level} copyable={false} />
              </span>
              <span className="line-clamp-2 text-content text-[var(--color-fg)]">{task.title}</span>
            </span>
            {placement && <PlacementNotes placement={placement} />}
            {outcome && (
              <span className={`block ${outcome.kind === "saved" ? SUCCESS : ERROR}`}>{explainOutcome(outcome)}</span>
            )}
          </span>
        </label>
      </td>
      <PlacementCells placement={placement} />
    </tr>
  );
}

interface PlacementTaskTableProps {
  tasks: readonly Task[];
  placements: readonly TaskPlacement[];
  results: readonly PlacementResult[];
  /** The tasks that a change would apply to. */
  selectedIds: ReadonlySet<string>;
  selectableIds: readonly string[];
  disabled: boolean;
  onSelect: (ids: ReadonlySet<string>) => void;
}

export function PlacementTaskTable({
  tasks,
  placements,
  results,
  selectedIds,
  selectableIds,
  disabled,
  onSelect,
}: PlacementTaskTableProps) {
  const allSelected = selectableIds.length > 0 && selectableIds.every((id) => selectedIds.has(id));

  const toggle = (id: string) => {
    if (disabled) return;
    const next = new Set(selectedIds);
    if (!next.delete(id)) next.add(id);
    onSelect(next);
  };

  return (
    <div className="max-h-56 overflow-y-auto pr-3">
      <table className="w-full table-fixed text-secondary">
        <thead className="sticky top-0 z-10 bg-[var(--color-bg-2)]">
          <tr>
            <th scope="col" className={`${HEADING} pl-0`}>
              <label className="flex cursor-pointer items-center gap-2">
                <input
                  type="checkbox"
                  aria-label="Select all tasks"
                  checked={allSelected}
                  disabled={disabled || selectableIds.length === 0}
                  onChange={() => { onSelect(new Set(allSelected ? [] : selectableIds)); }}
                />
                Task
              </label>
            </th>
            <th scope="col" className={`${HEADING} w-32`}>Requested</th>
            <th scope="col" className={`${HEADING} w-32 pr-0`}>Assigned</th>
          </tr>
        </thead>
        <tbody>
          {tasks.map((task) => (
            <TaskRow
              key={task.id}
              task={task}
              placement={placements.find(({ task_id }) => task_id === task.id)}
              outcome={results.find(({ task_id }) => task_id === task.id)?.outcome}
              selected={selectedIds.has(task.id)}
              onToggle={() => { toggle(task.id); }}
            />
          ))}
        </tbody>
      </table>
    </div>
  );
}
