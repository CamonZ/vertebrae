import { useState } from "react";
import type { PlacementResult, Task, TaskPlacement } from "../../bindings";
import { daemonActionErrorMessage, daemonErrorKind, isAmbiguousDaemonError } from "../../daemons/errors";
import type { DaemonReadResult } from "../../daemons/useDaemonQuery";
import { usePlaceTasks, useTaskPlacements } from "../../hooks/useTaskPlacements";
import { errorMessage } from "../../query";
import { Button } from "../atoms/Button";
import { Modal } from "../molecules/Modal";
import { NO_CHANGES, changeFrom } from "./placement";
import { PlacementChangeForm } from "./PlacementChangeForm";
import { ERROR, countTasks } from "./placementStyles";
import { PlacementTaskTable } from "./PlacementTaskTable";
import { TaskSearchPicker } from "./TaskSearchPicker";

function saveErrorMessage(error: Error): string {
  const kind = daemonErrorKind(error);
  if (isAmbiguousDaemonError(kind)) {
    return "Sacrum did not confirm these changes. Check the list before trying again.";
  }
  return `Not saved. ${daemonActionErrorMessage(kind, errorMessage(error))}`;
}

function summarize(results: readonly PlacementResult[], selectedCount: number): string {
  if (results.length === 0) return selectedCount === 0 ? "Select the tasks to change." : "";

  const saved = results.filter(({ outcome }) => outcome.kind === "saved").length;
  const summary = `Saved ${String(saved)} of ${String(results.length)}.`;
  return saved === results.length ? summary : `${summary} The others are still selected.`;
}

function ReadError({ read }: { read: DaemonReadResult<TaskPlacement[]> }) {
  if (!read.error) return null;

  return (
    <p role="alert" className={ERROR}>
      {read.error} {read.data && "Showing the last known state. "}
      <Button size="sm" variant="ghost" onClick={read.refetch}>Retry</Button>
    </p>
  );
}

function AddTask({
  candidates,
  disabled,
  onAdd,
}: {
  candidates: readonly Task[];
  disabled: boolean;
  onAdd: (task: Task) => void;
}) {
  const [searching, setSearching] = useState(false);
  const [justAdded, setJustAdded] = useState(false);

  const close = (added: boolean) => {
    setJustAdded(added);
    setSearching(false);
  };

  if (searching) {
    return (
      <TaskSearchPicker
        label="Search for a task to add"
        candidates={candidates}
        onCancel={() => { close(false); }}
        onPick={(task) => {
          onAdd(task);
          close(true);
        }}
      />
    );
  }

  return (
    <Button size="sm" variant="ghost" autoFocus={justAdded} disabled={disabled} onClick={() => { setSearching(true); }}>
      Add a task…
    </Button>
  );
}

interface AssignLocationsDialogProps {
  task: Task;
  /** Offered along with the task itself. */
  subtasks: readonly Task[];
  allTasks: readonly Task[];
  connectionId: string;
  onClose: () => void;
}

export function AssignLocationsDialog({ task, subtasks, allTasks, connectionId, onClose }: AssignLocationsDialogProps) {
  const [added, setAdded] = useState<readonly Task[]>([]);
  const [chosenIds, setChosenIds] = useState<ReadonlySet<string>>(() => new Set([task.id]));
  const [draft, setDraft] = useState(NO_CHANGES);
  const save = usePlaceTasks(connectionId);

  const tasks = [...new Map([task, ...subtasks, ...added].map((each) => [each.id, each])).values()];
  const read = useTaskPlacements(tasks.map(({ id }) => id));
  const placements = read.data ?? [];
  const results = save.data ?? [];

  // A task that starts running while the dialog is open can no longer change.
  const selectable = placements.filter((placement) => !placement.has_active_run);
  const selected = selectable.filter(({ task_id }) => chosenIds.has(task_id));
  const selectedIds = new Set(selected.map(({ task_id }) => task_id));
  const change = changeFrom(draft, selected);

  const submit = () => {
    if (!change) return;

    save.mutate(
      { taskIds: [...selectedIds], change },
      {
        onSuccess: (answers) => {
          const unsaved = answers.filter(({ outcome }) => outcome.kind !== "saved");
          setChosenIds(new Set(unsaved.map(({ task_id }) => task_id)));
          if (unsaved.length === 0) setDraft(NO_CHANGES);
        },
      }
    );
  };

  return (
    <Modal open onClose={onClose} title="Assign locations" variant="sheet" preventClose={save.isPending} className="max-w-[calc(100vw-2rem)]">
      <div className="space-y-4" data-testid="assign-locations">
        <ReadError read={read} />

        <section className="space-y-2">
          <PlacementTaskTable
            tasks={tasks}
            placements={placements}
            results={results}
            selectedIds={selectedIds}
            selectableIds={selectable.map(({ task_id }) => task_id)}
            disabled={save.isPending}
            onSelect={setChosenIds}
          />
          <AddTask
            candidates={allTasks.filter(({ id }) => !tasks.some((listed) => listed.id === id))}
            disabled={save.isPending}
            onAdd={(picked) => {
              setAdded((current) => [...current, picked]);
              setChosenIds(new Set(chosenIds).add(picked.id));
            }}
          />
        </section>

        <PlacementChangeForm
          draft={draft}
          selected={selected}
          locations={placements[0]?.candidates ?? []}
          disabled={save.isPending || selected.length === 0}
          onChange={setDraft}
        />

        {save.error && <p role="alert" className={ERROR}>{saveErrorMessage(save.error)}</p>}

        <div className="sticky -bottom-4 z-10 -mx-5 -mb-4 flex items-center justify-between gap-3 border-t border-[var(--color-line)] bg-[var(--color-bg-2)] px-5 py-3">
          <p role="status" className="min-w-0 text-secondary text-[var(--color-fg-soft)]">
            {read.data && summarize(results, selected.length)}
          </p>
          <Button variant="primary" loading={save.isPending} disabled={!change} onClick={submit}>
            {selected.length === 0 ? "Save" : `Save ${countTasks(selected.length)}`}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
