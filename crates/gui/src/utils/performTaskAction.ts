import type { ProjectScope } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import { applyChatIntent } from "./chatVisibility";
import type { TaskAction } from "./taskSummary";

export async function performTaskAction(action: Exclude<TaskAction, { kind: "review-changes" }>, scope?: ProjectScope | null): Promise<void> {
  switch (action.kind) {
    case "answer-gate":
      useUIStore.getState().openTask(action.taskId);
      return;
    case "open-run":
      applyChatIntent("reveal-chat");
      useChatStore.getState().openRunPane({ taskId: action.taskId, runId: action.runId, ...(scope && { scope }) });
      return;
    case "open-chat":
      applyChatIntent("reveal-chat");
      await useChatStore.getState().selectPersistedSession(action.sessionId);
  }
}
