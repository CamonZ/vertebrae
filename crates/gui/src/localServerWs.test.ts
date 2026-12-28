import { afterEach, describe, expect, it } from "vitest";
import { events } from "./bindings";
import {
  clearWsListenersForTests,
  dispatchWsEventPayload,
  makeLocalServerEvent,
} from "./localServerWs";

describe("localServerWs event decoding", () => {
  afterEach(() => {
    clearWsListenersForTests();
  });

  it("routes merged chat tombstones and catalog invalidations to local listeners", async () => {
    const changes: unknown[] = [];
    const entry = { sessionId: "chat-1", session: null };
    await makeLocalServerEvent("chat-catalog-entry-changed").listen(({ payload }) => {
      changes.push(payload);
    });
    await makeLocalServerEvent("chat-catalog-changed").listen(() => {
      changes.push("recover");
    });
    dispatchWsEventPayload({ topic: "chat_catalog_entry_changed", payload: entry });
    dispatchWsEventPayload({ topic: "chat_catalog_changed", payload: null });
    expect(changes).toEqual([entry, "recover"]);
  });

  it("decodes ChatRuntimeEvent and RealtimeUpdate WsServerFrame payloads to bindings.ts events", async () => {
    const init: unknown[] = [];
    const text: unknown[] = [];
    const end: unknown[] = [];
    const annotation: unknown[] = [];
    const permission: unknown[] = [];
    const task: unknown[] = [];
    const state: unknown[] = [];

    const unlisteners = await Promise.all([
      events.localChatSessionInitEvent.listen((e) => {
        init.push(e.payload);
      }),
      events.localChatTextEvent.listen((e) => {
        text.push(e.payload);
      }),
      events.localChatSessionEndEvent.listen((e) => {
        end.push(e.payload);
      }),
      events.localChatAnnotationEvent.listen((e) => {
        annotation.push(e.payload);
      }),
      events.permissionRequestEvent.listen((e) => {
        permission.push(e.payload);
      }),
      events.taskChangedEvent.listen((e) => {
        task.push(e.payload);
      }),
      makeLocalServerEvent("realtime:state_changed").listen((e) => {
        state.push(e.payload);
      }),
    ]);

    const initInner = { backend_session_id: "s-1", model: "claude" };
    const textInner = { backend_session_id: "s-1", text: "hi" };
    const endInner = { backend_session_id: "s-1", is_error: false };
    const annotationInner = { session_id: "s-1", annotation: { id: "a-1" } };
    const permInner = { request_id: "r-1", tool_name: "Bash" };
    const taskInner = { task_id: "t-1", change_type: "Updated" };

    dispatchWsEventPayload({
      topic: "chat",
      payload: { kind: "local_chat", data: { event_kind: "init", data: initInner } },
    });
    dispatchWsEventPayload({
      topic: "chat",
      payload: { kind: "local_chat", data: { event_kind: "text", data: textInner } },
    });
    dispatchWsEventPayload({
      topic: "chat",
      payload: { kind: "local_chat", data: { event_kind: "end", data: endInner } },
    });
    dispatchWsEventPayload({
      topic: "chat",
      payload: {
        kind: "local_chat",
        data: { event_kind: "annotation", data: annotationInner },
      },
    });
    dispatchWsEventPayload({
      topic: "chat",
      payload: { kind: "permission_request", data: permInner },
    });
    dispatchWsEventPayload({
      topic: "realtime",
      payload: {
        kind: "projected",
        generation: 3,
        event: {
          event_name: "task-changed-event",
          body: JSON.stringify(taskInner),
        },
      },
    });
    dispatchWsEventPayload({
      topic: "realtime",
      payload: { kind: "state_changed", generation: 4, state: "connected" },
    });

    expect(init).toEqual([initInner]);
    expect(text).toEqual([textInner]);
    expect(end).toEqual([endInner]);
    expect(annotation).toEqual([annotationInner]);
    expect(permission).toEqual([permInner]);
    expect(task).toEqual([taskInner]);
    expect(state).toEqual([
      { kind: "state_changed", generation: 4, state: "connected" },
    ]);

    for (const unlisten of unlisteners) {
      unlisten();
    }
  });

  it("emits flat DaemonConnectionState payloads accepted by canSendChatCommands", async () => {
    const { canSendChatCommands } = await import("./chat/daemonConnectionState");
    const received: unknown[] = [];
    const unlisten = await events.daemonConnectionStateEvent.listen((e) => {
      received.push(e.payload);
    });

    const { emitLocalServerEvent } = await import("./localServerWs");
    emitLocalServerEvent("daemon-connection-state-event", {
      kind: "connected",
      epoch: 1,
    });
    expect(received.at(-1)).toEqual({ kind: "connected", epoch: 1 });
    expect(
      canSendChatCommands(
        received.at(-1) as Parameters<typeof canSendChatCommands>[0],
      ),
    ).toBe(true);
    unlisten();
  });

  it("delivers review_story_progress payloads to events.reviewStoryProgress listeners", async () => {
    const received: unknown[] = [];
    const unlisten = await events.reviewStoryProgress.listen((e) => {
      received.push(e.payload);
    });

    const payload = {
      requestId: "story-req-1",
      phase: { kind: "reading", done: 1, parts: 3 },
      progress: { tools: 2, activity: { kind: "thinking" } },
    };
    dispatchWsEventPayload({ topic: "review_story_progress", payload });

    expect(received).toEqual([payload]);
    unlisten();
  });

  it("delivers branch_review_changed payloads to events.branchReviewChanged listeners", async () => {
    const received: unknown[] = [];
    const unlisten = await events.branchReviewChanged.listen((e) => {
      received.push(e.payload);
    });

    const payload = { projectId: "p1", reviewId: "r1", change: "updated" };
    dispatchWsEventPayload({ topic: "branch_review_changed", payload });

    expect(received).toEqual([payload]);
    unlisten();
  });

  it("delivers review thread saves, deletions and catalog recovery to their own listeners", async () => {
    const changes: unknown[] = [];
    const recoveries: unknown[] = [];
    const stopChanges = await events.reviewThreadChanged.listen(({ payload }) => changes.push(payload));
    const stopRecoveries = await events.reviewThreadCatalogRecovered.listen(({ payload }) =>
      recoveries.push(payload),
    );

    const saved = {
      projectId: "p1",
      threadId: "t1",
      thread: { threadId: "t1", revision: 1, checkoutPath: null, payload: { parentChatId: "chat-1" } },
    };
    const deleted = { projectId: "p1", threadId: "t1", thread: null };
    const recovered = { projectId: "p2" };
    dispatchWsEventPayload({ topic: "review_thread_changed", payload: saved });
    dispatchWsEventPayload({ topic: "review_thread_changed", payload: deleted });
    dispatchWsEventPayload({ topic: "review_thread_catalog_recovered", payload: recovered });
    expect(changes).toEqual([saved, deleted]);
    expect(recoveries).toEqual([recovered]);

    stopRecoveries();
    dispatchWsEventPayload({ topic: "review_thread_catalog_recovered", payload: recovered });
    dispatchWsEventPayload({ topic: "review_thread_changed", payload: saved });
    expect(recoveries).toEqual([recovered]);
    expect(changes).toEqual([saved, deleted, saved]);
    stopChanges();
  });
});
