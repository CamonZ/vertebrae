import { replaceEqualDeep } from "@tanstack/react-query";
import { useRef } from "react";
import { useShallow } from "zustand/react/shallow";
import { chatBranchOf } from "../query/prLinks";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { chatAttentionRecord, useUIStore } from "../stores/uiStore";
import { readRecord } from "../utils/chatAssociation/state";
import { chatTurnSignals, deriveChatAttention, type ChatAttention, type ChatAttentionRecord } from "../utils/chatAttention";
import type { TaskChat } from "../utils/taskSummary";
import { counted, useChatsNeedingYou } from "./useChatAttention";

export type TaskChats = Readonly<Partial<Record<string, TaskChat[]>>>;

const NOT_ASKING: ChatAttention = { state: "idle", reason: null, since: null };

function taskChatAttention(session: ChatSession, record: ChatAttentionRecord): ChatAttention {
  const attention = deriveChatAttention(session, record);
  const waitsOnGateOnly = attention.state === "blocked" && !chatTurnSignals(session.messages).blocked;

  return waitsOnGateOnly ? NOT_ASKING : attention;
}

export function useTaskChats(): TaskChats {
  const previous = useRef<TaskChats>({});
  const connection = useUIStore(
    useShallow(({ connection: { decisions, viewed } }) => ({ decisions, viewed }))
  );

  return useChatStore((state) => {
    const chats: Partial<Record<string, TaskChat[]>> = {};

    for (const session of Object.values(state.sessions).filter(counted)) {
      const { ticketId } = readRecord(session.association);
      if (!ticketId) continue;

      (chats[ticketId] ??= []).push({
        sessionId: session.id,
        attention: taskChatAttention(session, chatAttentionRecord(connection, session.id)),
        hasBranch: chatBranchOf(session) !== null,
      });
    }

    previous.current = replaceEqualDeep(previous.current, chats);
    return previous.current;
  });
}

export function useOtherChatsNeedingYou(taskIds: { has: (taskId: string) => boolean }): readonly string[] {
  const needingYou = useChatsNeedingYou();

  return useChatStore(
    useShallow((state) => {
      const sessions: Partial<Record<string, ChatSession>> = state.sessions;
      return needingYou.filter((sessionId) => !taskIds.has(readRecord(sessions[sessionId]?.association).ticketId ?? ""));
    })
  );
}
