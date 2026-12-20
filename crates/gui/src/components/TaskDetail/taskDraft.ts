import type { Level, Priority, Task, UpdateTaskOptions } from "../../bindings";

export interface TaskDraft {
  title: string;
  description: string;
  level: Level;
  parentId: string | null;
  priority: Priority | null;
  tags: string[];
}

export type DraftEscape = "close" | "confirm";

const DEFAULT_DRAFT_LEVEL: Level = "ticket";

export function newDraft(parentId: string | null): TaskDraft {
  return { title: "", description: "", level: DEFAULT_DRAFT_LEVEL, parentId, priority: null, tags: [] };
}

export function isDraftTouched(draft: TaskDraft, initial: TaskDraft): boolean {
  const typed = draft.title.trim() !== "" || draft.description.trim() !== "";
  const chosen = draft.level !== initial.level || draft.parentId !== initial.parentId || draft.priority !== initial.priority;

  return typed || chosen || draft.tags.length > 0;
}

export function draftEscape(touched: boolean, confirming: boolean): DraftEscape {
  return touched && !confirming ? "confirm" : "close";
}

export function canCreateDraft(draft: TaskDraft): boolean {
  return draft.title.trim() !== "";
}

export function draftFollowUp(draft: TaskDraft): UpdateTaskOptions | null {
  if (draft.priority === null && draft.tags.length === 0) return null;

  return {
    title: null,
    description: draft.description.trim() || null,
    priority: draft.priority,
    add_tags: draft.tags,
    remove_tags: [],
    level: null,
    archived: null,
    worktree: null,
  };
}

export function enclosingEpicId(taskId: string | null, tasks: readonly Task[]): string | null {
  const byId = new Map(tasks.map((task) => [task.id, task]));
  const seen = new Set<string>();
  let current = taskId ? byId.get(taskId) : undefined;

  while (current && !seen.has(current.id)) {
    if (current.level === "epic") return current.id;
    seen.add(current.id);
    current = current.parent_id ? byId.get(current.parent_id) : undefined;
  }

  return null;
}
