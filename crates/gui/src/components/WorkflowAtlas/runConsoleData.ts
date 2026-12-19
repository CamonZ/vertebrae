import type { PipelineSummary, Task, TaskRun } from "../../bindings";
import { kindFor } from "./adapter/buildAtlasModel";
import type { Kind } from "./layout/types";

export interface RunConsoleRow {
  task: Task;
  startedAt: string | null;
}

export interface RunConsoleSplit {
  running: RunConsoleRow[];
  ready: RunConsoleRow[];
}

export interface PipelineSegment {
  kind: Kind;
  state: "done" | "running" | "current" | "queued";
}

export function splitRunConsole(
  tasks: Task[],
  activeByTaskId: ReadonlyMap<string, TaskRun>,
): RunConsoleSplit {
  const running: RunConsoleRow[] = [];
  const ready: RunConsoleRow[] = [];
  for (const task of tasks) {
    const activeRun = activeByTaskId.get(task.id);
    if (activeRun) {
      running.push({ task, startedAt: activeRun.started_at ?? activeRun.inserted_at ?? null });
    } else if (task.workflow_id) {
      ready.push({ task, startedAt: null });
    }
  }
  return { running, ready };
}

export function miniPipeline(
  task: Task,
  summary: PipelineSummary | null,
  isRunning = false,
): PipelineSegment[] {
  if (!summary || !task.workflow_id) return [];
  const wf = summary.workflows.find((w) => w.id === task.workflow_id);
  if (!wf || wf.workflow_steps.length === 0) return [];
  const ordered = wf.workflow_steps.slice().sort((a, b) => a.step_order - b.step_order);
  const currentIdx = task.current_step_id ? ordered.findIndex((s) => s.id === task.current_step_id) : -1;
  return ordered.map((step, i) => ({
    kind: kindFor(step),
    state: currentIdx < 0 || i > currentIdx ? "queued" : i < currentIdx ? "done" : isRunning ? "running" : "current",
  }));
}

export function formatElapsed(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const s = total % 60;
  const m = Math.floor(total / 60) % 60;
  const h = Math.floor(total / 3600);
  if (h > 0) return `${String(h)}h ${String(m)}m`;
  if (m > 0) return `${String(m)}m ${String(s)}s`;
  return `${String(s)}s`;
}

export function runtimeSince(startedAt: string | null, now: number): string | null {
  if (!startedAt) return null;
  const start = Date.parse(startedAt);
  return Number.isNaN(start) ? null : formatElapsed(now - start);
}
