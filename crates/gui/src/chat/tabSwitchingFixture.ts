import type { ChatMessage } from "../stores/chatStore";
import { at, line, session } from "./chatFixture";

/** One record of the provider's transcript, and how the chat shows it. */
export interface Row {
  event: string;
  message: ChatMessage;
}

/** The provider's side of one chat: what it recorded, never what the store holds. */
export interface Provider {
  rows: Row[];
  revision: number;
  openTools: string[];
  /** A reply still streaming live, which the provider has not recorded yet. */
  streaming: string | null;
}

/** Rows as the transcript shows them: a tool's result belongs to its call. */
export const view = (messages: readonly ChatMessage[]) =>
  messages.flatMap((row) => {
    if (row.kind === "user") return [`user ${row.text}`];
    if (row.kind === "assistant")
      return [`assistant ${String(row.itemId)} ${row.text}`];
    if (row.kind !== "tool_call") return [];
    const results = messages.flatMap((other) =>
      other.kind === "tool_result" && other.toolId === row.toolId
        ? [other.result]
        : []
    );
    return [["tool", row.toolId, ...results].join(" ")];
  });
export const shown = (id: string) => {
  const { messages, providerReplay } = session(id);
  const history =
    providerReplay?.kind === "loaded" ? providerReplay.history : undefined;
  return view(history?.messages ?? messages);
};
export const recorded = (provider: Provider) =>
  view(provider.rows.map((row) => row.message));
/** A reply or tool call that will not change any more. */
export const finished = (row: string) => /full reply$| done$/.test(row);
/** Identity of a row whatever its state, so a finished reply is the same row. */
export const identity = (row: string) => row.split(" ").slice(0, 2).join(" ");

export function userRow(n: number, name: string): Row {
  return {
    event: line(n, "turn_input", {
      thread_id: "conv",
      content: name,
      provenance: "human",
    }),
    message: { kind: "user", text: name, timestamp: at(1) },
  };
}
export function callRow(n: number, toolId: string): Row {
  return {
    event: line(n, "tool_call", {
      tool_call_id: toolId,
      name: "Bash",
      input: { command: "pwd" },
    }),
    message: {
      kind: "tool_call",
      toolName: "Bash",
      toolId,
      input: '{"command":"pwd"}',
      timestamp: at(1),
    },
  };
}
export function resultRow(n: number, toolId: string): Row {
  return {
    event: line(n, "tool_output", {
      tool_call_id: toolId,
      output: "done",
      status: "completed",
      content_semantics: "snapshot",
    }),
    message: {
      kind: "tool_result",
      toolId,
      result: "done",
      isError: false,
      timestamp: at(1),
    },
  };
}
export function replyRow(n: number, itemId: string): Row {
  return {
    event: line(
      n,
      "text",
      { text: "full reply", completion_status: "completed" },
      { item_id: itemId }
    ),
    message: {
      kind: "assistant",
      itemId,
      text: "full reply",
      lifecycle: "completed",
      isPartial: false,
      timestamp: at(1),
    },
  };
}
