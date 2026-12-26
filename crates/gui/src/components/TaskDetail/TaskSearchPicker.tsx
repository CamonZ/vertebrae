import { useId, useState, type KeyboardEvent } from "react";
import type { Task } from "../../bindings";
import { wrapIndex } from "../CommandPalette/paletteModel";
import { IdentityBadge } from "../shared/EntityId";
import { searchTasks } from "./taskSearch";

interface TaskSearchPickerProps {
  label: string;
  candidates: readonly Task[];
  onPick: (task: Task) => void;
  onCancel: () => void;
}

export function TaskSearchPicker({ label, candidates, onPick, onCancel }: TaskSearchPickerProps) {
  const listId = useId();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const results = searchTasks(candidates, query);
  const activeTask = results.at(Math.min(active, results.length - 1));

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing) return;

    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      setActive((index) => wrapIndex(index, event.key === "ArrowDown" ? 1 : -1, results.length));
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (activeTask) onPick(activeTask);
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onCancel();
    }
  };

  return (
    <div className="space-y-1" data-testid="task-search-picker" data-owns-escape="">
      <input
        type="text"
        role="combobox"
        aria-label={label}
        aria-expanded
        aria-controls={listId}
        aria-activedescendant={activeTask ? `${listId}-${activeTask.id}` : undefined}
        autoFocus
        value={query}
        placeholder="Search by title or ID"
        onChange={(event) => {
          setQuery(event.target.value);
          setActive(0);
        }}
        onKeyDown={onKeyDown}
        onBlur={onCancel}
        className="w-full rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] px-2 py-1.5 text-content text-[var(--color-fg)] placeholder-[var(--color-fg-faint)]"
      />

      <ul id={listId} role="listbox" aria-label={label} className="max-h-60 overflow-y-auto">
        {results.length === 0 && (
          <li role="presentation" className="px-2 py-1.5 text-secondary text-[var(--color-fg-mute)]">
            No matching tasks
          </li>
        )}

        {results.map((task) => (
          <li
            key={task.id}
            id={`${listId}-${task.id}`}
            role="option"
            aria-selected={task === activeTask}
            data-focused={task === activeTask || undefined}
            onPointerDown={(event) => { event.preventDefault(); }}
            onPointerMove={() => { setActive(results.indexOf(task)); }}
            onClick={() => { onPick(task); }}
            className="flex cursor-pointer items-center gap-2 rounded-[var(--radius-md)] px-2 py-1.5 data-[focused]:bg-[var(--color-bg-2)]"
          >
            <IdentityBadge id={task.id} taskKey={task.key} kind="task" level={task.level} copyable={false} />
            <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg-soft)]">{task.title}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
