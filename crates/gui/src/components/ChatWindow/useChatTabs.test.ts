import { afterEach, describe, expect, it } from "vitest";
import { renderHook } from "@testing-library/react";
import type { TaskRun } from "../../bindings";
import { queryClient, queryKeys } from "../../query";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import type { ChatPane } from "../../chat/chatWorkspace";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import { chatsNeedingYou, useChatTabs } from "./useChatTabs";

const session = (id: string): ChatSession => ({
  id, label: id, title: `Chat ${id}`, messages: [], status: "open", harness: "claude", backendSessionId: null, providerResumeId: null,
});

afterEach(() => { queryClient.clear(); useChatStore.setState({ sessions: {} }); });

describe("useChatTabs", () => {
  it("counts failed runs as needing user and preserves tab identity on no-op streaming updates", () => {
    useChatStore.setState({ sessions: { a: session("a") } });
    queryClient.setQueryData(queryKeys.taskRuns.byTask(getSelectedProjectScope(), "task-1"), [{ id: "run-1", task_id: "task-1", status: "failed" } as TaskRun]);
    const order: ChatPane[] = [{ id: "e-a", sessionId: "a" }, { id: "e-run", kind: "run", taskId: "task-1", runId: "run-1" }];
    const { result } = renderHook(() => { const tabs = useChatTabs(order, undefined); return { tabs, needingYou: chatsNeedingYou(tabs) }; });
    expect(result.current.tabs.map((t) => t.id)).toEqual(["e-a", "e-run"]);
    expect(result.current.tabs[1]).toMatchObject({ isRun: true, attention: { state: "error" } });
    expect(result.current.needingYou).toEqual(["e-run"]);

    const before = result.current.tabs;
    useChatStore.setState((s) => ({ sessions: { a: { ...s.sessions.a, messages: [] } } }));
    expect(result.current.tabs).toBe(before);
  });
});
