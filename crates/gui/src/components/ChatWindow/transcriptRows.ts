import type { Message, Thread } from "../thread/types";

/** A transcript item: a thread of message rows, or a single row of its own. */
export type TranscriptItem =
  | { kind: "thread"; thread: Thread }
  | { kind: "permission" | "user_question" };

/** Rows from `start` up to `end`; an infinite end keeps new rows visible. */
export interface RowRange {
  start: number;
  end: number;
}

function rowsIn(thread: Thread) {
  return thread.turns.reduce((count, turn) => count + turn.messages.length, 0);
}

export function countRows(items: readonly TranscriptItem[]) {
  return items.reduce(
    (count, item) => count + (item.kind === "thread" ? rowsIn(item.thread) : 1),
    0
  );
}

function hasKey(message: Message, key: string): boolean {
  if (message.type === "user") return message.historyKey === key;
  if (message.type === "agent")
    return !!message.itemId && `agent:${message.itemId}` === key;
  return (
    message.type === "spawn" &&
    message.thread.turns.some((turn) =>
      turn.messages.some((row) => hasKey(row, key))
    )
  );
}

/** The row rendered with this `data-history-key`, or -1. */
export function findRow(items: readonly TranscriptItem[], key: string) {
  let row = 0;
  for (const item of items) {
    if (item.kind !== "thread") {
      row++;
      continue;
    }
    for (const turn of item.thread.turns) {
      const at = turn.messages.findIndex((message) => hasKey(message, key));
      if (at >= 0) return row + at;
      row += turn.messages.length;
    }
  }
  return -1;
}

/** Consecutive tool calls render as one group, so a cut never splits them. */
function splitsTools(messages: Message[], at: number) {
  return (
    at > 0 && messages[at - 1]?.type === "tool" && messages[at]?.type === "tool"
  );
}

function sliceMessages(messages: Message[], from: number, to: number) {
  let start = Math.max(0, from);
  let end = Math.min(messages.length, to);
  if (start >= end) return [];
  while (splitsTools(messages, start)) start--;
  while (splitsTools(messages, end)) end++;
  return start === 0 && end === messages.length
    ? messages
    : messages.slice(start, end);
}

function sliceThread(thread: Thread, from: number, to: number): Thread {
  let row = 0;
  const turns = thread.turns.flatMap((turn) => {
    const messages = sliceMessages(turn.messages, from - row, to - row);
    row += turn.messages.length;
    if (messages.length === 0) return [];
    return [messages === turn.messages ? turn : { ...turn, messages }];
  });
  return { ...thread, turns };
}

/** The items in `range`. Uncut turns keep their identity, so they do not render again. */
export function sliceRows<T extends TranscriptItem>(
  items: readonly T[],
  { start, end }: RowRange
): T[] {
  let row = 0;
  return items.flatMap((item) => {
    const from = start - row;
    const to = end - row;
    const count = item.kind === "thread" ? rowsIn(item.thread) : 1;
    row += count;
    if (from >= count || to <= 0) return [];
    if (item.kind !== "thread" || (from <= 0 && to >= count)) return [item];
    return [{ ...item, thread: sliceThread(item.thread, from, to) }];
  });
}
