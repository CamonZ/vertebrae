import { useUIStore } from "../../stores/uiStore";
import { useMemo } from "react";
import { formatEntityId } from "../shared/EntityId";
import { useQueries } from "@tanstack/react-query";
import { useShallow } from "zustand/react/shallow";
import type { Task, TaskRun } from "../../bindings";
import { taskDetailQueryOptions } from "../../hooks/useTask";
import { queryClient, queryKeys } from "../../query";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import { chatAttentionRecord } from "../../stores/uiStore";
import {
  isLocalPane,
  isOpeningPane,
  isRunPane,
  type ChatPane,
  type RunChatPane,
} from "../../chat/chatWorkspace";
import { useSelectedProjectScope } from "../../stores/projectSelection";
import {
  chatAttentionJumpOrder,
  deriveChatAttention,
  type ChatAttention,
} from "../../utils/chatAttention";
import { useOpeningChats, type OpeningProgress } from "../../utils/openingChat";
import { runAttention, type ChatTabModel } from "./chatTabs";

const OPENING: ChatAttention = { state: "idle", reason: "Opening", since: null };
const COULD_NOT_OPEN: ChatAttention = { state: "error", reason: "Could not open", since: null };

const openingTab = (id: string, progress: OpeningProgress | undefined): ChatTabModel => ({
  id,
  title: "New Chat",
  attention: progress?.kind === "failed" ? COULD_NOT_OPEN : OPENING,
  isRun: false,
});

interface LocalChatStatus {
  id: string;
  title: string;
  attention: ChatAttention;
}

const sameStatus = (a: LocalChatStatus, b: LocalChatStatus) =>
  a.id === b.id &&
  a.title === b.title &&
  a.attention.state === b.attention.state &&
  a.attention.reason === b.attention.reason &&
  a.attention.since === b.attention.since;

function localStatus(
  pane: ChatPane,
  session: ChatSession | undefined,
  attention: Parameters<typeof chatAttentionRecord>[0]
): LocalChatStatus[] {
  if (!session) return [];
  return [
    {
      id: pane.id,
      title: session.title?.trim() || session.label,
      attention: deriveChatAttention(
        session,
        chatAttentionRecord(attention, session.id)
      ),
    },
  ];
}

/**
 * Title and attention of each open local chat. The selector keeps the
 * previous array while every field is equal, so streaming text that leaves
 * all states unchanged does not re-render the strip (TSSTORE-002).
 */
function useLocalChatStatuses(order: readonly ChatPane[]) {
  const attention = useUIStore(
    useShallow((state) => ({
      decisions: state.connection.decisions,
      viewed: state.connection.viewed,
    }))
  );
  const select = useMemo(() => {
    let last: LocalChatStatus[] = [];
    return (state: { sessions: Record<string, ChatSession> }) => {
      const next = order.flatMap((pane) =>
        localStatus(
          pane,
          isLocalPane(pane) ? state.sessions[pane.sessionId] : undefined,
          attention
        )
      );
      const same =
        next.length === last.length &&
        next.every((status, index) => sameStatus(status, last[index]));
      if (!same) last = next;
      return last;
    };
  }, [order, attention]);
  return useChatStore(select);
}

/** Module-level so TanStack keeps the combined array while results hold. */
function dataOf<T>(results: readonly { data: T | undefined }[]) {
  return results.map((result) => result.data);
}

function newestRun(cached?: TaskRun, snapshot?: TaskRun) {
  if (!cached || !snapshot) return cached ?? snapshot;
  return (cached.updated_at ?? "") >= (snapshot.updated_at ?? "") ? cached : snapshot;
}

/** Each run entry's task and run, from the shared query cache. */
function useRunEntries(order: readonly ChatPane[]) {
  const generation = useSelectedProjectScope();
  const runPanes = useMemo(() => order.filter(isRunPane), [order]);
  const tasks = useQueries(
    {
      queries: runPanes.map((pane) =>
        taskDetailQueryOptions(pane.scope ?? generation, pane.taskId)
      ),
      combine: dataOf,
    },
    queryClient
  );
  const runs = useQueries(
    {
      // The pane and realtime listener supply snapshots. A tab must never
      // upgrade an absent snapshot to a full history read.
      queries: runPanes.map((pane) => ({
        queryKey: queryKeys.taskRuns.byTask(pane.scope ?? generation, pane.taskId),
        enabled: false,
        select: (data: TaskRun[]) => data,
      })),
      combine: dataOf,
    },
    queryClient
  );
  const snapshots = useQueries(
    {
      queries: runPanes.map((pane) => ({
        queryKey: queryKeys.runSnapshot(pane.scope ?? generation, pane.runId),
        enabled: false,
        select: (data: TaskRun) => data,
      })),
      combine: dataOf,
    },
    queryClient
  );
  return useMemo(
    () =>
      new Map<string, { task?: Task; run?: TaskRun }>(
        runPanes.map((pane: RunChatPane, index) => [
          pane.id,
          {
            task: tasks[index],
            run: newestRun(
              runs[index]?.find((run) => run.id === pane.runId),
              snapshots[index]
            ),
          },
        ])
      ),
    [runPanes, tasks, runs, snapshots]
  );
}

/**
 * Every open chat as the title-bar tabs and counter read them, in tab
 * order. Runs carry their run status, so a failed run needs the user too.
 */
export function useChatTabs(order: readonly ChatPane[]): ChatTabModel[] {
  const locals = useLocalChatStatuses(order);
  const runs = useRunEntries(order);
  const opening = useOpeningChats((state) => state.byPane);
  return useMemo(() => {
    const byId = new Map(locals.map((status) => [status.id, status]));
    return order.flatMap((pane): ChatTabModel[] => {
      if (isRunPane(pane)) {
        const { task, run } = runs.get(pane.id) ?? {};
        return [
          {
            id: pane.id,
            title: task?.title ?? formatEntityId(pane.taskId, { taskKey: task?.key }),
            attention: runAttention(run?.status),
            isRun: true,
          },
        ];
      }
      if (isOpeningPane(pane)) {
        return [openingTab(pane.id, opening[pane.id]?.progress)];
      }
      const status = byId.get(pane.id);
      if (!status) return [];
      return [
        {
          id: pane.id,
          title: status.title,
          attention: status.attention,
          isRun: false,
        },
      ];
    });
  }, [order, locals, runs, opening]);
}

/**
 * Open chats needing the user (blocked, error, needs-you; failed runs
 * included) as entry ids in jump order. Its length is the strip counter.
 */
export function chatsNeedingYou(tabs: readonly ChatTabModel[]): string[] {
  return chatAttentionJumpOrder(tabs).map((tab) => tab.id);
}
