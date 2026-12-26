import type { Task } from "../../bindings";
import { textMatchesQuery } from "../CommandPalette/paletteModel";

export const MAX_TASK_SEARCH_RESULTS = 8;

export function searchTasks(candidates: readonly Task[], query: string): Task[] {
  return candidates
    .filter((task) => textMatchesQuery(`${task.title} ${task.key ?? ""} ${task.id} ${task.level}`, query))
    .slice(0, MAX_TASK_SEARCH_RESULTS);
}
