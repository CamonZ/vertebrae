import { pendingAcpHistory } from "../utils/acpTranscriptPersistence";
import { localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import { loadMainChatWorktree } from "../utils/chatAssociation/defaultWorktree";
import { getProjectScopeGeneration } from "../stores/projectScopedStores";
import { flushPendingLocalChatText } from "../utils/localChatTextBatch";
import { useCallback, useState } from "react";
import { commands } from "../bindings";
import type {
  LocalChatSessionInitEvent,
  LocalChatSessionUsageEvent,
  LocalChatTextEvent,
  LocalChatToolCallEvent,
  LocalChatToolResultEvent,
  LocalChatFileChangeEvent,
  PermissionRequestEvent,
  LocalChatSessionEndEvent,
  LocalChatSessionErrorEvent,
  LocalChatSessionWarningEvent,
  LocalChatCompactionEvent,
  LocalChatSessionError,
  LocalChatTurnSettings,
  Result,
} from "../bindings";
import {
  getLocalChatLifecycle,
  isLocalChatLifecycleBusy,
  useChatStore,
} from "../stores/chatStore";
import type {
  ChatSession,
  ChatMessage,
  ChatTitleCandidate,
  TitleCandidateOptions,
  ChatCompactionSummary,
  LocalChatLifecycle,
} from "../stores/chatStore";
import {
  DEFAULT_LOCAL_CHAT_HARNESS,
  isAutomaticLocalChatLabel,
} from "../utils/localChatPersistence";
import {
  associationRecordingTarget,
  forgetRecordingTarget,
  noteRecordingTarget,
} from "./useChatAssociation";
import { gateChatAcceptsSubmission } from "../utils/gateChat";
import { resolveContextWindow } from "../utils/modelContextWindow";

const MAX_TITLE_USER_MESSAGES = 3;

export function isCodexChatCommand(
  session: ChatSession | null,
  content: string
): boolean {
  return (
    session?.harness === "codex" &&
    ["/compact", "/clear"].includes(content.trim())
  );
}

export async function dispatchCodexChatCommand(
  sessionId: string,
  content: string
): Promise<boolean> {
  const store = useChatStore.getState();
  const session = store.sessions[sessionId];
  if (!isCodexChatCommand(session ?? null, content)) return false;
  const feedback = (text: string) =>
    useChatStore.getState().addMessage(sessionId, {
      kind: "error",
      message: text,
      timestamp: new Date().toISOString(),
    });
  if (
    isLocalChatLifecycleBusy(getLocalChatLifecycle(session)) ||
    session.compactionActive ||
    !!session.queuedMessages?.length ||
    session.messages.some(
      (message) =>
        message.kind === "user_question" && message.status === "pending"
    )
  ) {
    feedback("Wait until the conversation is idle before using this command.");
    return true;
  }
  const generation = getProjectScopeGeneration();
  const backendId = session.backendSessionId;
  if (content.trim() === "/compact" && !backendId) {
    feedback("Start the Codex conversation before compacting it.");
    return true;
  }
  store.setSessionLifecycle(
    sessionId,
    content.trim() === "/compact" ? "compacting" : "closing"
  );
  const current = () =>
    useChatStore.getState().sessions[sessionId]?.backendSessionId === backendId;
  try {
    if (content.trim() === "/clear") {
      const mainWorktree = await loadMainChatWorktree(session.projectPath);
      if (!current()) return true;
      if (backendId) {
        const result = await commands.closeLocalChatSession(backendId);
        if (result.status === "error") throw result.error;
      }
      if (current()) {
        store.setBackendSessionId(sessionId, null);
        store.setSessionLifecycle(sessionId, "idle");
        if (generation === getProjectScopeGeneration()) {
          store.clearConversation(sessionId, mainWorktree);
        }
      }
    } else {
      store.setSessionCompaction(sessionId, true);
      const result = await commands.compactLocalChatSession(backendId!);
      if (result.status === "error") throw result.error;
    }
  } catch (error) {
    if (current()) {
      feedback(commandErrorMessage(error));
      if (commandErrorKind(error) === "CompactionFailed") {
        // The adapter releases a failed compaction session; the next prompt resumes it.
        store.setBackendSessionId(sessionId, null);
        store.setSessionLifecycle(
          sessionId,
          "error",
          commandErrorMessage(error)
        );
      }
    }
  } finally {
    if (current()) {
      store.setSessionCompaction(sessionId, false);
      store.setSessionLifecycle(sessionId, "idle");
    }
  }
  return true;
}

// --- Extracted event handlers (pure functions, testable without hooks) ---

function commandErrorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  if (typeof error === "object" && error !== null) {
    if ("message" in error && typeof error.message === "string") {
      return error.message;
    }
    const [key, value] = Object.entries(error)[0] ?? [];
    if (typeof value === "string") return value;
    if (key) return key;
  }
  return "Local chat session failed";
}

function commandErrorKind(error: unknown): string | null {
  if (typeof error !== "object" || error === null) return null;
  return Object.keys(error)[0] ?? null;
}

function isSessionNotFoundError(error: unknown): boolean {
  return commandErrorKind(error) === "SessionNotFound";
}

function earlyTitleUserMessages(
  messages: ChatMessage[],
  pendingUserMessage?: string | null
): string[] {
  const userMessages = messages
    .filter(
      (message): message is Extract<ChatMessage, { kind: "user" }> =>
        message.kind === "user"
    )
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
    case "permission_request":
      return `Permission request (${message.toolName}): ${message.message}${
        message.input ? ` Input: ${message.input}` : ""
      }`;
    case "user_question":
      return `User question: ${JSON.stringify(message.questions)}${
        message.inputError ? ` Error: ${message.inputError}` : ""
      }`;
    case "session_start":
      return `Session started (${message.model})`;
    case "warning":
      return `Warning: ${message.message}`;
    case "task_notification":
      return `Task notification: ${message.message}`;
    case "session_end":
      return `Session ended after ${message.numTurns} turns (${message.durationMs}ms, ${message.costUsd} USD)`;
    case "error":
      return `Error: ${message.message}`;
    case "gate_evaluation":
      return `Gate evaluation: attempt ${message.attempt}`;
    case "background_outcome":
      return `Background ${message.workKind} ${message.status}: ${
        message.description ?? message.workId
      }`;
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

function inferSessionTitleInBackground(
  session: ChatSession,
  sessionId: string,
  userMessages: string[],
  workingDir: string | null,
  setSessionTitleCandidate?: (
    sessionId: string,
    candidate: ChatTitleCandidate
  ) => void
) {
  if (
    !localChatCapabilities(session.harness).inferTitle ||
    !setSessionTitleCandidate ||
    !shouldInferSessionTitle(session, userMessages)
  ) {
    return;
  }

  const userMessageCount = userMessages.length;

  void commands
    .inferLocalChatSessionTitle({
      harness: session.harness ?? DEFAULT_LOCAL_CHAT_HARNESS,
      initial_prompts: userMessages,
      working_dir: workingDir,
      ...(session.providerId ? { provider_id: session.providerId } : {}),
    })
    .then((result) => {
      if (result.status === "ok") {
        setSessionTitleCandidate(sessionId, {
          title: result.data.title,
          confidence: result.data.confidence,
          sufficientSignal: result.data.sufficient_signal,
          userMessageCount,
        });
      } else {
        console.warn(
          "Failed to infer local chat session title",
          commandErrorMessage(result.error)
        );
      }
    })
    .catch((error) => {
      console.warn("Failed to infer local chat session title", error);
    });
}

export async function doRegenerateSessionTitle(
  session: ChatSession,
  sessionId: string,
  setSessionTitleCandidate: (
    sessionId: string,
    candidate: ChatTitleCandidate,
    options?: TitleCandidateOptions
  ) => void
): Promise<string | null> {
  if (session.titleStatus === "manual") return null;
  if (session.providerReplay?.loading === "initial") {
    return "Chat history is still loading. Try again in a moment.";
  }

  const transcript = titleInferenceTranscript(session.messages);
  if (transcript.entries.length === 0) {
    return "Add a message before regenerating the chat title.";
  }

  try {
    const result = await commands.inferLocalChatSessionTitle({
      harness: session.harness ?? DEFAULT_LOCAL_CHAT_HARNESS,
      initial_prompts: transcript.entries,
      working_dir: session.projectPath ?? null,
      ...(session.providerId ? { provider_id: session.providerId } : {}),
    });
    if (result.status === "error") {
      return commandErrorMessage(result.error);
    }

    const candidateOptions: TitleCandidateOptions = {
      replaceGenerated: true,
      expectedMessageCount: session.messages.length,
    };
    if (session.updatedAt) {
      candidateOptions.expectedUpdatedAt = session.updatedAt;
    }
    setSessionTitleCandidate(
      sessionId,
      {
        title: result.data.title,
        confidence: result.data.confidence,
        sufficientSignal: result.data.sufficient_signal,
        userMessageCount: transcript.userMessageCount,
      },
      candidateOptions
    );
    return null;
  } catch (error) {
    return commandErrorMessage(error);
  }
}

export function handleInitEvent(
  payload: LocalChatSessionInitEvent,
  backendSessionId: string | null,
  sessionId: string,
  setProviderResumeId: (sessionId: string, providerResumeId: string) => void,
  setSessionModel: (sessionId: string, model: string) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  if (payload.provider_resume_id) {
    setProviderResumeId(sessionId, payload.provider_resume_id);
  }
  if (payload.model) {
    setSessionModel(sessionId, payload.model);
  }
}

// Usage events carry current request input-context tokens (input + cache read
// + cache creation). Frontend lookup table wins for per-model maxes; see
// modelContextWindow.ts.
export function handleUsageEvent(
  payload: LocalChatSessionUsageEvent,
  backendSessionId: string | null,
  sessionId: string,
  setSessionUsage: (
    sessionId: string,
    model: string,
    usage: { used: number; max: number },
    threadTotalTokens?: number
  ) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  const max = resolveContextWindow(payload.model, payload.context_window);
  if (max && max > 0) {
    const usage = {
      used: payload.context_tokens,
      max,
    };
    if (payload.thread_total_tokens === undefined) {
      setSessionUsage(sessionId, payload.model, usage);
    } else {
      setSessionUsage(
        sessionId,
        payload.model,
        usage,
        payload.thread_total_tokens
      );
    }
  }
}

export function handleTextEvent(
  payload: LocalChatTextEvent,
  backendSessionId: string | null,
  sessionId: string,
  updateLastAssistantMessage: (
    sessionId: string,
    text: string,
    itemId?: string | null,
    turnId?: string | null
  ) => void,
  finalizeLastAssistantMessage: (sessionId: string, text: string) => void,
  addMessage?: (sessionId: string, msg: ChatMessage) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  const parentToolUseId = payload.parent_tool_use_id ?? undefined;
  const itemId = payload.item_id ?? undefined;
  const turnId = payload.turn_id ?? undefined;
  if (itemId) {
    addMessage?.(sessionId, {
      kind: "assistant",
      text: payload.text,
      timestamp: new Date().toISOString(),
      isPartial: payload.is_partial,
      lifecycle: payload.is_partial
        ? "streaming"
        : payload.completion_status && payload.completion_status !== "completed"
          ? "interrupted"
          : "completed",
      itemId,
      ...(turnId ? { turnId } : {}),
      ...(parentToolUseId ? { parentToolUseId } : {}),
    });
    return;
  }
  if (parentToolUseId) {
    addMessage?.(sessionId, {
      kind: "assistant",
      text: payload.text,
      timestamp: new Date().toISOString(),
      isPartial: payload.is_partial,
      ...(turnId ? { turnId } : {}),
      parentToolUseId,
    });
    return;
  }
  if (payload.is_partial) {
    if (turnId) {
      updateLastAssistantMessage(sessionId, payload.text, null, turnId);
    } else {
      updateLastAssistantMessage(sessionId, payload.text);
    }
  } else {
    finalizeLastAssistantMessage(sessionId, payload.text);
  }
}

export function handleToolCallEvent(
  payload: LocalChatToolCallEvent,
  backendSessionId: string | null,
  sessionId: string,
  addMessage: (sessionId: string, msg: ChatMessage) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  addMessage(sessionId, {
    kind: "tool_call",
    toolName: payload.tool_name,
    ...(payload.summary ? { summary: payload.summary } : {}),
    toolId: payload.tool_id,
    input: payload.input,
    timestamp: new Date().toISOString(),
    parentToolUseId: payload.parent_tool_use_id ?? undefined,
  });
}

export function handleToolResultEvent(
  payload: LocalChatToolResultEvent,
  backendSessionId: string | null,
  sessionId: string,
  addMessage: (sessionId: string, msg: ChatMessage) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  addMessage(sessionId, {
    kind: "tool_result",
    toolId: payload.tool_id,
    result: payload.result,
    isError: payload.is_error,
    timestamp: new Date().toISOString(),
    parentToolUseId: payload.parent_tool_use_id ?? undefined,
  });
}

export function handleFileChangeEvent(
  payload: LocalChatFileChangeEvent,
  backendSessionId: string | null,
  sessionId: string,
  addMessage: (sessionId: string, msg: ChatMessage) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  addMessage(sessionId, {
    kind: "file_edit",
    toolId: payload.tool_id,
    status: payload.status,
    changes: payload.changes.map((change) => ({
      path: change.path,
      kind: change.kind,
      ...(change.diff !== null ? { diff: change.diff } : {}),
    })),
    timestamp: new Date().toISOString(),
    parentToolUseId: payload.parent_tool_use_id ?? undefined,
  });
}

export function handleSacrumPermissionRequestEvent(
  payload: PermissionRequestEvent,
  backendSessionId: string | null,
  sessionId: string,
  addMessage: (sessionId: string, msg: ChatMessage) => void
) {
  if (payload.session_id !== backendSessionId) return;
  if (payload.tool_name === "AskUserQuestion") {
    const originalQuestions =
      payload.input &&
      typeof payload.input === "object" &&
      !Array.isArray(payload.input) &&
      "questions" in payload.input
        ? (payload.input.questions ?? [])
        : [];
    addMessage(sessionId, {
      kind: "user_question",
      requestId: payload.request_id,
      toolUseId: payload.tool_use_id,
      questions: payload.questions ?? [],
      originalQuestions,
      ...(payload.question_presentation ? { presentation: payload.question_presentation } : {}),
      inputError:
        payload.input_error ??
        (payload.questions
          ? undefined
          : "AskUserQuestion payload could not be parsed"),
      status: "pending",
      timestamp: new Date().toISOString(),
    });
    return;
  }
  addMessage(sessionId, {
    kind: "permission_request",
    requestId: payload.request_id,
    toolName: payload.tool_name,
    message: payload.message ?? `${payload.tool_name} needs approval`,
    input: JSON.stringify(payload.input, null, 2),
    timestamp: new Date().toISOString(),
  });
}

export function handleEndEvent(
  payload: LocalChatSessionEndEvent,
  backendSessionId: string | null,
  sessionId: string,
  setSessionLifecycle: (
    sessionId: string,
    lifecycle: LocalChatLifecycle,
    errorMessage?: string | null
  ) => void,
  clearStreamingAssistant: (
    sessionId: string,
    commitToMessages?: boolean
  ) => void,
  interruptStreamingAssistant?: (
    sessionId: string,
    turnId?: string | null,
    itemId?: string | null
  ) => void,
  completeAssistantMessage?: (
    sessionId: string,
    turnId?: string | null,
    itemId?: string | null,
    text?: string | null
  ) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  // Session-end modelUsage is a session summary, not the per-turn request
  // input-context value that drives the badge.
  const isInterrupted =
    payload.completion_status !== undefined
      ? payload.completion_status !== "completed"
      : payload.is_error;
  if (isInterrupted && interruptStreamingAssistant) {
    interruptStreamingAssistant(sessionId, payload.turn_id, payload.item_id);
  } else {
    if (!isInterrupted) {
      completeAssistantMessage?.(
        sessionId,
        payload.turn_id,
        payload.item_id,
        payload.result || null
      );
    }
    clearStreamingAssistant(sessionId, true);
  }
  if (payload.is_error || isInterrupted) {
    setSessionLifecycle(
      sessionId,
      "error",
      payload.result || "Local chat session ended with an error"
    );
    return;
  }
  setSessionLifecycle(sessionId, "idle");
}

export function handleErrorEvent(
  payload: LocalChatSessionErrorEvent,
  backendSessionId: string | null,
  sessionId: string,
  addMessage: (sessionId: string, msg: ChatMessage) => void,
  setSessionLifecycle: (
    sessionId: string,
    lifecycle: LocalChatLifecycle,
    errorMessage?: string | null
  ) => void,
  clearStreamingAssistant: (
    sessionId: string,
    commitToMessages?: boolean
  ) => void,
  setBackendSessionId: (sessionId: string, backendId: string | null) => void,
  setBackendSessionIdRef?: (backendId: string | null) => void,
  interruptStreamingAssistant?: (
    sessionId: string,
    turnId?: string | null,
    itemId?: string | null
  ) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  if (interruptStreamingAssistant) {
    interruptStreamingAssistant(sessionId, payload.turn_id, payload.item_id);
  } else {
    clearStreamingAssistant(sessionId, true);
  }
  setBackendSessionId(sessionId, null);
  setBackendSessionIdRef?.(null);
  setSessionLifecycle(sessionId, "error", payload.error);
  addMessage(sessionId, {
    kind: "error",
    message: payload.error,
    timestamp: new Date().toISOString(),
  });
}

export function handleWarningEvent(
  payload: LocalChatSessionWarningEvent,
  backendSessionId: string | null,
  sessionId: string,
  addMessage: (sessionId: string, msg: ChatMessage) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  addMessage(sessionId, {
    kind: "warning",
    message: payload.warning,
    timestamp: new Date().toISOString(),
  });
}

export function handleCompactionEvent(
  payload: LocalChatCompactionEvent,
  backendSessionId: string | null,
  sessionId: string,
  setSessionCompaction: (sessionId: string, active: boolean) => void,
  setCompactionSummary: (
    sessionId: string,
    summary: ChatCompactionSummary | null
  ) => void
) {
  if (payload.backend_session_id !== backendSessionId) return;
  if (payload.state === "completed") {
    setSessionCompaction(sessionId, false);
    setCompactionSummary(sessionId, {
      trigger: payload.trigger ?? null,
      preTokens: payload.pre_tokens ?? null,
    });
    return;
  }
  setSessionCompaction(sessionId, payload.state === "active");
  if (payload.state === "active") setCompactionSummary(sessionId, null);
  if (payload.state === "cleared") setCompactionSummary(sessionId, null);
}

// --- Extracted session lifecycle functions ---

/**
 * Identity probes for the session a lifecycle call started out owning.
 *
 * Every lifecycle call awaits an IPC round trip, during which a Stop or a
 * replacement turn can take the session somewhere else. Writing the result
 * back unconditionally is how a resolved-too-late call resurrects a lifecycle
 * that no longer exists or tears down a session that already moved on.
 */
export interface TurnOwnershipDeps {
  getActiveTurnLocalId?: (id: string) => string | null;
  getBackendSessionId?: (id: string) => string | null;
}

export function currentBackendSessionId(sessionId: string): string | null {
  return useChatStore.getState().sessions[sessionId]?.backendSessionId ?? null;
}

export function currentActiveTurnLocalId(sessionId: string): string | null {
  return (
    useChatStore.getState().sessions[sessionId]?.activeTurn?.localId ?? null
  );
}

function makeStalenessCheck(
  deps: TurnOwnershipDeps,
  sessionId: string | null,
  backendSessionId: string | null,
  expectedActiveTurnLocalId?: string | null,
  allowSettledTurn = false
): () => boolean {
  return () => {
    if (!sessionId) return false;
    if (
      deps.getBackendSessionId &&
      backendSessionId !== null &&
      deps.getBackendSessionId(sessionId) !== backendSessionId
    ) {
      return true;
    }
    if (!expectedActiveTurnLocalId || !deps.getActiveTurnLocalId) return false;
    const currentLocalId = deps.getActiveTurnLocalId(sessionId);
    // A cleared turn retires a create/send reply. Close still owns teardown
    // on the same backend when that turn ends while its IPC is in flight.
    return (
      currentLocalId !== expectedActiveTurnLocalId &&
      !(allowSettledTurn && currentLocalId === null)
    );
  };
}

export async function doStartSession(
  session: ChatSession,
  sessionId: string,
  deps: {
    setBackendSessionId: (id: string, backendId: string | null) => void;
    setBackendSessionIdRef?: (backendId: string | null) => void;
    addMessage: (id: string, msg: ChatMessage) => void;
    setSessionTitleCandidate?: (
      id: string,
      candidate: ChatTitleCandidate
    ) => void;
    setSessionLifecycle: (
      id: string,
      lifecycle: LocalChatLifecycle,
      errorMessage?: string | null
    ) => void;
    beginActiveTurn?: (id: string) => string | null;
    settleActiveTurn?: (id: string, turnId?: string | null) => boolean;
  } & TurnOwnershipDeps,
  userMessage?: string,
  options: { addUserMessage?: boolean } = {}
) {
  const recovery = session.harness === "acp" && pendingAcpHistory(sessionId);
  if (recovery) {
    const generation = getProjectScopeGeneration();
    await recovery;
    const current = useChatStore.getState().sessions[sessionId];
    if (getProjectScopeGeneration() !== generation || !current || current.backendSessionId) return false;
    session = current;
  }
  if (
    session.harness === "acp" &&
    !session.providerResumeId &&
    (session.messages.some((message) => message.kind === "assistant") ||
      (session.messageCount ?? 0) > session.messages.length)
  ) {
    const message = "This ACP conversation has no saved adapter session. Start a new chat to continue.";
    deps.addMessage(sessionId, { kind: "error", message, timestamp: new Date().toISOString() });
    return false;
  }
  const resumeId = session.providerResumeId;
  deps.setSessionLifecycle(sessionId, resumeId ? "resuming" : "starting");
  const activeTurnLocalId = userMessage
    ? (deps.beginActiveTurn?.(sessionId) ?? null)
    : null;

  const backendSessionId = `local-${sessionId}-${Date.now()}`;
  const initialPrompt = userMessage || undefined;
  deps.setBackendSessionId(sessionId, backendSessionId);
  deps.setBackendSessionIdRef?.(backendSessionId);
  const completionIsStale = makeStalenessCheck(
    deps,
    sessionId,
    backendSessionId,
    activeTurnLocalId
  );

  try {
    if (userMessage && options.addUserMessage !== false) {
      deps.addMessage(sessionId, {
        kind: "user",
        text: userMessage,
        timestamp: new Date().toISOString(),
      });
    }

    let workingDir = session.discussion?.worktreePath ?? session.projectPath ?? null;
    if (workingDir === null) {
      const pathResult = await commands.getCurrentProjectPath();
      if (pathResult.status === "ok" && pathResult.data) {
        workingDir = pathResult.data;
      }
    }

    // A resumed conversation switches to the selected model and effort in
    // place; no selection keeps the conversation's own.
    const modelId = session.selectedModelId ?? null;
    const reasoningEffort = session.selectedReasoningEffort ?? null;
    const speedTier = session.selectedSpeedTier ?? null;
    const permissionMode = session.permissionMode ?? "default";
    const personality = session.selectedPersonality ?? null;

    const titleUserMessages = earlyTitleUserMessages(
      session.messages,
      options.addUserMessage === false ? null : initialPrompt
    );
    if (titleUserMessages.length > 0) {
      inferSessionTitleInBackground(
        session,
        sessionId,
        titleUserMessages,
        workingDir,
        deps.setSessionTitleCandidate
      );
    }

    const { worktreePath: recordingWorktree, branch: recordingBranch } =
      associationRecordingTarget(session.association);
    noteRecordingTarget(backendSessionId, recordingWorktree, recordingBranch);
    const result = await commands.createLocalChatSession({
      harness: session.harness ?? DEFAULT_LOCAL_CHAT_HARNESS,
      backend_session_id: backendSessionId,
      chat_session_id: session.id,
      recording_worktree: recordingWorktree,
      recording_branch: recordingBranch,
      working_dir: workingDir,
      initial_prompt: initialPrompt ?? null,
      provider_resume_id: resumeId,
      model_id: modelId,
      reasoning_effort: reasoningEffort,
      ...(speedTier ? { speed_tier: speedTier } : {}),
      permission_mode: permissionMode,
      personality,
      ...(session.providerId ? { provider_id: session.providerId } : {}),
      ...(session.discussion ? { read_only: true } : {}),
      // A gate that no longer waits would fail validation; the chat resumes
      // unbound and re-entry rebinds it live.
      ...(session.gate && gateChatAcceptsSubmission(session.gateStatus)
        ? { gate: session.gate }
        : {}),
    });
    if (result.status === "error") {
      throw new Error(commandErrorMessage(result.error));
    }
    // A Stop (or a replacement start) that landed while this create was in
    // flight already nulled the backend session. Writing "streaming" back here
    // strands the session busy with nothing running and no way to recover.
    if (completionIsStale()) return true;
    deps.setSessionLifecycle(sessionId, userMessage ? "streaming" : "idle");
    return true;
  } catch (error) {
    if (completionIsStale()) return false;
    forgetRecordingTarget(backendSessionId);
    const message = commandErrorMessage(error);
    deps.setBackendSessionId(sessionId, null);
    deps.setBackendSessionIdRef?.(null);
    deps.addMessage(sessionId, {
      kind: "error",
      message,
      timestamp: new Date().toISOString(),
    });
    if (userMessage) deps.settleActiveTurn?.(sessionId);
    deps.setSessionLifecycle(sessionId, "error", message);
    return false;
  }
}

/**
 * The composer's model, effort and permission selection for the next turn of
 * a live session. The harness applies whatever changed in place, keeping the
 * conversation; an unset model or effort keeps the session's current one.
 */
export function localChatTurnSettings(
  session: Pick<
    ChatSession,
    | "selectedModelId"
    | "selectedReasoningEffort"
    | "selectedSpeedTier"
    | "permissionMode"
  >
): LocalChatTurnSettings {
  return {
    speed_tier: session.selectedSpeedTier ?? null,
    model_id: session.selectedModelId ?? null,
    reasoning_effort: session.selectedReasoningEffort ?? null,
    permission_mode: session.permissionMode ?? "default",
  };
}

export async function doSendMessage(
  backendSessionId: string,
  sessionId: string,
  content: string,
  deps: {
    addMessage: (id: string, msg: ChatMessage) => void;
    setSessionLifecycle: (
      id: string,
      lifecycle: LocalChatLifecycle,
      errorMessage?: string | null
    ) => void;
    markStreamingIfSending: (id: string) => void;
    beginActiveTurn?: (id: string) => string | null;
    settleActiveTurn?: (id: string, turnId?: string | null) => boolean;
    setBackendSessionId?: (id: string, backendId: string | null) => void;
    setBackendSessionIdRef?: (backendId: string | null) => void;
  } & TurnOwnershipDeps,
  options: {
    addUserMessage?: boolean;
    /**
     * Delivers the turn in place of a plain send. Resolving `false` means
     * nothing was sent, so the turn settles without streaming.
     */
    deliver?: () => Promise<Result<boolean | null, LocalChatSessionError>>;
  } = {}
) {
  const activeTurnLocalId = deps.beginActiveTurn?.(sessionId) ?? null;
  const completionIsStale = makeStalenessCheck(
    deps,
    sessionId,
    backendSessionId,
    activeTurnLocalId
  );
  deps.setSessionLifecycle(sessionId, "sending");
  if (options.addUserMessage !== false) {
    deps.addMessage(sessionId, {
      kind: "user",
      text: content,
      timestamp: new Date().toISOString(),
    });
  }

  try {
    const result = options.deliver
      ? await options.deliver()
      : await sendWithCurrentSettings(backendSessionId, sessionId, content);
    // Gate before any write: settling or erroring unconditionally here would
    // clear whichever turn is current, including a replacement started after
    // this send was abandoned by a Stop.
    if (completionIsStale()) return result.status === "ok" && result.data !== false;
    if (result.status === "error") {
      if (isSessionNotFoundError(result.error)) {
        deps.setBackendSessionId?.(sessionId, null);
        deps.setBackendSessionIdRef?.(null);
      }
      deps.settleActiveTurn?.(sessionId);
      deps.setSessionLifecycle(
        sessionId,
        "error",
        commandErrorMessage(result.error)
      );
      return false;
    }
    if (result.data === false) {
      deps.settleActiveTurn?.(sessionId);
      deps.setSessionLifecycle(sessionId, "idle");
      return false;
    }
    deps.markStreamingIfSending(sessionId);
    return true;
  } catch (error) {
    if (completionIsStale()) return false;
    deps.settleActiveTurn?.(sessionId);
    deps.setSessionLifecycle(sessionId, "error", commandErrorMessage(error));
    return false;
  }
}

/** Sends with the settings selected when the turn is actually sent, so a
 * queued message uses the composer's latest choice. */
function sendWithCurrentSettings(
  backendSessionId: string,
  sessionId: string,
  content: string
) {
  const session = useChatStore.getState().sessions[sessionId];
  return commands.sendLocalChatMessage(
    backendSessionId,
    content,
    session ? localChatTurnSettings(session) : null
  );
}

export async function doCloseSession(
  backendSessionId: string,
  sessionId: string | null,
  deps: {
    markSessionClosed: (id: string) => void;
    setSessionLifecycle: (
      id: string,
      lifecycle: LocalChatLifecycle,
      errorMessage?: string | null
    ) => void;
    setBackendSessionId: (id: string, backendId: string | null) => void;
    setBackendSessionIdRef?: (backendId: string | null) => void;
    clearStreamingAssistant?: (id: string, commitToMessages?: boolean) => void;
    interruptStreamingAssistant?: (
      id: string,
      turnId?: string | null,
      itemId?: string | null
    ) => void;
    clearQueuedMessages?: (id: string) => void;
    markPendingUserQuestionsUnavailable?: (id: string) => void;
    settleActiveTurn?: (id: string, turnId?: string | null) => boolean;
    restoreActiveTurn?: (id: string, localId: string) => boolean;
  } & TurnOwnershipDeps,
  options: {
    expectedActiveTurnLocalId?: string;
    failureLifecycle?: LocalChatLifecycle;
    preserveInterrupted?: boolean;
    interruptTurnId?: string | null;
    interruptItemId?: string | null;
  } = {}
): Promise<boolean> {
  flushPendingLocalChatText();

  const completionIsStale = makeStalenessCheck(
    deps,
    sessionId,
    backendSessionId,
    options.expectedActiveTurnLocalId,
    true
  );

  if (sessionId) {
    deps.setSessionLifecycle(sessionId, "closing");
  }

  try {
    const result = await commands.closeLocalChatSession(backendSessionId);
    if (result.status === "error") {
      if (isSessionNotFoundError(result.error)) {
        if (completionIsStale()) return true;
        if (sessionId) {
          if (options.preserveInterrupted) {
            deps.interruptStreamingAssistant?.(
              sessionId,
              options.interruptTurnId,
              options.interruptItemId
            );
          } else {
            deps.clearStreamingAssistant?.(sessionId, true);
          }
          deps.markSessionClosed(sessionId);
          deps.setBackendSessionId(sessionId, null);
          deps.clearQueuedMessages?.(sessionId);
          deps.markPendingUserQuestionsUnavailable?.(sessionId);
          deps.settleActiveTurn?.(sessionId);
        }
        deps.setBackendSessionIdRef?.(null);
        return true;
      }
      throw new Error(commandErrorMessage(result.error));
    }
    if (sessionId) {
      if (completionIsStale()) return true;
      if (options.preserveInterrupted) {
        deps.interruptStreamingAssistant?.(
          sessionId,
          options.interruptTurnId,
          options.interruptItemId
        );
      } else {
        deps.clearStreamingAssistant?.(sessionId, true);
      }
      deps.markSessionClosed(sessionId);
      deps.setBackendSessionId(sessionId, null);
      deps.clearQueuedMessages?.(sessionId);
      deps.markPendingUserQuestionsUnavailable?.(sessionId);
      deps.settleActiveTurn?.(sessionId);
    }
    deps.setBackendSessionIdRef?.(null);
    return true;
  } catch (error) {
    if (sessionId) {
      if (completionIsStale()) return false;
      const expectedLocalId = options.expectedActiveTurnLocalId;
      const currentLocalId = deps.getActiveTurnLocalId?.(sessionId) ?? null;
      if (expectedLocalId) {
        if (currentLocalId === expectedLocalId) {
          deps.restoreActiveTurn?.(sessionId, expectedLocalId);
          deps.setSessionLifecycle(
            sessionId,
            options.failureLifecycle ?? "streaming"
          );
        } else if (currentLocalId === null) {
          deps.setSessionLifecycle(sessionId, "idle");
        }
      } else {
        deps.setSessionLifecycle(
          sessionId,
          "error",
          commandErrorMessage(error)
        );
      }
    }
    return false;
  }
}

/**
 * Hook to manage a provider-neutral local chat session.
 *
 * Wraps the chatStore with local harness lifecycle:
 * - Creates/resumes local chat sessions
 * - Sends, queues, and closes local chat messages
 */
export function useLocalChat(sessionId: string | null) {
  const [isTitleRegenerating, setIsTitleRegenerating] = useState(false);
  const [titleError, setTitleError] = useState<string | null>(null);
  const session = useChatStore((s) =>
    sessionId ? (s.sessions[sessionId] ?? null) : null
  );

  const addMessage = useChatStore((s) => s.addMessage);
  const setBackendSessionId = useChatStore((s) => s.setBackendSessionId);
  const setSessionTitleCandidate = useChatStore(
    (s) => s.setSessionTitleCandidate
  );
  const markSessionClosed = useChatStore((s) => s.markSessionClosed);
  const setSessionLifecycle = useChatStore((s) => s.setSessionLifecycle);
  const markStreamingIfSending = useChatStore((s) => s.markStreamingIfSending);
  const beginActiveTurn = useChatStore((s) => s.beginActiveTurn);
  const settleActiveTurn = useChatStore((s) => s.settleActiveTurn);
  const markActiveTurnStopping = useChatStore((s) => s.markActiveTurnStopping);
  const restoreActiveTurn = useChatStore((s) => s.restoreActiveTurn);
  const enqueueQueuedMessage = useChatStore((s) => s.enqueueQueuedMessage);
  const clearQueuedMessages = useChatStore((s) => s.clearQueuedMessages);
  const clearStreamingAssistant = useChatStore(
    (s) => s.clearStreamingAssistant
  );
  const interruptStreamingAssistant = useChatStore(
    (s) => s.interruptStreamingAssistant
  );
  const markPendingUserQuestionsUnavailable = useChatStore(
    (s) => s.markPendingUserQuestionsUnavailable
  );

  const regenerateTitle = useCallback(async () => {
    if (
      !session ||
      !sessionId ||
      isTitleRegenerating ||
      session.providerReplay?.loading === "initial"
    ) {
      return;
    }
    setIsTitleRegenerating(true);
    setTitleError(null);
    const error = await doRegenerateSessionTitle(
      session,
      sessionId,
      setSessionTitleCandidate
    );
    if (error) setTitleError(error);
    setIsTitleRegenerating(false);
  }, [isTitleRegenerating, session, sessionId, setSessionTitleCandidate]);

  /**
   * Start the local chat session.
   */
  const startSession = useCallback(
    async (userMessage?: string) => {
      if (!session || !sessionId) return;
      if (
        userMessage &&
        (await dispatchCodexChatCommand(sessionId, userMessage))
      )
        return;
      const initialPrompt = userMessage?.trim();
      if (!initialPrompt) return;
      const lifecycle = getLocalChatLifecycle(session);
      if (
        isLocalChatLifecycleBusy(lifecycle) ||
        (session.backendSessionId && lifecycle !== "error")
      ) {
        return;
      }

      await doStartSession(
        session,
        sessionId,
        {
          setBackendSessionId,
          addMessage,
          setSessionTitleCandidate,
          setSessionLifecycle,
          beginActiveTurn,
          settleActiveTurn,
          getActiveTurnLocalId: currentActiveTurnLocalId,
          getBackendSessionId: currentBackendSessionId,
        },
        initialPrompt
      );
    },
    [
      session,
      sessionId,
      addMessage,
      setBackendSessionId,
      setSessionLifecycle,
      setSessionTitleCandidate,
      beginActiveTurn,
      settleActiveTurn,
    ]
  );

  /**
   * Send a message to the active local chat session.
   */
  const sendMessage = useCallback(
    async (content: string) => {
      if (!sessionId) return;
      if (await dispatchCodexChatCommand(sessionId, content)) return;
      if (
        getLocalChatLifecycle(useChatStore.getState().sessions[sessionId]) ===
        "compacting"
      )
        return;
      if (!session?.backendSessionId) {
        return;
      }
      const lifecycle = getLocalChatLifecycle(session);
      if (
        lifecycle === "starting" ||
        lifecycle === "resuming" ||
        lifecycle === "sending" ||
        lifecycle === "streaming" ||
        pendingLocalChatSteering.has(session.backendSessionId)
      ) {
        inferSessionTitleInBackground(
          session,
          sessionId,
          earlyTitleUserMessages(session.messages, content),
          session.projectPath ?? null,
          setSessionTitleCandidate
        );
        enqueueQueuedMessage(sessionId, content);
        addMessage(sessionId, {
          kind: "user",
          text: content,
          timestamp: new Date().toISOString(),
        });
        return;
      }

      inferSessionTitleInBackground(
        session,
        sessionId,
        earlyTitleUserMessages(session.messages, content),
        session.projectPath ?? null,
        setSessionTitleCandidate
      );
      await doSendMessage(session.backendSessionId, sessionId, content, {
        addMessage,
        setSessionLifecycle,
        markStreamingIfSending,
        beginActiveTurn,
        settleActiveTurn,
        setBackendSessionId,
        getActiveTurnLocalId: currentActiveTurnLocalId,
        getBackendSessionId: currentBackendSessionId,
      });
    },
    [
      session,
      sessionId,
      addMessage,
      setSessionLifecycle,
      markStreamingIfSending,
      setBackendSessionId,
      setSessionTitleCandidate,
      enqueueQueuedMessage,
      beginActiveTurn,
      settleActiveTurn,
    ]
  );

  /**
   * Close the local chat session.
   */
  const closeLocalChatSession = useCallback(
    async (options?: { markClosed?: boolean }) => {
      if (!session?.backendSessionId) return true;
      return doCloseSession(session.backendSessionId, sessionId, {
        markSessionClosed:
          options?.markClosed === false
            ? (id) => setSessionLifecycle(id, "idle")
            : markSessionClosed,
        setSessionLifecycle,
        setBackendSessionId,
        clearStreamingAssistant,
        interruptStreamingAssistant,
        clearQueuedMessages,
        markPendingUserQuestionsUnavailable,
        settleActiveTurn,
      });
    },
    [
      session?.backendSessionId,
      sessionId,
      markSessionClosed,
      setSessionLifecycle,
      setBackendSessionId,
      clearStreamingAssistant,
      interruptStreamingAssistant,
      clearQueuedMessages,
      markPendingUserQuestionsUnavailable,
      settleActiveTurn,
    ]
  );

  const stopActiveTurn = useCallback(async () => {
    if (!session?.backendSessionId || !sessionId) return false;
    const activeTurn = session.activeTurn;
    if (!activeTurn) return false;
    // Restore whatever the turn was actually doing, not an assumed "streaming":
    // a stop during start-up must not report a stream that never began.
    const failureLifecycle: LocalChatLifecycle =
      session.lifecycle === "sending" ||
      session.lifecycle === "starting" ||
      session.lifecycle === "resuming"
        ? session.lifecycle
        : "streaming";
    if (!markActiveTurnStopping(sessionId)) return false;
    if (localChatCapabilities(session.harness).interruptInPlace) {
      const result = await commands
        .interruptLocalChatTurn(session.backendSessionId, activeTurn.turnId)
        .catch(() => null);
      if (result?.status === "ok") return true;
      restoreActiveTurn(sessionId, activeTurn.localId);
      return false;
    }
    return doCloseSession(
      session.backendSessionId,
      sessionId,
      {
        markSessionClosed: (id) => setSessionLifecycle(id, "idle"),
        setSessionLifecycle,
        setBackendSessionId,
        clearStreamingAssistant,
        interruptStreamingAssistant,
        clearQueuedMessages,
        markPendingUserQuestionsUnavailable,
        settleActiveTurn,
        getActiveTurnLocalId: currentActiveTurnLocalId,
        getBackendSessionId: currentBackendSessionId,
        restoreActiveTurn,
      },
      {
        expectedActiveTurnLocalId: activeTurn.localId,
        failureLifecycle,
        preserveInterrupted: true,
        interruptTurnId: activeTurn.turnId,
      }
    );
  }, [
    session?.backendSessionId,
    session?.activeTurn,
    session?.harness,
    session?.lifecycle,
    sessionId,
    markActiveTurnStopping,
    restoreActiveTurn,
    setSessionLifecycle,
    setBackendSessionId,
    clearStreamingAssistant,
    interruptStreamingAssistant,
    clearQueuedMessages,
    markPendingUserQuestionsUnavailable,
    settleActiveTurn,
  ]);

  // A rejected send leaves its live backend available for retry. Fatal
  // provider failures clear backendSessionId through the error event path.
  const isActive =
    session?.status === "open" &&
    !!session?.backendSessionId &&
    session.lifecycle !== "closing" &&
    session.lifecycle !== "closed";

  return {
    session,
    isActive,
    startSession,
    sendMessage,
    closeLocalChatSession,
    stopActiveTurn,
    regenerateTitle,
    isTitleRegenerating,
    titleError,
  };
}

/**
 * Helper hook to open a local chat session from any component.
 */
export function useOpenChat() {
  const openSession = useChatStore((s) => s.openSession);

  return useCallback(
    async (label = "New Chat", projectPathOverride?: string | null) => {
      const generation = getProjectScopeGeneration();
      let projectPath: string | null = projectPathOverride ?? null;
      if (projectPathOverride === undefined) {
        try {
          const pathResult = await commands.getCurrentProjectPath();
          if (pathResult.status === "ok" && pathResult.data) {
            projectPath = pathResult.data;
          }
        } catch {
          // Null is the no-project bucket; it reuses only null-path sessions.
        }
      }
      const mainWorktree = await loadMainChatWorktree(projectPath);
      if (generation !== getProjectScopeGeneration()) return;
      return openSession(label, projectPath, mainWorktree);
    },
    [openSession]
  );
}

export const pendingLocalChatSteering = new Set<string>();
