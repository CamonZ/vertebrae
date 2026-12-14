import type { SessionLog } from "../bindings";
import { parseSessionLogs } from "../types/conversation";

/** One harness event of a scripted stream, in sequence order. */
export interface ScriptEvent {
  type: string;
  data: Record<string, unknown>;
  turn?: string;
  item?: string;
}

/**
 * Acceptance time of the event at `sequence`, with microseconds so ordering
 * never relies on millisecond ties.
 */
export const acceptedAt = (sequence: number) =>
  `2026-12-13T10:00:00.${String(sequence).padStart(6, "0")}Z`;

const itemKey = (event: ScriptEvent, sequence: number) => {
  const tool = event.data.tool_call_id;
  if (typeof tool === "string") return `tool:${tool}`;
  return event.item ? `item:${event.item}` : `event:${String(sequence)}`;
};

/** Stored rows for a scripted stream, as Sacrum persists them: each row is
 * accepted at its sequence and carries its item's first acceptance time.
 * Pass `legacy` / `createdAt` to simulate skewed or pre-`item_started_at` rows.
 */
export interface ScriptRowOptions {
  legacy?: boolean;
  createdAt?: (sequence: number) => string;
}

export function scriptLogs(
  events: readonly ScriptEvent[],
  options?: ScriptRowOptions
): SessionLog[] {
  return scriptRows(events, options).map(({ log }) => log);
}

function buildCorrelation(event: ScriptEvent) {
  const correlation = {
    ...(event.turn ? { turn_id: event.turn } : {}),
    ...(event.item ? { item_id: event.item } : {}),
  };
  return Object.keys(correlation).length ? { correlation } : {};
}

/** Each scripted event beside its stored row. */
export function scriptRows(
  events: readonly ScriptEvent[],
  options?: ScriptRowOptions
) {
  const starts = new Map<string, string>();
  const legacy = options?.legacy === true;
  const createdAt = options?.createdAt ?? acceptedAt;
  return events.map((event, index) => {
    const sequence = index + 1;
    const key = itemKey(event, sequence);
    const started = starts.get(key) ?? acceptedAt(sequence);
    starts.set(key, started);
    const log: SessionLog = {
      id: `row-${String(sequence)}`,
      step_execution_id: "exec",
      format: "harness",
      created_at: createdAt(sequence),
      ...(legacy ? {} : { item_started_at: started }),
      content: JSON.stringify({
        version: 1,
        event_id: `event-${String(sequence)}`,
        stream_id: "root",
        sequence,
        semantics: event.type === "text" ? "delta" : "snapshot",
        ...buildCorrelation(event),
        type: event.type,
        data: event.data,
      }),
    };
    return { event, log };
  });
}

type ParsedEvent = ReturnType<typeof parseSessionLogs>[number];

function describe(event: ParsedEvent): string {
  if (event.kind === "tool_call")
    return `call ${event.toolId} ${JSON.stringify(event.input)}`;
  if (event.kind === "tool_result") return `result ${event.toolUseId}`;
  if (event.kind === "assistant_message" || event.kind === "user_message")
    return `${event.kind} ${event.text}`;
  if (event.kind === "background_work")
    return `work ${event.update.workId} ${event.update.status}`;
  return event.kind;
}

/** What the trace shows, one entry per parsed event, in display order. */
export function rendered(logs: readonly SessionLog[]): string[] {
  return parseSessionLogs([...logs]).map(describe);
}

/** Display order of the tools: the first time each id appears. */
export const toolOrder = (shown: readonly string[]) => [
  ...new Set(
    shown.flatMap((line) =>
      line.startsWith("call ") ? [line.split(" ")[1] ?? ""] : []
    )
  ),
];
