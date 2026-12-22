import type {
  JsonValue,
  LocalChatGateBinding,
  StepExecution,
  TaskRun,
} from "../bindings";
import { safeMs } from "./timeUtils";
import { isGateAttempt, type HumanInputGateContext } from "./humanInputGate";

const HIDDEN_TURN_OPEN = "<vertebrae-hidden-turn>";
const HIDDEN_TURN_CLOSE = "</vertebrae-hidden-turn>";

export const hiddenTurn = (text: string): string =>
  `${HIDDEN_TURN_OPEN}\n${text}\n${HIDDEN_TURN_CLOSE}`;

export const isHiddenTurn = (text: string): boolean =>
  text.trimStart().startsWith(HIDDEN_TURN_OPEN);

export const GATE_CHAT_KICKOFF = hiddenTurn(
  "The user opened this chat to resolve the human input gate. Address its question now."
);

export const GATE_CHAT_RECOVERY_KICKOFF = hiddenTurn(
  "The user returned to resolve the human input gate after the earlier chat ended. The answers recorded so far are in the gate protocol: briefly recap them and ask only for what is still needed."
);

export function gateChatBinding(
  context: HumanInputGateContext
): LocalChatGateBinding | null {
  const { run, execution, stepName, artifact } = context;
  const executionId = execution?.id;
  if (!executionId || !execution.step_id || !stepName || !artifact?.trim()) return null;

  return {
    project_id: run.project_id,
    task_run_id: run.id,
    step_id: execution.step_id,
    step_name: stepName,
    execution_id: executionId,
    artifact,
    role: context.role ?? null,
    question: context.question,
    output_schema: isJsonValue(context.outputSchema) ? context.outputSchema : null,
    revision: gateRevision(execution.handoff, context.attempt),
  };
}

function gateRevision(handoff: StepExecution["handoff"], attempt = 1) {
  return attempt > 1 ? { attempt, verdict: handoffVerdict(handoff) } : null;
}

function handoffVerdict(handoff: string | null | undefined): JsonValue {
  if (!handoff) return null;
  try {
    const parsed: unknown = JSON.parse(handoff);
    return isJsonValue(parsed) ? parsed : handoff;
  } catch {
    return handoff;
  }
}

function isJsonValue(value: unknown): value is JsonValue {
  if (value === null || typeof value === "boolean" || typeof value === "number" || typeof value === "string") {
    return true;
  }
  if (Array.isArray(value)) return value.every(isJsonValue);
  return typeof value === "object" && Object.values(value).every(isJsonValue);
}

function parseJsonObject(raw: string): Record<string, JsonValue> | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed) || !isJsonValue(parsed)) return null;
    return parsed as Record<string, JsonValue>;
  } catch {
    return null;
  }
}

export interface GateResolutionSubmission {
  artifact: string;
  executionId: string;
  values: unknown;
}

function unwrapVtbWords(command: string, subcommand: string): string[] | null {
  let words = shellWords(command);
  const first = words.at(0);
  if (
    words.length >= 3 &&
    first !== undefined &&
    /^(?:\/.*\/)?(?:ba|z|a)sh$/.test(first) &&
    (words.at(1) === "-c" || words.at(1) === "-lc")
  ) {
    words = shellWords(words.slice(2).join(" "));
  }
  words = words.filter((w, i) => i === 0 || w !== "--json");
  if (!/(?:^|\/)vtb$/.test(words.at(0) ?? "") || words.at(1) !== subcommand) return null;
  return words.slice(2);
}

const ARTIFACT_FLAGS = new Set(["body", "subject-type", "subject-id", "logical-name"]);

function parseArtifactAddArgs(
  args: string[]
): { filename: string | null; flags: Map<string, string> } | null {
  let filename: string | null = null;
  const flags = new Map<string, string>();
  for (let i = 0; i < args.length; i++) {
    const word = args.at(i);
    if (word === undefined) continue;
    if (!word.startsWith("--")) {
      if (filename) return null;
      filename = word;
      continue;
    }
    const sep = word.indexOf("=");
    const flag = sep > 0 ? word.slice(2, sep) : word.slice(2);
    const value = sep > 0 ? word.slice(sep + 1) : args.at(++i);
    if (value === undefined || !ARTIFACT_FLAGS.has(flag)) return null;
    flags.set(flag, value);
  }
  return { filename, flags };
}

export function parseGateResolutionSubmission(
  command: string,
  gate: LocalChatGateBinding
): GateResolutionSubmission | null {
  const rest = unwrapVtbWords(command, "artifact");
  if (rest?.at(0) !== "add") return null;
  const parsed = parseArtifactAddArgs(rest.slice(1));
  if (!parsed || parsed.filename !== `${gate.artifact}.json`) return null;
  const { flags } = parsed;
  const body = flags.get("body");
  const subjectId = flags.get("subject-id");
  const validMeta =
    flags.get("subject-type") === "step_execution" &&
    flags.get("logical-name") === gate.artifact;
  if (body === undefined || !subjectId || !validMeta) return null;
  try {
    return { artifact: gate.artifact, executionId: subjectId, values: JSON.parse(body) };
  } catch {
    return null;
  }
}

export function parseGateDraftSubmission(
  output: string,
  executionId: string,
  artifact: string
): GateResolutionSubmission | null {
  const snapshot = parseJsonObject(output);
  if (!snapshot || snapshot.execution_id !== executionId || snapshot.complete !== true) {
    return null;
  }
  const values = snapshot.values;
  if (!values || typeof values !== "object" || Array.isArray(values)) return null;
  return { artifact, executionId, values };
}

export type GateDraftCommand =
  | { action: "set"; executionId: string; values: Record<string, JsonValue> }
  | { action: "show" | "submit"; executionId: string };

function parseGateDraftArgs(
  args: string[]
): { execution: string; values: string | null } | null {
  let execution: string | null = null;
  let values: string | null = null;
  for (let i = 0; i < args.length; i++) {
    const word = args.at(i);
    if (word === undefined) continue;
    if (word.startsWith("--values=")) values = word.slice("--values=".length);
    else if (word === "--values") values = args.at(++i) ?? null;
    else if (word.startsWith("--") || execution !== null) return null;
    else execution = word;
  }
  return execution === null ? null : { execution, values };
}

export function parseGateDraftCommand(command: string): GateDraftCommand | null {
  const rest = unwrapVtbWords(command, "gate");
  const action = rest?.at(0);
  const parsed = rest ? parseGateDraftArgs(rest.slice(1)) : null;
  if (!parsed) return null;
  if (action === "show" || action === "submit") {
    return parsed.values === null ? { action, executionId: parsed.execution } : null;
  }
  if (action !== "set" || parsed.values === null) return null;
  const values = parseJsonObject(parsed.values);
  return values ? { action, executionId: parsed.execution, values } : null;
}

interface ShellScanState {
  words: string[];
  current: string;
  quote: "'" | '"' | null;
  escaped: boolean;
  started: boolean;
}

function stepQuotedChar(state: ShellScanState, char: string): void {
  if (state.quote === '"') {
    if (char === "\\") state.escaped = true;
    else if (char === '"') state.quote = null;
    else state.current += char;
  } else if (char === "'") state.quote = null;
  else state.current += char;
}

function stepUnquotedChar(state: ShellScanState, char: string): void {
  if (char === "\\") state.escaped = true;
  else if (char === "'" || char === '"') {
    state.quote = char;
    state.started = true;
  } else if (/\s/.test(char)) {
    if (state.current || state.started) state.words.push(state.current);
    state.current = "";
    state.started = false;
  } else state.current += char;
}

function shellWords(input: string): string[] {
  const state: ShellScanState = { words: [], current: "", quote: null, escaped: false, started: false };
  for (const char of input) {
    if (state.escaped) {
      if (state.quote === '"' && !'"\\$`'.includes(char)) state.current += "\\";
      state.current += char;
      state.escaped = false;
    } else if (state.quote) stepQuotedChar(state, char);
    else stepUnquotedChar(state, char);
  }
  if (state.quote || state.escaped) return [];
  if (state.current || state.started) state.words.push(state.current);
  return state.words;
}

export function isSameGate(a: LocalChatGateBinding, b: LocalChatGateBinding): boolean {
  if (a.task_run_id !== b.task_run_id) return false;
  if (a.step_id && b.step_id) return a.step_id === b.step_id;

  return a.execution_id === b.execution_id;
}

export const gateChatLabel = (stepName: string): string => `Resolve ${stepName}`;

export type GateChatPhase = "drafting" | "rejected" | "under_review" | "accepted" | "closed";

export interface GateChatStatus {
  phase: GateChatPhase;
  attempt: number;
  waitingExecutionId: string | null;
  waitingSince: string | null;
  draftUpdatedAt: string | null;
}

const CLOSED_RUN_STATUSES = new Set<TaskRun["status"]>(["stopping", "stopped", "failed", "completed"]);

const startedMs = (e: StepExecution): number => safeMs(e.started_at) ?? Number.NEGATIVE_INFINITY;

const inactiveGateStatus = (phase: GateChatPhase, attempt: number): GateChatStatus => ({
  phase, attempt, waitingExecutionId: null, waitingSince: null, draftUpdatedAt: null,
});

function hasMovedPastGate(
  runExecutions: readonly StepExecution[],
  stepId: string,
  submittedMs: number | null
): boolean {
  if (submittedMs === null) return false;
  const route = runExecutions.find(
    (e) => e.step_type === "route" && startedMs(e) >= submittedMs && safeMs(e.completed_at) !== null
  );
  const routedMs = route ? safeMs(route.completed_at) : null;
  return (
    routedMs !== null &&
    runExecutions.some(
      (e) => e.step_id != null && e.step_id !== stepId && e.step_type !== "route" && startedMs(e) >= routedMs
    )
  );
}

function waitingGateStatus(latest: StepExecution, attempt: number): GateChatStatus | null {
  if (latest.completed_at || !latest.id) return null;
  return {
    phase: attempt > 1 ? "rejected" : "drafting",
    attempt,
    waitingExecutionId: latest.id,
    waitingSince: latest.started_at || null,
    draftUpdatedAt: latest.draft?.updated_at ?? null,
  };
}

export function deriveGateChatStatus(
  gate: Pick<LocalChatGateBinding, "task_run_id" | "step_id">,
  run: TaskRun,
  executions: readonly StepExecution[]
): GateChatStatus | null {
  const stepId = gate.step_id;
  if (!stepId || run.id !== gate.task_run_id) return null;
  const runExecutions = executions
    .filter((e) => e.task_run_id === run.id)
    .sort((a, b) => startedMs(a) - startedMs(b));

  const attempts = runExecutions.filter((e) => isGateAttempt(e, stepId));
  const latest = attempts.at(-1);
  if (!latest) return null;
  const attempt = attempts.length;
  if (CLOSED_RUN_STATUSES.has(run.status)) return inactiveGateStatus("closed", attempt);
  const waiting = run.status === "waiting" ? waitingGateStatus(latest, attempt) : null;
  if (waiting) return waiting;
  const accepted = hasMovedPastGate(runExecutions, stepId, safeMs(latest.completed_at));
  return inactiveGateStatus(accepted ? "accepted" : "under_review", attempt);
}

const STATUS_KEYS: readonly (keyof GateChatStatus)[] = [
  "phase", "attempt", "waitingExecutionId", "waitingSince", "draftUpdatedAt",
];

export const isSameGateChatStatus = (
  a: GateChatStatus | null | undefined,
  b: GateChatStatus | null | undefined
): boolean => STATUS_KEYS.every((key) => a?.[key] === b?.[key]);

export const gateChatAcceptsSubmission = (
  status: GateChatStatus | null | undefined
): boolean => !status || status.phase === "drafting" || status.phase === "rejected";
