import type { Task } from "../bindings";

function indexChildren(tasks: readonly Task[], rootTaskId: string) {
  const childrenByParent = new Map<string, Task[]>();
  let hasRoot = false;
  for (const task of tasks) {
    if (task.id === rootTaskId) hasRoot = true;
    if (!task.parent_id) continue;
    const siblings = childrenByParent.get(task.parent_id);
    if (siblings) siblings.push(task);
    else childrenByParent.set(task.parent_id, [task]);
  }
  return { hasRoot, childrenByParent };
}

export function getDescendantTaskIds(rootTaskId: string, tasks: readonly Task[]): string[] {
  const { hasRoot, childrenByParent } = indexChildren(tasks, rootTaskId);
  if (!hasRoot) return [];

  const visited = new Set<string>();
  const result: string[] = [];
  const stack: string[] = [rootTaskId];
  while (stack.length > 0) {
    const id = stack.pop();
    if (!id || visited.has(id)) continue;
    visited.add(id);
    result.push(id);
    for (const child of childrenByParent.get(id) ?? []) {
      if (!visited.has(child.id)) stack.push(child.id);
    }
  }
  return result;
}
