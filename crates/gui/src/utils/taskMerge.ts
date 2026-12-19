import type { Task, TaskFilterOptions, TaskRunControls } from "../bindings";
import type { TaskLocation } from "./taskLocation";

const normalizeText = (value: string | null | undefined): string => value?.trim().toLocaleLowerCase() ?? "";

function matchesTextAndTags(task: Task, filter: TaskFilterOptions): boolean {
  if (filter.tags?.length) {
    const taskTags = new Set(task.tags ?? []);
    if (!filter.tags.some((tag) => taskTags.has(tag))) return false;
  }
  if (filter.search) {
    const search = normalizeText(filter.search);
    if (!normalizeText(task.title).includes(search) && !normalizeText(task.description).includes(search)) {
      return false;
    }
  }
  return true;
}

const matchesStepNames = (filter: TaskFilterOptions, location?: TaskLocation): boolean => {
  if (!filter.step_names?.length || !location || location.status === "unavailable") return true;
  return Boolean(location.stepName && filter.step_names.includes(location.stepName));
};

const matchesLocation = (task: Task, filter: TaskFilterOptions, location?: TaskLocation): boolean =>
  (!filter.workflow_id || task.workflow_id === filter.workflow_id) &&
  (!filter.step_id || task.current_step_id === filter.step_id) &&
  matchesStepNames(filter, location);

const matchesHierarchy = (task: Task, filter: TaskFilterOptions): boolean =>
  (!filter.levels?.length || filter.levels.includes(task.level)) &&
  !(filter.root_only === true && task.parent_id) &&
  (!filter.children_of || task.parent_id === filter.children_of);

export function taskMatchesFilter(task: Task, filter: TaskFilterOptions | null, location?: TaskLocation): boolean {
  if (task.archived) return false;
  if (!filter) return true;
  return matchesHierarchy(task, filter) && matchesTextAndTags(task, filter) && matchesLocation(task, filter, location);
}

export function mergeTask(existing: Task, task: Task): Task {
  const sections = task.sections ?? existing.sections;
  const refs = task.refs ?? existing.refs;
  const dependency_ids = task.dependency_ids ?? existing.dependency_ids;
  const tags = task.tags ?? existing.tags;
  return {
    ...existing,
    ...task,
    ...(sections !== undefined && { sections }),
    ...(refs !== undefined && { refs }),
    ...(dependency_ids !== undefined && { dependency_ids }),
    ...(tags !== undefined && { tags }),
  };
}

export const mergeLatestTask = (existing: Task, incoming: Task): Task =>
  Date.parse(existing.updated_at ?? "") > Date.parse(incoming.updated_at ?? "")
    ? mergeTask(incoming, existing)
    : mergeTask(existing, incoming);

export const taskRunControlsEqual = (
  a: TaskRunControls | null | undefined,
  b: TaskRunControls | null | undefined
): boolean => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
