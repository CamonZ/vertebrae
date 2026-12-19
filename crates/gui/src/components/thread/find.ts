import { createContext, useContext } from "react";
import type { Message, Thread } from "./types";

export const ThreadFindContext = createContext("");

export function useThreadFindQuery(): string {
  return useContext(ThreadFindContext);
}

export function normalizeFindQuery(query: string): string {
  return query.trim().toLowerCase();
}

function text(value: unknown): string {
  if (typeof value === "string") return value;
  if (value == null || typeof value === "boolean") return "";
  if (typeof value === "number") return String(value);
  if (typeof value === "object" && "$$typeof" in value) return "";
  try { return JSON.stringify(value); } catch { return ""; }
}

export function messageSearchText(message: Message): string {
  switch (message.type) {
    case "user":
    case "system":
      return [message.label, message.text].map(text).join("\n");
    case "agent":
      return [message.speaker, message.prose, ...(message.tools ?? []).map(messageSearchText)].map(text).join("\n");
    case "tool":
      return [message.name, message.cmd, message.args, message.summary, message.rawInput ?? message.activityInput?.input, message.recordedResult ?? message.body].map(text).join("\n");
    case "wait":
      return text(message.text);
    case "error":
      return [message.title, message.sub].map(text).join("\n");
    case "result":
      return [message.label, message.body].map(text).join("\n");
    case "activity":
      return `${message.label}\n${message.text}`;
    case "gate_evaluation":
      return text(message.verdict);
    case "resolution_submission":
      return `${message.artifact}\n${text(message.values)}`;
    case "spawn":
      return [message.thread.label, message.thread.spawnLabel].map(text).join("\n");
  }
}

export function messageMatches(message: Message, query: string): boolean {
  if (!query) return false;
  if (messageSearchText(message).toLowerCase().includes(query)) return true;
  return message.type === "spawn" && threadMatches(message.thread, query);
}

const threadMatchCache = new WeakMap<Thread, Map<string, boolean>>();

export function threadMatches(thread: Thread, query: string): boolean {
  if (!query) return false;
  let byQuery = threadMatchCache.get(thread);
  const cached = byQuery?.get(query);
  if (cached !== undefined) return cached;
  const label = [thread.label, thread.step?.to].map(text).join("\n");
  const matches =
    label.toLowerCase().includes(query) ||
    thread.turns.some((turn) => turn.messages.some((m) => messageMatches(m, query)));
  if (!byQuery) { byQuery = new Map(); threadMatchCache.set(thread, byQuery); }
  byQuery.set(query, matches);
  return matches;
}
