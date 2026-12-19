import type { Task } from "../bindings";
import type { TaskTreeNode } from "../types/ui";

export function buildTreeFromTasks(tasks: Task[], cache?: WeakMap<Task, TaskTreeNode>): TaskTreeNode[] {
  const taskMap = new Map(tasks.map((t) => [t.id, t]));
  const childrenMap = new Map<string, Task[]>();
  for (const task of tasks) {
    if (task.parent_id && taskMap.has(task.parent_id)) {
      const siblings = childrenMap.get(task.parent_id);
      if (siblings) siblings.push(task);
      else childrenMap.set(task.parent_id, [task]);
    }
  }

  const buildNode = (task: Task): TaskTreeNode => {
    const hasBlockers = task.run_controls?.disabled_reason_code === "blocked";
    const children = (childrenMap.get(task.id) ?? []).map(buildNode);
    const previous = cache?.get(task);
    if (
      previous &&
      previous.children.length === children.length &&
      previous.children.every((child, index) => child === children[index])
    ) {
      return previous;
    }
    const node: TaskTreeNode = { task, has_blockers: hasBlockers, blocker_count: hasBlockers ? 1 : 0, children };
    cache?.set(task, node);
    return node;
  };

  return tasks.filter((t) => t.parent_id == null || !taskMap.has(t.parent_id)).map(buildNode);
}

export const collectExpandableIds = (nodes: TaskTreeNode[]): string[] =>
  nodes.flatMap((n) => (n.children.length > 0 ? [n.task.id, ...collectExpandableIds(n.children)] : []));
