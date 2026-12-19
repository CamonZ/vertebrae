import type { Step, Task } from "../bindings";

function resolveStepKey(
  stepId: string | undefined,
  stepIdToName: ReadonlyMap<string, string>,
  namesByLength: readonly string[],
  fallback: string | undefined
): string | undefined {
  if (stepId) {
    const direct = stepIdToName.get(stepId);
    if (direct) return direct;
    const suffix = namesByLength.find((name) => stepId.endsWith(`_${name}`) || stepId === name);
    if (suffix) return suffix;
  }
  return fallback;
}

export function groupTasksByStep(tasks: Task[], steps: Step[]): Map<string, Task[]> {
  const sorted = [...steps].sort((a, b) => a.order - b.order);
  const groups = new Map<string, Task[]>();
  const stepIdToName = new Map<string, string>();
  for (const step of sorted) {
    const name = step.name.toLowerCase();
    groups.set(name, []);
    if (step.id) stepIdToName.set(step.id.toLowerCase(), name);
  }
  const namesByLength = sorted.map((s) => s.name.toLowerCase()).sort((a, b) => b.length - a.length);
  const firstStep = sorted.at(0)?.name.toLowerCase();
  for (const item of tasks) {
    const key = resolveStepKey(item.current_step_id?.toLowerCase(), stepIdToName, namesByLength, firstStep);
    if (key) groups.get(key)?.push(item);
  }
  return groups;
}
