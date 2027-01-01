import type { StepExecution } from "../../../bindings";
import type { Thread } from "../../thread/types";
import type { VisitName } from "./visitNames";

/** Depth-first search of a run's thread tree, including spawned subagents. */
export function findThread(
  threads: readonly Thread[],
  id: string
): Thread | null {
  for (const thread of threads) {
    if (thread.id === id) return thread;
    for (const turn of thread.turns ?? []) {
      for (const message of turn.messages ?? []) {
        if (message.type !== "spawn") continue;
        const found = findThread([message.thread], id);
        if (found) return found;
      }
    }
  }
  return null;
}

/** Total message count across a thread tree (tail-follow trigger). */
export function countThreadMessages(threads: readonly Thread[]): number {
  let count = 0;
  const walk = (thread: Thread): void => {
    for (const turn of thread.turns ?? []) {
      for (const message of turn.messages ?? []) {
        count += 1;
        if (message.type === "spawn") walk(message.thread);
      }
    }
  };
  threads.forEach(walk);
  return count;
}

/**
 * Tells visits to the same step apart. Loaded logs can begin mid-run, so a
 * visit is only numbered once `names` holds all of them.
 */
export function markRepeatedSteps(
  threads: Thread[],
  executions: readonly StepExecution[],
  names: ReadonlyMap<string, VisitName> | null
): Thread[] {
  const byId = new Map(executions.map((execution) => [execution.id, execution]));
  const seen = new Map<string, StepExecution>();

  const loadedRepeat = (execution: StepExecution) => {
    const step = execution.step_id ?? execution.step_name;
    const earlier = seen.get(step);
    seen.set(step, execution);
    if (!earlier) return null;
    return earlier.status === "failed" ? "Retry" : "Repeat";
  };

  return threads.map((thread) => {
    const execution = byId.get(thread.id);
    if (!execution || !thread.step) return thread;

    const inWindow = loadedRepeat(execution);
    const name = names?.get(thread.id);
    const repeat = name ? name.repeat : inWindow;
    if (!repeat) return thread;
    return { ...thread, step: { ...thread.step, to: `${thread.step.to} · ${repeat}` } };
  });
}

/** What the loaded logs hold of one step visit. */
export type VisitTranscript =
  | { status: "loading" }
  /** It wrote no logs. */
  | { status: "missing" }
  | { status: "shown"; thread: Thread };

/**
 * Logs load from the newest back, so only the oldest thread can lack its
 * start, and a visit that later visits surround without one has no logs.
 */
export function visitTranscript(
  visitId: string,
  visitIds: readonly string[],
  threads: readonly Thread[],
  hasOlder: boolean
): VisitTranscript {
  const thread = threads.find(({ id }) => id === visitId);
  if (thread)
    return thread === threads[0] && hasOlder
      ? { status: "loading" }
      : { status: "shown", thread };

  const loaded = new Set(threads.map(({ id }) => id));
  const order = visitIds.indexOf(visitId);
  const isPassed = visitIds.slice(0, Math.max(0, order)).some((id) => loaded.has(id));
  return isPassed || !hasOlder ? { status: "missing" } : { status: "loading" };
}

/** How often each tool ran in a thread and its subagents, in order of first use. */
export function toolCounts(thread: Thread): Map<string, number> {
  const counts = new Map<string, number>();
  const walk = ({ turns }: Thread) => {
    for (const message of turns.flatMap(({ messages }) => messages)) {
      if (message.type === "spawn") walk(message.thread);
      if (message.type !== "tool") continue;

      const name = message.activityInput?.name ?? message.name ?? "Shell";
      counts.set(name, (counts.get(name) ?? 0) + 1);
    }
  };
  walk(thread);
  return counts;
}
