import type { StepExecution, Task, TaskRun, TaskRunStatus } from "../bindings";
import { CHAT_ATTENTION, chatAttentionRank, type ChatAttention, type ChatAttentionState } from "./chatAttention";
import { formatElapsed } from "./formatDuration";
import { formatStepName } from "./formatStepName";
import { resolveHumanInputGate } from "./humanInputGate";
import { locationCrumb } from "./locationCrumb";
import { isActiveRunStatus } from "./runState";
import type { TaskLocation } from "./taskLocation";
import { safeMs } from "./timeUtils";

export interface TaskChat {
  sessionId: string;
  attention: ChatAttention;
  hasOwnWorktree: boolean;
}

export interface TaskEvidence {
  task: Task;
  location: TaskLocation;
  run: TaskRun | null;
  execution: StepExecution | null;
  chats: readonly TaskChat[];
  children: readonly Task[];
}

export type TaskAction =
  | { kind: "answer-gate"; taskId: string }
  | { kind: "open-run"; taskId: string; runId: string }
  | { kind: "open-chat"; sessionId: string }
  | { kind: "review-changes"; sessionId: string };

export const TASK_ACTION_LABELS: Readonly<Record<TaskAction["kind"], string>> = {
  "answer-gate": "Answer",
  "open-run": "Open run",
  "open-chat": "Open chat",
  "review-changes": "Review changes",
};

export interface TaskNeed {
  reason: string;
  since: string | null;
  action: TaskAction;
}

interface RunPhase {
  phrase: string;
  since: string | null;
}

export interface TaskSummary {
  taskId: string;
  state: ChatAttentionState;
  need: TaskNeed | null;
  place: string | null;
  blockedBy: string | null;
  run: RunPhase | null;
  runStatus: TaskRunStatus | null;
  progress: string | null;
}

interface Signal {
  state: ChatAttentionState;
  since: string | null;
  need: TaskNeed | null;
  fromRun: boolean;
}

const IDLE: Signal = { state: "idle", since: null, need: null, fromRun: false };

const plainText = (line: string): string =>
  line
    .replace(/^[\s#>*+-]+/, "")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/[*`]/g, "")
    .replace(/\s+/g, " ")
    .trim();

export function questionInOneLine(question: string | null): string | null {
  const lines = (question ?? "").split("\n").map(plainText).filter(Boolean);

  return lines.find((line) => line.includes("?")) ?? lines.at(0) ?? null;
}

function exhaustedAttempts(run: TaskRun): number | null {
  const context = run.outcome_context;
  if (run.outcome_kind !== "retry_exhausted" || !context || typeof context !== "object" || Array.isArray(context)) {
    return null;
  }

  const attempts = context.current_attempt;
  return typeof attempts === "number" && attempts > 1 ? attempts : null;
}

function failureReason(run: TaskRun, execution: StepExecution | null): string {
  const failed = `${formatStepName(execution?.step_name ?? null, "The run")} failed`;
  const attempts = exhaustedAttempts(run);

  return attempts ? `${failed} after ${String(attempts)} attempts` : failed;
}

const needSignal = (state: ChatAttentionState, need: TaskNeed, fromRun: boolean): Signal => ({
  state,
  since: need.since,
  need,
  fromRun,
});

function gateSignal({ task, run, execution }: TaskEvidence): Signal | null {
  const gate = execution && resolveHumanInputGate(run, [execution]);
  if (!gate) return null;

  const reason = questionInOneLine(gate.question) ?? "The workflow is waiting for your answer";
  const since = execution.started_at;
  return needSignal("needs-you", { reason, since, action: { kind: "answer-gate", taskId: task.id } }, true);
}

function failureSignal({ task, run, execution }: TaskEvidence): Signal | null {
  if (run?.status !== "failed" || task.completed_at) return null;

  const reason = failureReason(run, execution);
  const since = run.ended_at ?? run.updated_at ?? null;
  return needSignal("error", { reason, since, action: { kind: "open-run", taskId: task.id, runId: run.id } }, true);
}

function activeSignal({ run, execution }: TaskEvidence): Signal | null {
  const phase = runPhase(run, execution);
  return phase && { state: "running", since: phase.since, need: null, fromRun: true };
}

const runSignal = (evidence: TaskEvidence): Signal =>
  gateSignal(evidence) ?? failureSignal(evidence) ?? activeSignal(evidence) ?? IDLE;

const CHAT_FALLBACK_REASONS: Partial<Record<ChatAttentionState, string>> = {
  blocked: "The chat is waiting for your answer",
  error: "The chat stopped with an error",
  "needs-you": "The chat needs your input",
  "your-turn": "The agent finished its turn",
};

function chatSignal({ sessionId, attention, hasOwnWorktree }: TaskChat): Signal {
  const { state, since } = attention;
  if (state === "running") return { state, since, need: null, fromRun: false };

  const reason = attention.reason ?? CHAT_FALLBACK_REASONS[state];
  if (!reason) return IDLE;

  const kind = state === "your-turn" && hasOwnWorktree ? "review-changes" : "open-chat";
  return needSignal(state, { reason, since, action: { kind, sessionId } }, false);
}

const waitedSince = (since: string | null): number => safeMs(since) ?? Number.POSITIVE_INFINITY;

function compareWaits(a: string | null, b: string | null): number {
  const [left, right] = [waitedSince(a), waitedSince(b)];
  return left === right ? 0 : left - right;
}

const compareSignals = (a: Pick<Signal, "state" | "since">, b: Pick<Signal, "state" | "since">): number =>
  chatAttentionRank(a.state) - chatAttentionRank(b.state) || compareWaits(a.since, b.since);

type PhaseOf = (run: TaskRun, execution: StepExecution | null) => RunPhase;

const RUN_PHASES: Partial<Record<TaskRunStatus, PhaseOf>> = {
  queued: (run) => ({ phrase: "queued", since: run.inserted_at ?? null }),
  executing: (run) => ({ phrase: "running", since: run.started_at ?? run.inserted_at ?? null }),
  stopping: (run) => ({ phrase: "stopping", since: run.stop_requested_at ?? null }),
  waiting: (_run, execution) => ({
    phrase: execution?.step_type === "wait_children" ? "waiting on child tasks" : "waiting",
    since: execution?.started_at ?? null,
  }),
};

const runPhase = (run: TaskRun | null, execution: StepExecution | null): RunPhase | null =>
  (run && RUN_PHASES[run.status]?.(run, execution)) ?? null;

function placeOf(task: Task, location: TaskLocation): string | null {
  if (task.completed_at) return "Done";
  if (location.status === "unassigned") return "No workflow";
  if (!location.workflowName) return null;

  return location.stepName
    ? locationCrumb(location.workflowName, formatStepName(location.stepName, ""))
    : location.workflowName;
}

const counted = (count: number, noun: string): string => `${String(count)} ${noun}${count === 1 ? "" : "s"}`;

const isBlocked = (task: Task): boolean => !task.completed_at && task.run_controls?.disabled_reason_code === "blocked";

function progressPhrase({ task, children }: TaskEvidence): string | null {
  const first = children.at(0);
  if (!first || task.completed_at) return null;

  const done = children.filter((child) => child.completed_at).length;
  return `${String(done)} of ${counted(children.length, first.level)} done`;
}

export function summarizeTask(evidence: TaskEvidence): TaskSummary {
  const { task, location, run, execution, chats } = evidence;
  const signals = [runSignal(evidence), ...chats.map(chatSignal)].sort(compareSignals);
  const { state, need, fromRun } = signals.at(0) ?? IDLE;

  return {
    taskId: task.id,
    state,
    need,
    place: placeOf(task, location),
    blockedBy: isBlocked(task) ? "blocked by other tasks" : null,
    run: need && fromRun ? null : runPhase(run, execution),
    runStatus: run && isActiveRunStatus(run.status) ? run.status : null,
    progress: progressPhrase(evidence),
  };
}

function elapsedSince(since: string | null, now: number): string | null {
  const start = safeMs(since);
  return start === null ? null : formatElapsed(now - start);
}

const joined = (parts: readonly (string | null)[], separator: string): string | null =>
  parts.filter(Boolean).join(separator) || null;

export function needText({ state, need }: TaskSummary, now: number): string | null {
  if (!need) return null;
  return joined([`${CHAT_ATTENTION[state].label}: ${need.reason}`, elapsedSince(need.since, now)], " · ");
}

export function whereText({ place, blockedBy, run, progress }: TaskSummary, now: number): string | null {
  const phase = run && joined([run.phrase, elapsedSince(run.since, now)], " ");
  return joined([place, blockedBy, phase, progress], " · ");
}

export const summaryText = (summary: TaskSummary, now: number): string =>
  joined([needText(summary, now), whereText(summary, now)], " · ") ?? "";

export type AttentionSectionKey = "needs-you" | "your-turn" | "running";

export interface AttentionSection {
  key: AttentionSectionKey;
  taskIds: readonly string[];
}

function sectionOf({ state }: TaskSummary): AttentionSectionKey | null {
  if (CHAT_ATTENTION[state].needsUser) return "needs-you";
  return state === "your-turn" || state === "running" ? state : null;
}

const summarySince = ({ need, run }: TaskSummary): string | null => need?.since ?? run?.since ?? null;

export function attentionSections(summaries: Iterable<TaskSummary>): AttentionSection[] {
  const ranked = [...summaries].sort(
    (a, b) =>
      compareSignals({ state: a.state, since: summarySince(a) }, { state: b.state, since: summarySince(b) }) ||
      a.taskId.localeCompare(b.taskId)
  );

  return (["needs-you", "your-turn", "running"] as const).map((key) => ({
    key,
    taskIds: ranked.filter((summary) => sectionOf(summary) === key).map((summary) => summary.taskId),
  }));
}

const placements = (sections: readonly AttentionSection[]): Map<string, AttentionSectionKey> =>
  new Map(sections.flatMap(({ key, taskIds }) => taskIds.map((taskId) => [taskId, key] as const)));

export function changedSince(shown: readonly AttentionSection[], current: readonly AttentionSection[]): number {
  const [before, after] = [placements(shown), placements(current)];
  const taskIds = new Set([...before.keys(), ...after.keys()]);

  return [...taskIds].filter((taskId) => before.get(taskId) !== after.get(taskId)).length;
}
