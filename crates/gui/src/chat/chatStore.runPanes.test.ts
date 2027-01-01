import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands } from "../bindings";
import { clearPersistedLocalChatSessions, listPersistedLocalChatSessions } from "../query/localChatPersistence";
import { testProjectScope } from "../test/test-utils";
import { isRunPane, useChatStore } from "../stores/chatStore";
import { EMPTY_WORKSPACE } from "./chatWorkspace";

const run = { taskId: "task-1", runId: "run-1" };
const current = useChatStore.getState;
const actions = current();
const layout = () => current().paneLayout;

beforeEach(() => {
  vi.spyOn(commands, "discoverLocalChatChildSessions").mockResolvedValue({ status: "ok", data: [] });
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useChatStore.setState(useChatStore.getInitialState());
});

afterEach(() => vi.restoreAllMocks());

it.each([0, 1, 20])("adds one run to %i open tabs without creating a local session", (count) => {
  for (let i = 0; i < count; i++) actions.openRunPane({ ...run, runId: `r-${String(i)}` });
  const before = layout().order;
  const id = actions.openRunPane(run);
  const pane = { ...run, id, scope: testProjectScope, kind: "run", focusThreadId: null, scrollRequest: null };
  expect(layout()).toEqual({ order: [...before, pane], activeId: id });
  expect(current()).toMatchObject({ sessions: {}, panelOpen: true });
  expect(listPersistedLocalChatSessions()).toEqual([]);
});

it("renews scroll requests for the same thread and opens a separate pane for a subagent", () => {
  const scroll = () => actions.openRunPane(run, { scrollToThreadId: "exec-2" });
  const id = actions.openRunPane(run);
  expect(scroll()).toBe(id);
  const nonce = layout().order.find(isRunPane)?.scrollRequest?.nonce;
  expect(scroll()).toBe(id);
  const request = layout().order.find(isRunPane)?.scrollRequest;
  expect(request?.threadId).toBe("exec-2");
  expect(request?.nonce).not.toBe(nonce);

  actions.openRunPane({ ...run, focusThreadId: "sub-1" });
  expect(
    layout()
      .order.filter(isRunPane)
      .map((p) => p.focusThreadId)
  ).toEqual([null, "sub-1"]);
});

it("keeps the chosen step and the way back when the run is opened again", () => {
  const id = actions.openRunPane(run, { showSteps: true });
  actions.goToRunPlace(id, { ...run, visitId: "exec-2" }, { kind: "tail" });
  const { navigation } = layout().order.find(isRunPane) ?? {};
  expect(navigation).toMatchObject({ visitId: "exec-2", stepsOpen: true, trail: [{ place: { visitId: null } }] });

  actions.openRunPane(run);
  expect(layout().order.find(isRunPane)?.navigation).toEqual(navigation);
});

it.each(["beside", "compact"])("preserves the local session through %s and run focus", (mode) => {
  const sessionId = actions.openSession("Chat", "/repo");
  if (mode === "compact") useChatStore.setState({ paneLayout: EMPTY_WORKSPACE });
  const id = actions.openRunPane(run);
  expect(current().activeSessionId).toBe(sessionId);
  expect(layout().order).toMatchObject([{ sessionId }, { id, kind: "run" }]);

  const anchor = layout().order.find(isRunPane);
  if (!anchor) throw new Error("Missing run pane");
  actions.showSessionBesideRunPane(sessionId, anchor);
  const order = layout().order;
  expect(order).toHaveLength(2);
  expect(order.find((p) => p.id === layout().activeId)?.sessionId).toBe(sessionId);
  expect(order.find(isRunPane)).toEqual(anchor);

  actions.focusPane(id);
  expect(layout().activeId).toBe(id);
  expect(current().activeSessionId).toBe(sessionId);
  actions.closeSession(sessionId);
  expect(layout().order).toEqual([anchor]);
  expect(current()).toMatchObject({ activeSessionId: null, panelOpen: true });
});
