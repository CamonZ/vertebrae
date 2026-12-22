import type { ProjectScope } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import { applyChatIntent } from "./chatVisibility";
import type { TaskAction } from "./taskSummary";

async function openChatBesidePage(sessionId: string) {
  applyChatIntent("reveal-chat");
  await useChatStore.getState().selectPersistedSession(sessionId);
}

export async function performTaskAction(action: TaskAction, scope?: ProjectScope | null): Promise<void> {
  switch (action.kind) {
    case "answer-gate":
      useUIStore.getState().openTask(action.taskId);
      return;
    case "open-run":
      applyChatIntent("reveal-chat");
      useChatStore.getState().openRunPane({ taskId: action.taskId, runId: action.runId, ...(scope && { scope }) });
      return;
    case "open-chat":
      await openChatBesidePage(action.sessionId);
      return;
    case "review-changes":
      await openChatBesidePage(action.sessionId);
      useUIStore.getState().show(action.sessionId, "changes");
  }
}
