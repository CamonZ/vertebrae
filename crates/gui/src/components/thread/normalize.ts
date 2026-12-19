import type { SessionLog, StepExecution, TaskRun } from "../../bindings";
import {
  parseSessionLogs,
  type AssistantMessageLifecycle,
  type ConversationEvent,
  type FileEditEvent,
  type TodoListEvent,
  type ToolCallEvent,
  type ToolResultEvent,
} from "../../types/conversation";
import {
  executionPrompt,
  executionStructuredInference,
  formatStateInput,
  structuredInferenceMeta,
} from "../../utils/stepConfig";
import type {
  ActivityMessage,
  AgentMessage,
  Message,
  ResultMessage,
  Run,
  StepKind,
  Thread,
  ThreadStep,
  ThreadSummary,
  ToolMessage,
  Turn,
  UserMessage,
  WaitMessage,
} from "./types";

export interface RunInput {
  taskRun: TaskRun;
  stepExecutions: StepExecution[];
  logsByExecutionId: Record<string, SessionLog[]>;
}

export interface ChatMsg {
  id: string | number;
  role: string;
  text?: string;
  speaker?: string;
  model?: string;
  streaming?: boolean;
  itemId?: string;
  lifecycle?: AssistantMessageLifecycle;
  proseFormat?: "markdown" | "plain";
  tools?: ToolMessage[];
  prose?: string;
}

export interface ChatTurnOptions {
  onToggleTool?: (toolId: string) => void;
  collapsed?: Set<string>;
  expanded?: ReadonlySet<string>;
  assistantLabel?: string;
  resultById?: Map<string, ToolResultEvent>;
}

const STEP_KIND: Record<string, StepKind> = {
  llm_inference: "llm",
  structured_inference: "structured",
  execute: "execute",
  route: "route",
  human_input: "human",
  wait_children: "wait",
  stop: "stop",
  finish: "finish",
};

const TOOL_STATUS: Record<string, NonNullable<ToolMessage["status"]>> = {
  started: "pending",
  running: "pending",
  inprogress: "pending",
  in_progress: "pending",
  failed: "err",
  declined: "err",
  cancelled: "err",
  canceled: "err",
};

const BG_OUTCOME = {
  completed: "completed",
  failed: "failed",
  cancelled: "cancelled",
  unknown: "ended without a reported outcome",
} as const;

const BG_SUBJECT = { command: "Background command", other: "Background task" } as const;
const ERROR_PREFIX = "[error] ";
const HUNK_HEADER = /^@@ -\d+(,\d+)? \+\d+(,\d+)? @@/m;
const STATUS_ONLY_RESULT = /^(completed|complete|done|finished|running|pending|active|idle)$/i;
const NICKNAME_FIELDS = ["agent_nickname", "agentNickname", "new_agent_nickname", "newAgentNickname", "receiver_agent_nickname", "receiverAgentNickname", "nickname", "name"] as const;
const RECEIVER_ID_FIELDS = ["thread_id", "threadId", "agent_id", "agentId", "agent_path", "agentPath", "path", "id"] as const;

let EVT_SEQ = 0;
const nextEvt = (prefix: string): string => `${prefix}-${String(++EVT_SEQ)}`;

export function stepKindFromStepType(stepType: string | null | undefined): StepKind {
  return (stepType ? STEP_KIND[stepType] : undefined) ?? "llm";
}

export function humanDuration(deltaMs: number): string {
  const d = Math.max(0, Math.round(deltaMs));
  if (d < 1000) return `${String(d)}ms`;
  const s = d / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  const totalSec = Math.round(s);
  const m = Math.floor(totalSec / 60);
  if (m < 60) return `${String(m)}m ${String(totalSec % 60)}s`;
  return `${String(Math.floor(m / 60))}h ${String(m % 60)}m`;
}

const ms = (iso: string | null | undefined): number | null => {
  if (!iso) return null;
  const t = Date.parse(iso);
  return Number.isNaN(t) ? null : t;
};

function timing(iso: string | null | undefined, runStartMs: number | null): { at?: string; rel?: string } {
  const t = ms(iso);
  if (t === null) return {};
  const at = new Date(t).toISOString().slice(11, 19);
  return runStartMs === null ? { at } : { at, rel: "+" + humanDuration(t - runStartMs) };
}

const asRecord = (v: unknown): Record<string, unknown> | null =>
  v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;

function pickString(input: Record<string, unknown>, fields: readonly string[]): string {
  for (const f of fields) {
    const v = input[f];
    if (typeof v === "string" && v.trim()) return v.trim();
  }
  return "";
}

const toolStatus = (status: string): NonNullable<ToolMessage["status"]> =>
  TOOL_STATUS[status.toLowerCase()] ?? "done";

function indexToolResults(events: readonly ConversationEvent[]): Map<string, ToolResultEvent> {
  const results = new Map<string, ToolResultEvent>();
  for (const ev of events) {
    if (ev.kind === "tool_result") results.set(ev.toolKey ?? ev.toolUseId, ev);
  }
  return results;
}

function collectStrings(arr: unknown): string[] {
  if (!Array.isArray(arr)) return [];
  return arr.filter((x): x is string => typeof x === "string" && x.trim().length > 0).map((x) => x.trim());
}

function agentIdentityKeys(input: Record<string, unknown>): string[] {
  const receivers = input.receiver_agents ?? input.receiverAgents;
  const recIds = Array.isArray(receivers)
    ? receivers.map((r) => { const rec = asRecord(r); return rec ? pickString(rec, RECEIVER_ID_FIELDS) : ""; }).filter(Boolean)
    : [];
  return [...new Set([...collectStrings(input.receiver_thread_ids), ...collectStrings(input.receiverThreadIds), ...recIds])];
}

function isAgentSpawnCall(call: ToolCallEvent): boolean {
  if (pickString(call.input, ["collab_tool", "collabTool"]) === "spawnAgent") return true;
  if (!`${call.toolName} ${call.displayName}`.toLowerCase().includes("agent")) return false;
  return agentIdentityKeys(call.input).length > 0 || Boolean(pickString(call.input, ["description", "prompt", "message"]));
}

function resolveToolBody(
  call: ToolCallEvent,
  result: ToolResultEvent | undefined,
  status: NonNullable<ToolMessage["status"]>
): string | undefined {
  const prompt = isAgentSpawnCall(call) ? pickString(call.input, ["description", "prompt", "message"]) : "";
  if (result?.result && !(prompt && STATUS_ONLY_RESULT.test(result.result.trim()))) return result.result;
  return status !== "pending" && prompt ? prompt : undefined;
}

function toolMessage(call: ToolCallEvent, result: ToolResultEvent | undefined, runStartMs: number | null): ToolMessage {
  const rawStatus = result ? (result.status ?? (result.isError ? "failed" : "completed")) : (call.status ?? "started");
  const status = toolStatus(rawStatus);
  const body = resolveToolBody(call, result, status);
  const cmd = typeof call.input.command === "string" ? call.input.command : call.displayName;
  const msg: ToolMessage = {
    evt: call.toolKey ?? (call.toolId || nextEvt("tool")),
    type: "tool",
    activityInput: { name: call.toolName, input: call.input },
    ...timing(call.timestamp, runStartMs),
    status,
    collapsed: true,
    ...(call.toolName === "Bash" ? { kind: "shell", cmd } : { kind: "fn", name: call.displayName }),
  };
  if (call.toolId) msg.toolId = call.toolId;
  if (call.reportedSummary) msg.reportedSummary = call.reportedSummary;
  if (result?.result !== undefined) msg.recordedResult = result.result;
  if (call.rawInput !== undefined) msg.rawInput = call.rawInput;
  if (status === "err") msg.error = true;
  if (call.summary) msg.em = call.summary;
  if (body) msg.body = body;
  return msg;
}

function fileEditMessage(ev: FileEditEvent, runStartMs: number | null): ToolMessage {
  const paths = ev.changes.map((c) => c.path).join(", ");
  const texts = ev.changes.flatMap((c) =>
    typeof c.diff === "string" && c.diff.trim().length > 0 ? [{ path: c.path, diff: c.diff }] : []
  );
  const actual = texts.length > 0 && texts.every((t) => HUNK_HEADER.test(t.diff));
  const status = toolStatus(ev.status);
  const plainBody = actual ? "" : texts.map((t) => t.diff).join("\n");
  return {
    evt: ev.toolKey ?? (ev.toolId || nextEvt("edit")),
    type: "tool",
    kind: "shell",
    cmd: "apply_patch",
    activityInput: { name: "apply_patch", input: { changes: ev.changes } },
    rawInput: JSON.stringify(ev.changes),
    recordedResult: ev.status,
    ...timing(ev.timestamp, runStartMs),
    status,
    collapsed: true,
    ...(ev.toolId ? { toolId: ev.toolId } : {}),
    ...(actual ? { payloadDiffs: texts } : {}),
    ...(plainBody ? { body: plainBody } : {}),
    ...(paths ? { em: paths } : {}),
    ...(status === "err" ? { error: true } : {}),
  };
}

function todoMessage(ev: TodoListEvent, runStartMs: number | null): ToolMessage {
  const done = ev.items.filter((i) => i.completed).length;
  const body = ev.items.map((i) => `${i.completed ? "[x]" : "[ ]"} ${i.text}`).join("\n");
  return {
    evt: ev.itemId || nextEvt("todo"),
    type: "tool",
    kind: "fn",
    name: "todo_list",
    summary: `${String(done)}/${String(ev.items.length)}`,
    ...timing(ev.timestamp, runStartMs),
    status: "done",
    collapsed: true,
    ...(body ? { body } : {}),
  };
}

function formatRateLimitText(ev: Extract<ConversationEvent, { kind: "rate_limit" }>): string {
  const reset = ev.resetsAt === undefined
    ? null
    : new Date(ev.resetsAt * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return [ev.rateLimitType?.replace(/_/g, " "), ev.status ?? "rate limit", reset ? `resets ${reset}` : null]
    .filter(Boolean)
    .join(" · ");
}

function backgroundWorkMessage(
  ev: Extract<ConversationEvent, { kind: "background_work" }>,
  runStartMs: number | null
): ActivityMessage | null {
  const w = ev.update;
  if (w.status === "running") return null;
  const subject = w.description ?? w.workId;
  const rawDetail = w.error ?? w.progress;
  const detail = rawDetail && rawDetail.trim() !== subject.trim() ? rawDetail : null;
  return {
    evt: `background-${w.workId}-${String(w.generation)}-${w.status}`,
    type: "activity",
    variant: "notification",
    tone: w.status === "completed" ? "info" : "warn",
    ...timing(ev.timestamp, runStartMs),
    label: BG_SUBJECT[w.kind],
    text: [subject, BG_OUTCOME[w.status], detail].filter(Boolean).join(" · "),
  };
}

type ActivityEvent = Extract<
  ConversationEvent,
  { kind: "thinking_heartbeat" | "task_progress" | "task_started" | "task_notification" | "background_work" | "rate_limit" }
>;

function activityMessage(ev: ActivityEvent, runStartMs: number | null): ActivityMessage | null {
  const t = timing(ev.timestamp, runStartMs);
  if (ev.kind === "background_work") return backgroundWorkMessage(ev, runStartMs);
  if (ev.kind === "thinking_heartbeat") {
    return { evt: `thinking-heartbeat-${ev.sessionId}`, type: "activity", variant: "heartbeat", ...t, label: "Thinking", text: `${ev.estimatedTokens.toLocaleString()} tokens` };
  }
  if (ev.kind === "task_progress" || ev.kind === "task_started") {
    const prefix = ev.kind === "task_progress" ? "task-progress" : "task-started";
    return { evt: ev.toolUseId ? `${prefix}-${ev.toolUseId}` : nextEvt(prefix), type: "activity", variant: "progress", ...t, label: ev.subagentType ?? "subagent", text: ev.description };
  }
  if (ev.kind === "task_notification") {
    return { evt: nextEvt("task-notification"), type: "activity", variant: "notification", ...t, label: "Task", text: ev.message };
  }
  return { evt: ev.sessionId ? `rate-limit-${ev.sessionId}` : nextEvt("rate-limit"), type: "activity", variant: "banner", tone: "warn", ...t, label: "Rate limit", text: formatRateLimitText(ev) };
}

interface AgentMeta {
  speaker: string | undefined;
  model: string | undefined;
  reasoning: boolean;
  lifecycle?: AssistantMessageLifecycle;
  itemId?: string;
  referenceReplyId?: string;
}

function agentMessage(text: string, timestamp: string, runStartMs: number | null, meta: AgentMeta): AgentMessage {
  const resolvedSpeaker = meta.reasoning ? (meta.speaker ? `${meta.speaker} · reasoning` : "reasoning") : meta.speaker;
  const msg: AgentMessage = {
    evt: nextEvt("agent"),
    referenceReplyId: meta.referenceReplyId ?? meta.itemId ?? timestamp,
    type: "agent",
    ...timing(timestamp, runStartMs),
    prose: text,
  };
  if (resolvedSpeaker) msg.speaker = resolvedSpeaker;
  if (meta.model) msg.model = meta.model;
  if (meta.reasoning) msg.reasoning = true;
  if (meta.itemId) msg.itemId = meta.itemId;
  if (meta.lifecycle) {
    msg.lifecycle = meta.lifecycle;
    msg.streaming = meta.lifecycle === "streaming";
    if (meta.lifecycle !== "completed") msg.proseFormat = "plain";
  }
  return msg;
}

interface EventMapCtx {
  fileEditIds: Set<string>;
  resultById: Map<string, ToolResultEvent>;
  speaker: string | undefined;
  model: string | undefined;
  runStartMs: number | null;
}

function mapSimpleEvent(ev: ConversationEvent, ctx: EventMapCtx): Message | null {
  const t = timing(ev.timestamp, ctx.runStartMs);
  if (ev.kind === "user_message") return { evt: nextEvt("user"), type: "user", role: "human", label: "You", ...t, text: ev.text };
  if (ev.kind === "gate_evaluation") return { evt: nextEvt("gate-evaluation"), type: "gate_evaluation", ...t, attempt: ev.attempt, verdict: ev.verdict };
  if (ev.kind === "resolution_submission") return { evt: nextEvt("resolution-submission"), type: "resolution_submission", ...t, artifact: ev.artifact, executionId: ev.executionId, values: ev.values };
  if (ev.kind === "thinking") {
    return ev.text.startsWith(ERROR_PREFIX)
      ? { evt: nextEvt("error"), type: "error", ...t, title: ev.text.slice(ERROR_PREFIX.length) || "error" }
      : agentMessage(ev.text, ev.timestamp, ctx.runStartMs, { speaker: ctx.speaker, model: ctx.model, reasoning: true });
  }
  if (ev.kind === "assistant_message") {
    return agentMessage(ev.text, ev.timestamp, ctx.runStartMs, {
      speaker: ctx.speaker,
      model: ctx.model,
      reasoning: false,
      ...(ev.lifecycle ? { lifecycle: ev.lifecycle } : {}),
      ...(ev.itemId ? { itemId: ev.itemId } : {}),
      ...(ev.referenceReplyId ? { referenceReplyId: ev.referenceReplyId } : {}),
    });
  }
  return null;
}

function mapEvent(ev: ConversationEvent, ctx: EventMapCtx): Message | null {
  switch (ev.kind) {
    case "user_message":
    case "gate_evaluation":
    case "resolution_submission":
    case "thinking":
    case "assistant_message":
      return mapSimpleEvent(ev, ctx);
    case "tool_call":
      return ctx.fileEditIds.has(ev.toolKey ?? ev.toolId)
        ? null
        : toolMessage(ev, ctx.resultById.get(ev.toolKey ?? ev.toolId), ctx.runStartMs);
    case "file_edit":
      return fileEditMessage(ev, ctx.runStartMs);
    case "todo_list":
      return todoMessage(ev, ctx.runStartMs);
    case "thinking_heartbeat":
    case "task_progress":
    case "task_started":
    case "task_notification":
    case "background_work":
    case "rate_limit":
      return activityMessage(ev, ctx.runStartMs);
    case "session_start":
    case "session_end":
    case "tool_result":
    case "background_roster":
      return null;
  }
}

function eventsToMessages(
  events: ConversationEvent[],
  resultById: Map<string, ToolResultEvent>,
  speaker: string | undefined,
  model: string | undefined,
  runStartMs: number | null
): Message[] {
  const fileEditIds = new Set(
    events.filter((ev): ev is FileEditEvent => ev.kind === "file_edit" && ev.toolId.length > 0).map((ev) => ev.toolKey ?? ev.toolId)
  );
  const ctx: EventMapCtx = { fileEditIds, resultById, speaker, model, runStartMs };
  const out: Message[] = [];
  for (const ev of events) {
    const msg = mapEvent(ev, ctx);
    if (msg) out.push(msg);
  }
  return out;
}

function buildCollabRedirects(events: ConversationEvent[]): Map<string, string> {
  const spawnByKey = new Map<string, string>();
  const pending: { toolId: string; keys: string[] }[] = [];
  for (const ev of events) {
    if (ev.kind !== "tool_call") continue;
    const collab = pickString(ev.input, ["collab_tool", "collabTool"]);
    if (!collab) continue;
    const keys = agentIdentityKeys(ev.input);
    if (collab === "spawnAgent") {
      for (const k of keys) spawnByKey.set(k, ev.toolId);
    } else {
      pending.push({ toolId: ev.toolId, keys });
    }
  }
  const redirects = new Map<string, string>();
  for (const u of pending) {
    const target = u.keys.map((k) => spawnByKey.get(k)).find((id): id is string => Boolean(id));
    if (target) redirects.set(u.toolId, target);
  }
  return redirects;
}

function collectStatusValues(input: Record<string, unknown>): string[] {
  const values: string[] = [];
  const add = (v: unknown) => { if (typeof v === "string" && v.trim()) values.push(v.trim()); };
  const addRec = (v: unknown) => { const rec = asRecord(v); if (rec) add(rec.status); };
  add(input.status);
  for (const f of ["agent_statuses", "agentStatuses"] as const) {
    const rows = input[f];
    if (Array.isArray(rows)) rows.forEach(addRec);
  }
  for (const f of ["agents_states", "agentsStates"] as const) {
    const states = asRecord(input[f]);
    if (!states) continue;
    add(states.status);
    for (const st of Object.values(states)) { add(st); addRec(st); }
  }
  return values;
}

function spawnStatus(parentCall: ToolCallEvent | undefined): ThreadSummary["status"] | undefined {
  if (!parentCall) return undefined;
  const values = collectStatusValues(parentCall.input);
  if (values.some((s) => /^(failed|error|system_?error)$/i.test(s))) return "err";
  if (values.some((s) => /^(active|running|in_?progress|executing)$/i.test(s))) return "running";
  if (values.some((s) => /^(pending_?init|pending|idle|not_?loaded|waiting)$/i.test(s))) return "waiting";
  return undefined;
}

function singleReceiverName(input: Record<string, unknown>): string {
  const receivers = input.receiver_agents ?? input.receiverAgents;
  const single = Array.isArray(receivers) && receivers.length === 1 ? asRecord(receivers[0]) : null;
  return single ? pickString(single, ["agent_nickname", "agentNickname", "nickname", "name"]) : "";
}

function spawnLabel(parentCall: ToolCallEvent | undefined): string {
  if (!parentCall) return "subagent";
  const { input } = parentCall;
  const direct = pickString(input, NICKNAME_FIELDS) || singleReceiverName(input);
  if (direct) return direct;
  const id = agentIdentityKeys(input)[0];
  if (id) return `Agent ${id.length > 8 ? id.slice(-8) : id}`;
  return pickString(input, ["description", "prompt"]) || parentCall.displayName || "subagent";
}

function spawnMessage(
  parentCall: ToolCallEvent | undefined,
  childEvents: ConversationEvent[],
  resultById: Map<string, ToolResultEvent>,
  runStartMs: number | null,
  fallbackId?: string
): Message {
  const threadId = parentCall?.toolId || fallbackId || nextEvt("spawn");
  const start = childEvents.find((ev) => ev.kind === "session_start");
  const childSpeaker = start ? (start.model ? `Agent · ${start.model}` : "Agent") : undefined;
  const childMessages = eventsToMessages(childEvents, resultById, childSpeaker, start?.model, runStartMs);
  const hasErr = childMessages.some((m) => m.type === "error" || (m.type === "tool" && (m.error || m.status === "err")));
  return {
    type: "spawn",
    evt: parentCall?.toolId || threadId,
    thread: {
      id: threadId,
      label: spawnLabel(parentCall),
      kind: "llm",
      spawnLabel: "subagent",
      summary: { turns: 1, tools: childMessages.filter((m) => m.type === "tool").length, status: hasErr ? "err" : (spawnStatus(parentCall) ?? "ok") },
      turns: [{ id: `${threadId}-t0`, messages: childMessages }],
    },
  };
}

function isNonSpawnCollab(ev: ConversationEvent): boolean {
  if (ev.kind !== "tool_call") return false;
  const collab = pickString(ev.input, ["collab_tool", "collabTool"]);
  return Boolean(collab && collab !== "spawnAgent");
}

function partitionBySpawn(events: ConversationEvent[]): { main: ConversationEvent[]; childGroups: Map<string, ConversationEvent[]> } {
  const redirects = buildCollabRedirects(events);
  const main: ConversationEvent[] = [];
  const childGroups = new Map<string, ConversationEvent[]>();
  for (const ev of events) {
    const raw = ev.parentToolUseId;
    const parentId = raw ? (redirects.get(raw) ?? raw) : undefined;
    if (!parentId) { main.push(ev); continue; }
    const group = childGroups.get(parentId) ?? [];
    group.push(ev);
    childGroups.set(parentId, group);
  }
  return { main, childGroups };
}

function groupBySpawn(
  events: ConversationEvent[],
  resultById: Map<string, ToolResultEvent>,
  speaker: string | undefined,
  model: string | undefined,
  runStartMs: number | null
): Message[] {
  const { main, childGroups } = partitionBySpawn(events);
  if (childGroups.size === 0) return eventsToMessages(main, resultById, speaker, model, runStartMs);
  const out: Message[] = [];
  const spawned = new Set<string>();
  for (const ev of main) {
    if (isNonSpawnCollab(ev)) continue;
    const childEvents = ev.kind === "tool_call" ? childGroups.get(ev.toolId) : undefined;
    if (ev.kind === "tool_call" && childEvents) {
      out.push(spawnMessage(ev, childEvents, resultById, runStartMs));
      spawned.add(ev.toolId);
    } else {
      out.push(...eventsToMessages([ev], resultById, speaker, model, runStartMs));
    }
  }
  for (const [parentId, childEvents] of childGroups) {
    if (!spawned.has(parentId)) out.push(spawnMessage(undefined, childEvents, resultById, runStartMs, parentId));
  }
  return out;
}

function stableStringify(v: unknown): string {
  if (v === null || typeof v !== "object") return JSON.stringify(v);
  if (Array.isArray(v)) return "[" + v.map(stableStringify).join(",") + "]";
  const obj = v as Record<string, unknown>;
  return "{" + Object.keys(obj).sort().map((k) => JSON.stringify(k) + ":" + stableStringify(obj[k])).join(",") + "}";
}

function canonicalJson(s: string): string | null {
  const t = s.trim();
  if (t[0] !== "{" && t[0] !== "[") return null;
  try { return stableStringify(JSON.parse(t)); } catch { return null; }
}

function appendStepResult(turns: Turn[], exec: StepExecution, execId: string): Turn[] {
  const output = (exec.output ?? "").trim();
  const body = output || (exec.handoff ?? "").trim();
  if (!body) return turns;
  const bodyCanon = canonicalJson(body);
  const isDup = (m: Message): boolean =>
    m.type === "agent" && typeof m.prose === "string" &&
    (m.prose.trim() === body || (bodyCanon !== null && canonicalJson(m.prose) === bodyCanon));
  const deduped = exec.step_type === "execute"
    ? turns
    : turns.map((t) => ({ ...t, messages: t.messages.filter((m) => !isDup(m)) })).filter((t) => t.messages.length > 0);
  const results: ResultMessage[] = [{ evt: `${execId}-output`, type: "result", label: output ? "output" : "handoff", body }];
  const meta = structuredInferenceMeta(exec);
  if (meta !== null && meta !== undefined) results.push({ evt: `${execId}-meta`, type: "result", label: "meta", body: JSON.stringify(meta) });
  const last = deduped.at(-1);
  return last
    ? [...deduped.slice(0, -1), { ...last, messages: [...last.messages, ...results] }]
    : [{ id: `${execId}-result`, messages: results }];
}

function executionSystemMessage(exec: StepExecution, runStartMs: number | null): Message | null {
  const prompt = executionPrompt(exec)?.trim();
  const body = prompt || formatStateInput(executionStructuredInference(exec)?.state).trim();
  if (!body) return null;
  const firstLine = body.split("\n").map((l) => l.trim()).find((l) => l.length > 0) ?? body;
  const execId = exec.id ?? "exec";
  return {
    evt: `${execId}-prompt`,
    type: "system",
    ...timing(exec.started_at, runStartMs),
    label: prompt ? "System" : "State",
    text: firstLine.length > 140 ? firstLine.slice(0, 139).trimEnd() + "…" : firstLine,
    body,
  };
}

function eventsToTurns(events: ConversationEvent[], exec: StepExecution, runStartMs: number | null): Turn[] {
  const resultById = indexToolResults(events);
  const start = events.find((ev) => ev.kind === "session_start");
  const model = exec.model_used ?? start?.model;
  const speaker = start ? (start.model ? `Agent · ${start.model}` : "Agent") : undefined;
  const sys = executionSystemMessage(exec, runStartMs);
  const messages = [...(sys ? [sys] : []), ...groupBySpawn(events, resultById, speaker, model, runStartMs)];
  if (exec.step_type === "execute") {
    for (const m of messages) if (m.type === "agent") m.proseFormat = "plain";
  }
  return [{ id: `${exec.id ?? "exec"}-t0`, messages }];
}

function statusFor(exec: StepExecution, turns: Turn[]): NonNullable<ThreadSummary["status"]> {
  if (exec.status === "in_progress") return "running";
  if (exec.status === "failed") return "err";
  const hasErr = turns.some((t) => t.messages.some((m) => m.type === "error" || (m.type === "tool" && (m.error || m.status === "err"))));
  return hasErr ? "err" : "ok";
}

function buildStepTurns(exec: StepExecution, execId: string, logs: SessionLog[], runStartMs: number | null): Turn[] {
  if (exec.step_type === "finish") {
    return [{ id: `${execId}-t0`, messages: [{ evt: `${execId}-finish`, type: "result", label: "finish", body: exec.output ?? "Task completed by finish step" }] }];
  }
  if (exec.step_type === "wait_children") {
    const wait: WaitMessage = { evt: `${execId}-wait`, type: "wait", ...timing(exec.started_at, runStartMs), ...(execId ? { id: execId } : {}), text: exec.output ?? "Waiting on child tasks", childRunIds: [] };
    return [{ id: `${execId}-t0`, messages: [wait] }];
  }
  const turns = appendStepResult(eventsToTurns(parseSessionLogs(logs), exec, runStartMs), exec, execId);
  for (const turn of turns) stabilizeHistoricMessageKeys(turn.messages, turn.id);
  return turns;
}

function stepExecutionToThread(
  exec: StepExecution,
  logsByExecutionId: Record<string, SessionLog[]>,
  runStartMs: number | null
): Thread {
  const execId = exec.id ?? "";
  const stepKind = stepKindFromStepType(exec.step_type);
  const name = exec.step_name.trim() || "step";
  const dur = typeof exec.duration_ms === "number" ? humanDuration(exec.duration_ms) : undefined;
  const step: ThreadStep = { to: name, kind: stepKind, ...timing(exec.started_at, runStartMs), ...(dur ? { runtime: dur } : {}) };
  const turns = buildStepTurns(exec, execId, logsByExecutionId[execId] ?? [], runStartMs);
  return {
    id: execId || nextEvt("thread"),
    label: name,
    step,
    kind: stepKind,
    summary: {
      turns: turns.length,
      tools: turns.reduce((n, t) => n + t.messages.filter((m) => m.type === "tool").length, 0),
      status: statusFor(exec, turns),
      ...(dur ? { dur } : {}),
    },
    turns,
  };
}

export function runToRun(input: RunInput): Run {
  return { id: input.taskRun.id, threads: runToThreads(input) };
}

export function runToThreads(input: RunInput): Thread[] {
  const { taskRun, stepExecutions, logsByExecutionId } = input;
  const runStartMs =
    ms(taskRun.started_at) ??
    stepExecutions.map((e) => ms(e.started_at)).filter((t): t is number => t !== null).sort((a, b) => a - b).at(0) ??
    null;
  return [...stepExecutions]
    .sort((a, b) => (ms(a.started_at) ?? 0) - (ms(b.started_at) ?? 0))
    .map((exec) => stepExecutionToThread(exec, logsByExecutionId, runStartMs));
}

function chatAgentMessage(
  m: ChatMsg,
  onToggleTool?: (msgId: string | number, toolIndex: number) => void
): AgentMessage {
  const tools: ToolMessage[] = (m.tools ?? []).map((t, ti) =>
    onToggleTool ? { ...t, onToggle: () => { onToggleTool(m.id, ti); } } : t
  );
  const am: AgentMessage = { evt: String(m.id), type: "agent", speaker: m.speaker ?? "Backend", tools };
  if (m.model !== undefined) am.model = m.model;
  if (m.streaming !== undefined) am.streaming = m.streaming;
  if (m.itemId !== undefined) am.itemId = m.itemId;
  if (m.lifecycle !== undefined) am.lifecycle = m.lifecycle;
  if (m.proseFormat !== undefined) am.proseFormat = m.proseFormat;
  if (m.prose !== undefined) am.prose = m.prose;
  return am;
}

export function msgsToThread(
  msgs: ChatMsg[],
  onToggleTool?: (msgId: string | number, toolIndex: number) => void
): Thread {
  const turns: Turn[] = [];
  let cur: Turn | null = null;
  for (const m of msgs) {
    const idStr = String(m.id);
    if (m.role === "user") {
      cur = { id: "t" + idStr, messages: [] };
      turns.push(cur);
      const um: UserMessage = { evt: idStr, type: "user", role: "human", ...(m.text !== undefined ? { text: m.text } : {}) };
      cur.messages.push(um);
    } else {
      if (!cur) { cur = { id: "t" + idStr, messages: [] }; turns.push(cur); }
      cur.messages.push(chatAgentMessage(m, onToggleTool));
    }
  }
  return { id: "chat-thread", turns };
}

export function chatTurnEventsToMessages(events: ConversationEvent[], opts: ChatTurnOptions = {}): Message[] {
  const resultById = opts.resultById ?? indexToolResults(events);
  const msgs = groupBySpawn(events, resultById, opts.assistantLabel ?? "Assistant", undefined, null);
  wireChatToolCollapse(msgs, opts);
  return msgs;
}

export function conversationEventsToThread(events: readonly ConversationEvent[]): Thread {
  const resultById = indexToolResults(events);
  const assistantLabel = events.find((ev) => ev.kind === "session_start")?.model;
  const drafts: { userText: string | null; events: ConversationEvent[] }[] = [];
  let current: { userText: string | null; events: ConversationEvent[] } | null = null;
  for (const ev of events) {
    if (ev.kind === "user_message" && !ev.parentToolUseId) {
      current = { userText: ev.text, events: [] };
      drafts.push(current);
    } else {
      if (!current) { current = { userText: null, events: [] }; drafts.push(current); }
      current.events.push(ev);
    }
  }
  const turns: Turn[] = [];
  drafts.forEach((draft, index) => {
    const turnId = `conversation-turn-${String(index)}`;
    const messages = chatTurnEventsToMessages(draft.events, { ...(assistantLabel !== undefined ? { assistantLabel } : {}), resultById });
    stabilizeHistoricMessageKeys(messages, turnId);
    if (draft.userText !== null) {
      messages.unshift({ evt: `${turnId}-user`, type: "user", role: "human", label: "You", text: draft.userText, textFormat: "markdown" });
    }
    if (messages.length > 0) turns.push({ id: turnId, messages });
  });
  return { id: "historic-conversation-thread", turns };
}

function stabilizeHistoricMessageKeys(messages: Message[], prefix: string): void {
  messages.forEach((message, index) => {
    if (message.type !== "tool" && message.type !== "spawn") {
      message.evt = message.type === "agent" && message.itemId ? `${prefix}-item-${message.itemId}` : `${prefix}-m${String(index)}`;
    }
    if (message.type === "spawn") {
      message.thread.turns.forEach((turn, ti) => {
        stabilizeHistoricMessageKeys(turn.messages, `${prefix}-spawn${String(index)}-${String(ti)}`);
      });
    }
  });
}

function wireChatToolCollapse(msgs: Message[], opts: ChatTurnOptions): void {
  const { onToggleTool, expanded, collapsed } = opts;
  for (const m of msgs) {
    if (m.type === "tool") {
      const id = m.evt;
      m.collapsed = expanded ? !expanded.has(id) : collapsed ? collapsed.has(id) : true;
      if (onToggleTool) m.onToggle = () => { onToggleTool(id); };
    } else if (m.type === "agent" && m.tools) {
      wireChatToolCollapse(m.tools, opts);
    } else if (m.type === "spawn") {
      for (const t of m.thread.turns) wireChatToolCollapse(t.messages, opts);
    }
  }
}
