import type { JsonValue } from "../../bindings";
import type { ActivityAnalysis, ActivityInput } from "../../components/thread/toolActivity/types";
import { associationSyntax } from "../../components/thread/toolActivity/useActivities";
import type { ChatMessage } from "../../stores/chatStore";

const UUID = /^[\da-f]{8}-[\da-f]{4}-[\da-f]{4}-[\da-f]{4}-[\da-f]{12}$/i;
const ALLOWED_RELS = new Set(["nested invocation (requested)", "shell wrapper (requested)"]);
const VALUE_FLAGS = new Set([
  "-l", "--level", "-d", "--description", "-p", "--priority",
  "-t", "--tags", "--parent", "--depends-on", "--workflow", "--worktree",
]);

const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

function isJsonValue(value: unknown): value is JsonValue {
  if (value === null || typeof value === "string" || typeof value === "boolean" || typeof value === "number") return true;
  if (Array.isArray(value)) return value.every(isJsonValue);
  return isObject(value) && Object.values(value).every(isJsonValue);
}

const isActivityInputObject = (value: unknown): value is ActivityInput["input"] =>
  isObject(value) && Object.values(value).every(isJsonValue);

type AddArgState = { title: boolean; level: string | undefined; json: boolean };

function setLevel(state: AddArgState, value: string): boolean {
  if (state.level !== undefined) return false;
  state.level = value;
  return true;
}

function consumeValueFlag(arg: string, args: string[], index: number, state: AddArgState): number | null {
  const value = args.at(index + 1);
  if (!value) return null;
  if ((arg === "-l" || arg === "--level") && !setLevel(state, value)) return null;
  return index + 1;
}

function consumeAddArg(args: string[], index: number, state: AddArgState): number | null {
  const arg = args.at(index);
  if (!arg) return null;
  if (arg === "--json") { state.json = true; return index; }
  if (VALUE_FLAGS.has(arg)) return consumeValueFlag(arg, args, index, state);
  if (arg.startsWith("--level=")) return setLevel(state, arg.slice(8)) ? index : null;
  if (arg.startsWith("-") || state.title) return null;
  state.title = true;
  return index;
}

function parseAddArgs(args: string[], initialJson: boolean): boolean {
  const state: AddArgState = { title: false, level: undefined, json: initialJson };
  for (let i = 0; i < args.length; i++) {
    const next = consumeAddArg(args, i, state);
    if (next === null) return false;
    i = next;
  }
  return state.title && state.json && state.level === "ticket";
}

/** Only one literal, unconditional invocation per tool call is supported. */
export function ticketCommand(analysis: ActivityAnalysis): boolean {
  if (analysis.analysisState || analysis.operations.length !== 1) return false;
  const op = analysis.operations.at(0);
  const command = op?.literalCommand;
  if (!op || !command || command.name !== "vtb" || op.relationships.some((r) => !ALLOWED_RELS.has(r))) return false;
  const args = [...command.args];
  const leadingJson = args.at(0) === "--json";
  if (leadingJson) args.shift();
  return args.shift() === "add" && parseAddArgs(args, leadingJson);
}

function unwrapExecEnvelope(value: unknown): unknown {
  if (!isObject(value) || !("output" in value)) return value;
  if (value.exit_code !== 0 || value.session_id != null || typeof value.output !== "string") return null;
  return JSON.parse(value.output);
}

/** Accept raw CLI JSON or the completed exec_command envelope, never substring IDs. */
export function createdTicketId(result: string): string | null {
  if (result.length > 32_000) return null;
  try {
    const value = unwrapExecEnvelope(JSON.parse(result));
    if (!isObject(value) || value.command !== "add" || value.status !== "created") return null;
    return typeof value.task_id === "string" && UUID.test(value.task_id) ? value.task_id.toLowerCase() : null;
  } catch {
    return null;
  }
}

function callInput(m: Extract<ChatMessage, { kind: "tool_call" }>): ActivityInput | null {
  if (m.input.length > 32_000) return null;
  try {
    const input: unknown = JSON.parse(m.input);
    return isActivityInputObject(input) ? { name: m.toolName, input } : null;
  } catch {
    return ["exec", "functions.exec"].includes(m.toolName) ? { name: m.toolName, input: { code: m.input } } : null;
  }
}

type EvidenceOutcome = { id: string | null; diagnostic: string | null };
type ToolResultMsg = Extract<ChatMessage, { kind: "tool_result" }>;
type ToolCallMsg = Extract<ChatMessage, { kind: "tool_call" }>;

function collectToolPairs(messages: readonly ChatMessage[]) {
  const calls = new Map<string, ToolCallMsg>();
  const results = new Map<string, ToolResultMsg>();
  for (const m of messages) {
    if ("parentToolUseId" in m && m.parentToolUseId) continue;
    if (m.kind === "tool_call") calls.set(m.toolId, m);
    if (m.kind === "tool_result") results.set(m.toolId, m);
  }
  return { calls, results };
}

function classifyAnalysis(analysis: ActivityAnalysis): { status: "matched" | "skip" } | { status: "error"; diagnostic: string } {
  if (analysis.analysisState) return { status: "error", diagnostic: "Ticket creation syntax could not be verified." };
  if (analysis.operations.length !== 1) return { status: "error", diagnostic: "Compound tool calls cannot establish unambiguous ticket creation." };
  if (ticketCommand(analysis)) return { status: "matched" };
  const cmd = analysis.operations.at(0)?.literalCommand;
  return cmd?.name === "vtb" && cmd.args.includes("add")
    ? { status: "error", diagnostic: "Ticket creation requires a supported JSON ticket command." }
    : { status: "skip" };
}

async function inspectToolCall(
  call: ToolCallMsg,
  results: ReadonlyMap<string, ToolResultMsg>,
  syntax: typeof associationSyntax
): Promise<EvidenceOutcome | "skip"> {
  const input = callInput(call);
  if (!input) return "skip";
  const verdict = classifyAnalysis(await syntax(input));
  if (verdict.status === "skip") return "skip";
  if (verdict.status === "error") return { id: null, diagnostic: verdict.diagnostic };
  const result = results.get(call.toolId);
  const id = result && !result.isError ? createdTicketId(result.result) : null;
  return id
    ? { id, diagnostic: null }
    : { id: null, diagnostic: "Ticket creation requires a completed successful JSON result correlated to its command." };
}

function finalizeEvidence(ids: string[]): EvidenceOutcome {
  const first = ids.at(0);
  if (ids.length === 1 && first) return { id: first, diagnostic: null };
  return {
    id: null,
    diagnostic:
      ids.length > 1
        ? "Multiple ticket creations are ambiguous. Select the ticket manually."
        : "No single supported ticket creation was confirmed. Use vtb --json add with an explicit ticket level.",
  };
}

/** Called only at turn completion. Replays and incremental deliveries share tool identity. */
export async function creationEvidence(
  messages: readonly ChatMessage[],
  syntax = associationSyntax
): Promise<EvidenceOutcome> {
  if (messages.length > 128 || messages.some((m) => m.kind === "error")) {
    return { id: null, diagnostic: "Ticket creation evidence exceeded its limit or the turn failed." };
  }
  const { calls, results } = collectToolPairs(messages);
  const ids: string[] = [];
  for (const call of calls.values()) {
    const outcome = await inspectToolCall(call, results, syntax);
    if (outcome === "skip") continue;
    if (outcome.diagnostic) return outcome;
    if (outcome.id) ids.push(outcome.id);
  }
  return finalizeEvidence(ids);
}
