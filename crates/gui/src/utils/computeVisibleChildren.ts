import type { TaskTreeNode } from "../types/ui";

export const COLLAPSE_THRESHOLD = 3;

export const isFullyComplete = (node: TaskTreeNode): boolean =>
  Boolean(node.task.completed_at) && node.children.every(isFullyComplete);

export interface NodeChild {
  kind: "node";
  node: TaskTreeNode;
}

export interface SummaryChild {
  kind: "summary";
  parentId: string;
  count: number;
}

export type VisibleChild = NodeChild | SummaryChild;

export interface VisibleChildrenOptions {
  hideCompleted: boolean;
  filtering: boolean;
  summaryExpanded: ReadonlySet<string>;
}

export const ROOT_SUMMARY_KEY = "__root__";

function collapseSiblings(
  siblings: TaskTreeNode[],
  summaryKey: string,
  { hideCompleted, filtering, summaryExpanded }: VisibleChildrenOptions
): VisibleChild[] {
  if (filtering) return siblings.map((node) => ({ kind: "node", node }));
  const completed = siblings.filter(isFullyComplete);
  const collapse = !hideCompleted && completed.length >= COLLAPSE_THRESHOLD;
  const omitDone = hideCompleted || collapse;
  const out: VisibleChild[] = siblings
    .filter((child) => !(omitDone && isFullyComplete(child)))
    .map((node) => ({ kind: "node", node }));
  if (!collapse) return out;
  out.push({ kind: "summary", parentId: summaryKey, count: completed.length });
  if (summaryExpanded.has(summaryKey)) {
    out.push(...completed.map((node): NodeChild => ({ kind: "node", node })));
  }
  return out;
}

export const computeVisibleChildren = (node: TaskTreeNode, options: VisibleChildrenOptions): VisibleChild[] =>
  collapseSiblings(node.children, node.task.id, options);

export const computeVisibleRoots = (roots: TaskTreeNode[], options: VisibleChildrenOptions): VisibleChild[] =>
  collapseSiblings(roots, ROOT_SUMMARY_KEY, options);
