import { getProjectScopeGeneration } from "../stores/projectSelection";
import { useChatStore } from "../stores/chatStore";
import { commands } from "../bindings";
import { localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import type { ChatMessage, ChatSession, ChatTitleCandidate, TitleCandidateOptions } from "../stores/chatStore";
import { isAutomaticLocalChatLabel } from "../utils/localChatPersistence";

import { commandErrorMessage } from "../utils/localChatCommandError";
const MAX_TITLE_USER_MESSAGES = 3;

export function earlyTitleUserMessages(messages: ChatMessage[], pendingUserMessage?: string | null): string[] {
  const userMessages = messages
    .filter((message): message is Extract<ChatMessage, { kind: "user" }> => message.kind === "user")
    .map((message) => message.text.trim())
    .filter(Boolean);
  const pending = pendingUserMessage?.trim();
  if (pending) {
    userMessages.push(pending);
  }
  return userMessages.slice(0, MAX_TITLE_USER_MESSAGES);
}

/**
 * Convert the active, provider-neutral chat transcript into the text entries
 * consumed by the existing title inference command. Role markers keep the
 * shared command aware of the conversation shape without exposing Claude or
 * Codex wire formats to the UI.
 */
function formatTitleInferenceEntry(message: ChatMessage): string {
  if (
    message.kind === "user" ||
    message.kind === "assistant" ||
    message.kind === "tool_call" ||
    message.kind === "tool_result" ||
    message.kind === "file_edit"
  )
    return formatContent(message);
  if (message.kind === "permission_request" || message.kind === "user_question") return formatRequest(message);
  return formatNotice(message);
}
type Content = Extract<ChatMessage, { kind: "user" | "assistant" | "tool_call" | "tool_result" | "file_edit" }>;
type Request = Extract<ChatMessage, { kind: "permission_request" | "user_question" }>;
function formatContent(message: Content) {
  switch (message.kind) {
    case "user":
      return `User: ${message.text}`;
    case "assistant":
      return `Assistant${message.isPartial ? " (partial)" : ""}: ${message.text}`;
    case "tool_call":
      return `Tool call (${message.toolName}): ${message.input}`;
    case "tool_result":
      return `Tool result${message.isError ? " (error)" : ""}: ${message.result}`;
    case "file_edit":
      return `File edit (${message.status}): ${JSON.stringify(message.changes)}`;
  }
}
function formatRequest(message: Request) {
  switch (message.kind) {
    case "permission_request":
      return `Permission request (${message.toolName}): ${message.message}${message.input ? ` Input: ${message.input}` : ""}`;
    case "user_question":
      return `User question: ${JSON.stringify(message.questions)}${message.inputError ? ` Error: ${message.inputError}` : ""}`;
  }
}
function formatNotice(message: Exclude<ChatMessage, Content | Request>) {
  switch (message.kind) {
    case "session_start":
      return `Session started (${message.model})`;
    case "warning":
      return `Warning: ${message.message}`;
    case "task_notification":
      return `Task notification: ${message.message}`;
    case "session_end":
      return `Session ended after ${String(message.numTurns)} turns (${String(message.durationMs)}ms, ${String(message.costUsd)} USD)`;
    case "error":
      return `Error: ${message.message}`;
    case "gate_evaluation":
      return `Gate evaluation: attempt ${String(message.attempt)}`;
    case "background_outcome":
      return `Background ${message.workKind} ${message.status}: ${message.description ?? message.workId}`;
  }
}

function hasTitleInferenceContent(entry: string): boolean {
  const separator = entry.indexOf(": ");
  return entry.trim().length > separator + 2;
}

export function titleInferenceTranscript(messages: ChatMessage[]): {
  entries: string[];
  userMessageCount: number;
} {
  let userMessageCount = 0;
  const entries = messages.flatMap((message) => {
    if (message.kind === "user") {
      userMessageCount += 1;
    }
    const entry = formatTitleInferenceEntry(message);
    return hasTitleInferenceContent(entry) ? [entry] : [];
  });
  return { entries, userMessageCount };
}

function shouldInferSessionTitle(session: ChatSession, userMessages: string[]) {
  return (
    !session.discussion &&
    userMessages.length > 0 &&
    userMessages.length <= MAX_TITLE_USER_MESSAGES &&
    !session.title?.trim() &&
    session.titleStatus !== "generated" &&
    session.titleStatus !== "manual" &&
    (session.titleUserMessageCount ?? 0) < userMessages.length &&
    isAutomaticLocalChatLabel(session.label)
  );
}

export function inferSessionTitleInBackground(s: ChatSession, prompt: string | null, dir: string | null) {
  const entries = earlyTitleUserMessages(s.messages, prompt);
  if (!localChatCapabilities(s.harness).inferTitle || !shouldInferSessionTitle(s, entries)) return;
  void infer(s, entries, entries.length, dir, useChatStore.getState().setSessionTitleCandidate).then((error) => {
    if (error) console.warn("Failed to infer local chat session title", error);
  });
}
type Save = (id: string, candidate: ChatTitleCandidate, options?: TitleCandidateOptions) => void;
async function infer(
  s: ChatSession,
  entries: string[],
  count: number,
  dir: string | null,
  save: Save,
  options?: TitleCandidateOptions
) {
  const generation = getProjectScopeGeneration();
  try {
    const result = await commands.inferLocalChatSessionTitle({
      harness: s.harness,
      initial_prompts: entries,
      working_dir: dir,
      ...(s.providerId ? { provider_id: s.providerId } : {})
    });
    if (generation !== getProjectScopeGeneration()) return null;
    if (result.status === "error") return commandErrorMessage(result.error);
    const { title, confidence, sufficient_signal } = result.data;
    save(s.id, { title, confidence, sufficientSignal: sufficient_signal, userMessageCount: count }, options);
    return null;
  } catch (error) {
    return generation === getProjectScopeGeneration() ? commandErrorMessage(error) : null;
  }
}
export async function doRegenerateSessionTitle(s: ChatSession, id: string, save: Save) {
  if (id !== s.id || s.titleStatus === "manual") return null;
  if (s.providerReplay?.kind === "loading_initial") return "Chat history is still loading. Try again in a moment.";
  const { entries, userMessageCount } = titleInferenceTranscript(s.messages);
  if (!entries.length) return "Add a message before regenerating the chat title.";
  return infer(s, entries, userMessageCount, s.projectPath ?? null, save, {
    replaceGenerated: true,
    expectedMessageCount: s.messages.length,
    ...(s.updatedAt ? { expectedUpdatedAt: s.updatedAt } : {})
  });
}
