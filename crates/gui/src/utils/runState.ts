import type { Task, TaskRun, TaskRunControls, TaskRunStatus } from "../bindings";

export interface ActiveTaskRun {
  task: Task;
  taskRun: TaskRun;
}

const ACTIVE_RUN_STATUSES: ReadonlySet<TaskRunStatus> = new Set([
  "queued",
  "executing",
  "waiting",
  "stopping",
]);

const TERMINAL_RUN_STATUSES: ReadonlySet<TaskRunStatus> = new Set([
  "stopped",
  "completed",
  "failed",
]);

const STATUS_LABELS: Record<TaskRunStatus, string> = {
  queued: "Queued",
  executing: "Running",
  waiting: "Waiting",
  stopping: "Stopping",
  stopped: "Stopped",
  completed: "Completed",
  failed: "Failed",
};

export interface RunStateChip {
  label: string;
  status: TaskRunStatus | null;
  isActive: boolean;
  tone: "neutral" | "info" | "warning" | "success" | "error" | "muted";
}

type RunStateTone = RunStateChip["tone"];

const STATUS_TONES: Record<TaskRunStatus, RunStateTone> = {
  queued: "info",
  waiting: "info",
  executing: "success",
  completed: "success",
  failed: "error",
  stopping: "muted",
  stopped: "muted",
};

const CHIP_STYLES_BY_TONE: Record<RunStateTone, Omit<RunChipStyles, "pulse">> = {
  warning: { bg: "bg-warn/10", text: "text-warn", dot: "bg-warn" },
  info: { bg: "bg-sky-400/10", text: "text-sky-300", dot: "bg-sky-400" },
  success: { bg: "bg-ok/10", text: "text-ok", dot: "bg-ok" },
  error: { bg: "bg-err/10", text: "text-err", dot: "bg-err" },
  muted: { bg: "bg-bg-2", text: "text-fg-mute", dot: "bg-fg-mute" },
  neutral: { bg: "bg-bg-2", text: "text-fg-soft", dot: "bg-fg-mute" },
};

export const isActiveRunStatus = (status: TaskRunStatus | null | undefined): boolean =>
  status != null && ACTIVE_RUN_STATUSES.has(status);

export const isRunningRunStatus = (status: TaskRunStatus | null | undefined): status is "executing" =>
  status === "executing";

export const isTaskDone = (
  task: Pick<Task, "completed_at">,
  activeRun: TaskRun | null | undefined
): boolean => Boolean(task.completed_at) || activeRun?.status === "completed";

export function deriveActiveTaskRuns(
  tasks: Task[],
  activeRunsByTaskId: ReadonlyMap<string, TaskRun>,
  options: { includeStopping?: boolean; sortNewestFirst?: boolean } = {}
): ActiveTaskRun[] {
  const { includeStopping = true, sortNewestFirst = false } = options;
  const items: ActiveTaskRun[] = [];
  for (const task of tasks) {
    const taskRun = activeRunsByTaskId.get(task.id);
    if (!taskRun || !isActiveRunStatus(taskRun.status)) continue;
    if (!includeStopping && taskRun.status === "stopping") continue;
    items.push({ task, taskRun });
  }
  if (!sortNewestFirst) return items;
  return items.sort((a, b) =>
    (b.taskRun.started_at ?? b.taskRun.inserted_at ?? "").localeCompare(
      a.taskRun.started_at ?? a.taskRun.inserted_at ?? ""
    )
  );
}

const runStatusMeta = (status: TaskRunStatus) => ({
  label: runStatusLabel(status),
  isActive: isActiveRunStatus(status),
  tone: STATUS_TONES[status],
});

export type HearthRunState = "queued" | "running" | "waiting" | "stopping" | "stopped" | "completed" | "failed";

export interface HearthRunChipState {
  state: HearthRunState;
  status: TaskRunStatus;
  label: string;
  isActive: boolean;
  tone: RunStateTone;
}

export type HearthStateBreakdownVariant = "done" | "running" | "waiting" | "queued";

export interface HearthStateBreakdown {
  done: number;
  running: number;
  waiting: number;
  queued: number;
}

export const EMPTY_HEARTH_STATE_BREAKDOWN: HearthStateBreakdown = {
  done: 0,
  running: 0,
  waiting: 0,
  queued: 0,
};

export const taskRunStatusToHearthRunState = (status: TaskRunStatus): HearthRunState =>
  isRunningRunStatus(status) ? "running" : status;

export function deriveHearthRunChipState(
  status: TaskRunStatus | null | undefined,
  options: { includeTerminal?: boolean } = {}
): HearthRunChipState | null {
  if (!status || (TERMINAL_RUN_STATUSES.has(status) && !options.includeTerminal)) return null;
  return { state: taskRunStatusToHearthRunState(status), status, ...runStatusMeta(status) };
}

export function hearthBreakdownVariantForTask(
  task: Pick<Task, "completed_at">,
  activeRun: TaskRun | null | undefined
): HearthStateBreakdownVariant {
  const status = activeRun?.status ?? null;
  if (task.completed_at || status === "completed") return "done";
  if (isRunningRunStatus(status)) return "running";
  return status === "waiting" ? "waiting" : "queued";
}

export function deriveHearthStateBreakdown(
  tasks: readonly Pick<Task, "id" | "completed_at">[],
  activeRunsByTaskId: ReadonlyMap<string, TaskRun>
): HearthStateBreakdown {
  return tasks.reduce<HearthStateBreakdown>(
    (counts, task) => {
      counts[hearthBreakdownVariantForTask(task, activeRunsByTaskId.get(task.id))] += 1;
      return counts;
    },
    { ...EMPTY_HEARTH_STATE_BREAKDOWN }
  );
}

export const hasHearthStateBreakdown = (b: HearthStateBreakdown): boolean =>
  b.done > 0 || b.running > 0 || b.waiting > 0 || b.queued > 0;

export function deriveRunStateChip(
  activeRun: TaskRun | null | undefined,
  options: { includeTerminal?: boolean } = {}
): RunStateChip | null {
  if (!activeRun) return null;
  const { status } = activeRun;
  if (!isActiveRunStatus(status) && !options.includeTerminal) return null;
  return { status, ...runStatusMeta(status) };
}

export interface RunControlsState {
  activeRun: TaskRun | null;
  hasActiveRun: boolean;
  runnable: boolean;
  stoppable: boolean;
  isStopping: boolean;
  showStop: boolean;
  runDisabled: boolean;
  stopDisabled: boolean;
}

export const runStatusLabel = (status: TaskRunStatus | null | undefined): string =>
  status ? STATUS_LABELS[status] : "Unknown";

export interface RunChipStyles {
  bg: string;
  text: string;
  dot: string;
  pulse: boolean;
}

export const getRunChipStyles = (chip: RunStateChip): RunChipStyles => ({
  ...CHIP_STYLES_BY_TONE[chip.tone],
  pulse: chip.tone === "muted" && chip.status === "stopping",
});

const controlFlags = (controls: TaskRunControls | null | undefined) => ({
  runnable: controls?.runnable === true,
  stoppable: controls?.stoppable === true,
});

export function deriveRunControlsState(
  controls: TaskRunControls | null | undefined,
  { hasWorkflow = true, activeRun = null }: { hasWorkflow?: boolean; activeRun?: TaskRun | null } = {}
): RunControlsState {
  const status = activeRun ? activeRun.status : null;
  const hasActiveRun = isActiveRunStatus(status);
  const { runnable, stoppable } = controlFlags(controls);
  const isStopping = status === "stopping";
  return {
    activeRun,
    hasActiveRun,
    runnable,
    stoppable,
    isStopping,
    showStop: hasWorkflow && (stoppable || hasActiveRun),
    runDisabled: !hasWorkflow || hasActiveRun || !runnable,
    stopDisabled: !stoppable || isStopping,
  };
}
