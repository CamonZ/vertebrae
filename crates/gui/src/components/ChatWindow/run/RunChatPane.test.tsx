import { MemoryRouter } from "react-router-dom";
import { EMPTY_WORKSPACE, isRunPane } from "../../../chat/chatWorkspace";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { StepEvidence } from "../../../bindings";
import type { HistoryRead } from "../../../hooks/useRunHistory";
import { startPaneFocus } from "../../../panes/paneFocus";
import { placeElement, simulateLayout } from "../../../test/paneDesk";
import { createMockStepExecution, createMockTask, createMockTaskRun, testProjectScope } from "../../../test/test-utils";
import { required } from "../../../test/required";
import type { Thread } from "../../thread/types";
import { useChatStore, type RunChatPane } from "../../../stores/chatStore";
import { RunPaneWindow } from "./RunChatPane";

const mocks = vi.hoisted(() => ({
  task: null as ReturnType<typeof createMockTask> | null,
  runs: [] as ReturnType<typeof createMockTaskRun>[],
  executions: [] as ReturnType<typeof createMockStepExecution>[],
  threads: null as Thread[] | null,
  traceError: null as string | null,
  visits: null as string[] | null,
  oldest: "latest",
  older: vi.fn(),
  hasMore: true,
  gate: null as object | null,
  resolveGateInChat: vi.fn(),
  stopRun: vi.fn(async () => ({ status: "ok", data: null })),
}));

vi.mock("../../../hooks", () => ({
  useTask: () => ({ task: mocks.task, isLoading: false, error: null }),
}));
vi.mock("../../../hooks/useRunLogHistory", () => ({
  useRunLogHistory: () => ({
    run: mocks.traceError ? null : mocks.runs[0], stepExecutions: mocks.executions,
    logsByExecutionId: {}, logBucketsByExecutionId: {}, failure: mocks.traceError,
    hasMore: mocks.hasMore, oldestLogId: mocks.oldest, older: mocks.older,
  }),
}));
vi.mock("../../../hooks/useRunHistory", () => ({
  useRunHistory: (conversation: object | null) =>
    conversation && mocks.visits
      ? { status: "ready", staleReason: null, retry: vi.fn(), data: { visits: mocks.visits.map((id) => ({ execution: createMockStepExecution({ id }), childRuns: [] })) } }
      : { status: "loading" },
  useStepEvidence: (): HistoryRead<StepEvidence> => ({ status: "loading" }),
}));
vi.mock("../../../hooks/useGateChat", () => ({ resolveGateInChat: mocks.resolveGateInChat }));
vi.mock("../../../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../bindings")>();
  return { ...actual, commands: { ...actual.commands, stopRun: mocks.stopRun } };
});
vi.mock("../../../utils/humanInputGate", () => ({ resolveHumanInputGate: () => mocks.gate }));
vi.mock("./HumanInputGate", () => ({
  HumanInputGate: (p: { stoppable: boolean; onStop: () => void; onResolve: (c: object) => void; context: object }) => (
    <div data-testid="human-input-gate">
      <button type="button" onClick={() => { p.onResolve(p.context); }}>Resolve</button>
      {p.stoppable && <button type="button" onClick={p.onStop}>Stop</button>}
    </div>
  ),
}));
vi.mock("../../thread", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../thread")>();
  return { ...actual, runToThreads: (i: Parameters<typeof actual.runToThreads>[0]) => mocks.threads ?? actual.runToThreads(i) };
});

const subagentThreads = (): Thread[] => [{
  id: "exec-1", step: { to: "implement", kind: "llm", at: "01:22:40" }, summary: { turns: 1, tools: 0, status: "ok" },
  turns: [{ id: "t0", messages: [{ type: "spawn", evt: "spawn-1", thread: { id: "sub-1", label: "write_failing_test", kind: "llm", spawnLabel: "subagent", summary: { turns: 1, tools: 0, status: "ok" }, turns: [{ id: "st0", messages: [{ evt: "sa1", type: "agent", speaker: "Subagent", prose: "subagent done" }] }] } }] }],
}];

const pane: RunChatPane = { id: "pane-run", kind: "run", taskId: "task-1", runId: "run-1", focusThreadId: null, scrollRequest: null };
const renderPane = (overrides: Partial<RunChatPane> = {}) => {
  const props = {
    pane: { ...pane, ...overrides }, paneCount: 1, index: 0, isMaximized: true, canAddSplitPane: true,
    focusPane: vi.fn(), closePane: vi.fn(), unsplitPanes: vi.fn(), closeChatPanel: vi.fn(),
    toggleHistorySelector: vi.fn(() => true), toggleMaximized: vi.fn(), splitWithFreshSession: vi.fn(async () => true),
  };
  return { props, ...render(<RunPaneWindow {...props} />, { wrapper: MemoryRouter }) };
};

describe("RunPaneWindow", () => {
  beforeEach(() => {
    mocks.older.mockClear();
    mocks.hasMore = true;
    mocks.oldest = "latest";
    mocks.task = createMockTask({ id: "task-1", title: "Ship the thing" });
    mocks.runs = [createMockTaskRun({ id: "run-1", task_id: "task-1" })];
    mocks.executions = []; mocks.threads = null; mocks.traceError = null; mocks.visits = null; mocks.gate = null;
    mocks.resolveGateInChat.mockReset(); mocks.stopRun.mockClear();
    useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: { ...EMPTY_WORKSPACE, order: [pane], activeId: pane.id }, panelOpen: true });
  });

  it("renders executions in started_at order, toggles timestamps, and shows load errors", () => {
    mocks.executions = [
      createMockStepExecution({ id: "exec-b", task_run_id: "run-1", step_name: "review", started_at: "2026-01-01T00:02:00Z" }),
      createMockStepExecution({ id: "exec-a", task_run_id: "run-1", step_name: "implement", started_at: "2026-01-01T00:01:00Z" }),
    ];
    const { container, unmount } = renderPane();
    expect(screen.getByTestId("run-pane-title")).toHaveTextContent("Ship the thing");
    expect([...container.querySelectorAll(".th-name")].map((n) => n.textContent)).toEqual(["implement", "review"]);
    expect(screen.queryByTestId("local-chat-composer")).toBeNull();
    expect(container.querySelector(".evlog--bare")).not.toBeNull();
    fireEvent.click(screen.getByTestId("run-pane-timestamps"));
    expect(container.querySelector(".evlog--timed")).not.toBeNull();
    unmount();

    mocks.traceError = "boom";
    renderPane();
    expect(screen.getByTestId("run-pane-error")).toHaveTextContent("boom");
  });

  it("pages to a linked attempt and keeps retries in one chronological transcript", () => {
    const retry = createMockStepExecution({
      id: "retry", step_name: "build", started_at: "2026-01-01T00:02:00Z",
    });
    mocks.executions = [retry];
    const { props, container, rerender } = renderPane({
      scrollRequest: { threadId: "first", nonce: 2 },
    });
    expect(mocks.older).toHaveBeenCalledOnce();
    mocks.executions = [retry, createMockStepExecution({
      id: "first", step_name: "build", status: "failed", started_at: "2026-01-01T00:01:00Z",
    })];
    mocks.hasMore = false;
    rerender(<RunPaneWindow {...props} pane={{ ...props.pane }} />);
    expect(container.querySelectorAll(".thread")).toHaveLength(1);
    expect([...container.querySelectorAll(".thread-body .th-name")].map(n => n.textContent))
      .toEqual(["build", "build · Retry"]);
    expect(container.querySelector('[data-thread-id="first"] .thread-head.sel')).toBeInTheDocument();
    expect(mocks.older).toHaveBeenCalledOnce();
  });

  it("links to the task's work at the location that ran it, and not before one is known", () => {
    const { unmount } = renderPane({ scope: testProjectScope });
    expect(screen.queryByRole("link", { name: "View work" })).toBeNull();
    unmount();

    mocks.runs = [createMockTaskRun({ id: "run-1", task_id: "task-1", actual_location_id: "attic", actual_daemon_id: "attic-daemon" })];
    renderPane({ scope: testProjectScope });
    expect(screen.getByRole("link", { name: "View work" })).toHaveAttribute(
      "href", `/daemons/locations/attic/projects/${testProjectScope.project_id}/tasks/task-1`
    );
  });

  it("says when the chosen step is no longer part of the run, once its steps are known", () => {
    const text = "The step you were viewing is no longer part of this run.";
    const navigation = { visitId: "exec-2", trail: [], stepsOpen: false };
    const { props, rerender } = renderPane({ scope: testProjectScope, navigation });
    const showWith = (visits: string[]) => {
      mocks.visits = visits;
      rerender(<RunPaneWindow {...props} pane={{ ...props.pane }} />);
    };
    expect(screen.queryByText(text)).toBeNull();

    showWith(["exec-1", "exec-2"]);
    expect(screen.queryByText(text)).toBeNull();
    showWith(["exec-1"]);
    expect(screen.getByText(text)).toBeInTheDocument();
  });

  it("shows an empty run until its first execution arrives", () => {
    const { props, rerender } = renderPane();
    expect(screen.getByTestId("run-pane-empty")).toBeInTheDocument();
    mocks.executions = [createMockStepExecution({ step_name: "prepare" })];
    rerender(<RunPaneWindow {...props} pane={{ ...props.pane }} />);
    expect(screen.getByText("prepare")).toBeInTheDocument();
    expect(screen.queryByTestId("run-pane-empty")).toBeNull();
  });

  it("focuses subagents in split panes, handles scroll requests, and expands matches in find", async () => {
    mocks.threads = subagentThreads();
    Element.prototype.scrollIntoView = vi.fn();
    const scrollIntoTarget = vi.fn(), registerFind = vi.fn();
    const { props, rerender, unmount } = renderPane();

    fireEvent.click(screen.getByTitle("Open in focus"));
    expect(useChatStore.getState().paneLayout.order[1]).toMatchObject({ kind: "run", runId: "run-1", focusThreadId: "sub-1" });

    Object.defineProperty(screen.getByTestId("run-pane-scroll"), "scrollTop", { get: () => 0, set: scrollIntoTarget, configurable: true });
    rerender(<RunPaneWindow {...props} pane={{ ...pane, scrollRequest: { threadId: "exec-1", nonce: 1 } }} registerFind={registerFind} />);
    await waitFor(() => { expect(scrollIntoTarget).toHaveBeenCalled(); });

    const openFind = registerFind.mock.calls.at(-1)?.[1] as () => boolean;
    expect(screen.queryByText("subagent done")).toBeNull();
    act(() => { openFind(); });
    fireEvent.change(screen.getByTestId("pane-find-input"), { target: { value: "subagent done" } });
    expect(screen.getByText("subagent done")).toBeInTheDocument();
    expect(screen.getByTestId("pane-find-count")).toHaveTextContent("1/1");
    unmount();

    const { container } = renderPane({ focusThreadId: "sub-1" });
    expect(container.querySelector(".th-name")).toHaveTextContent("write_failing_test");
    expect(screen.getByTestId("run-pane-title")).toHaveTextContent("write_failing_test · Ship the thing");
  });

  it("preserves the visible position after paging and follows writes only at the bottom", () => {
    mocks.threads = subagentThreads();
    const { props, rerender } = renderPane();
    const viewport = screen.getByTestId("run-pane-scroll");
    Object.defineProperties(viewport, {
      clientHeight: { value: 300 },
      scrollHeight: { get: () => viewport.querySelector(".th-name")?.textContent === "earlier" ? 1600 : 1000 },
    });
    viewport.scrollTop = 700;
    fireEvent.scroll(viewport);
    viewport.scrollTop = 60;
    fireEvent.scroll(viewport);
    expect(mocks.older).toHaveBeenCalledOnce();
    mocks.oldest = "earlier";
    mocks.threads = subagentThreads().map(thread => ({ ...thread, step: { to: "earlier", kind: "llm", at: "01:21:00" } }));
    rerender(<RunPaneWindow {...props} pane={{ ...pane }} />);
    expect(viewport.scrollTop).toBe(660);
    viewport.scrollTop = 1300;
    fireEvent.scroll(viewport);
    mocks.threads = subagentThreads();
    rerender(<RunPaneWindow {...props} pane={{ ...pane }} />);
    expect(viewport.scrollTop).toBe(1000);
  });

  it("returns to the transcript when the steps panel closes, not to the list it was opened from", async () => {
    const stopLayout = simulateLayout();
    const stopFocus = startPaneFocus();
    const settle = () => act(() => new Promise<void>((done) => { requestAnimationFrame(() => { done(); }); }));
    useChatStore.getState().openRunPane({ taskId: "task-1", runId: "run-1", scope: testProjectScope });
    function StoredPane() {
      const shown = useChatStore(({ paneLayout }) => paneLayout.order.find(isRunPane));
      return shown && <RunPaneWindow pane={shown} focusPane={vi.fn()} closeChatPanel={vi.fn()} />;
    }
    render(<><div data-pane="chat-history"><button type="button">Ticket run</button></div><StoredPane /></>, { wrapper: MemoryRouter });
    const transcript = screen.getByTestId("run-pane-scroll");
    const row = screen.getByRole("button", { name: "Ticket run" });
    placeElement(required(row.parentElement), { left: 0, top: 0, right: 200, bottom: 500 });
    placeElement(transcript, { left: 200, top: 0, right: 700, bottom: 500 });

    try {
      row.focus();
      fireEvent.click(screen.getByTestId("run-pane-steps"));
      const panel = screen.getByTestId("run-steps");
      placeElement(panel, { left: 700, top: 0, right: 1000, bottom: 500 });
      await settle();
      expect(panel).toContainElement(document.activeElement as HTMLElement);

      fireEvent.keyDown(panel, { key: "Escape" });
      await settle();
      expect(screen.queryByTestId("run-steps")).toBeNull();
      expect(transcript).toHaveFocus();
    } finally {
      stopFocus();
      stopLayout();
    }
  });

  it("wires gate Stop and Resolve beside the run pane", async () => {
    mocks.runs = [createMockTaskRun({ id: "run-1", task_id: "task-1", status: "waiting" })];
    mocks.task = createMockTask({ id: "task-1", run_controls: { stoppable: true, runnable: false, disabled_reason: null, disabled_reason_code: null, active_run: null } });
    mocks.gate = { run: mocks.runs[0] };
    const sessionId = useChatStore.getState().openSession("Gate", "/repo");
    mocks.resolveGateInChat.mockResolvedValue(sessionId);
    const beside = vi.spyOn(useChatStore.getState(), "showSessionBesideRunPane");
    renderPane();

    fireEvent.click(screen.getByText("Stop"));
    expect(mocks.stopRun).toHaveBeenCalledWith({ task_run_id: "run-1", task_id: null });
    await act(async () => { fireEvent.click(screen.getByText("Resolve")); });
    expect(beside).toHaveBeenCalledWith(sessionId, expect.objectContaining({ id: "pane-run", runId: "run-1" }));
  });

  it("shows the gate chat pane beside the run pane before resolveGateInChat finishes kickoff", async () => {
    mocks.runs = [createMockTaskRun({ id: "run-1", task_id: "task-1", status: "waiting" })];
    mocks.gate = { run: mocks.runs[0] };
    const sessionId = useChatStore.getState().openSession("Gate", "/repo");
    let finish!: (value: string | null) => void;
    mocks.resolveGateInChat.mockImplementation((_ctx: unknown, options?: { onSessionOpened?: (id: string) => void }) => {
      options?.onSessionOpened?.(sessionId);
      return new Promise<string | null>((resolve) => { finish = resolve; });
    });
    const beside = vi.spyOn(useChatStore.getState(), "showSessionBesideRunPane");
    renderPane();

    fireEvent.click(screen.getByText("Resolve"));
    expect(beside).toHaveBeenCalledWith(sessionId, expect.objectContaining({ id: "pane-run", runId: "run-1" }));
    await act(async () => { finish(sessionId); await Promise.resolve(); });
  });

  it("shows readable task keys on the run pane task chip while keeping run IDs as UUID prefixes", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const fullTaskId = "12345678-90ab-cdef-1234-567890abcdef";
    const fullRunId = "fedcba98-7654-3210-fedc-ba9876543210";
    mocks.task = createMockTask({ id: fullTaskId, number: 33, key: "VTB-33", title: "Keyed run", level: "ticket" });
    mocks.runs = [createMockTaskRun({ id: fullRunId, task_id: fullTaskId })];

    const { props, rerender } = renderPane({ taskId: fullTaskId, runId: fullRunId });
    const taskChip = screen.getByTestId("run-pane-task-id");
    expect(taskChip).toHaveTextContent("VTB-33");
    expect(screen.getByTestId("run-pane-run-id")).toHaveTextContent("fedcba98");

    await act(async () => { fireEvent.click(taskChip); await Promise.resolve(); });
    expect(writeText).toHaveBeenLastCalledWith("VTB-33");

    mocks.task = createMockTask({ id: fullTaskId, number: null, key: null, title: "Unkeyed run", level: "ticket" });
    rerender(<RunPaneWindow {...props} pane={{ ...props.pane, taskId: fullTaskId, runId: fullRunId }} />);
    expect(screen.getByTestId("run-pane-task-id")).toHaveTextContent("12345678");
    await act(async () => { fireEvent.click(screen.getByTestId("run-pane-task-id")); await Promise.resolve(); });
    expect(writeText).toHaveBeenLastCalledWith(fullTaskId);
  });
});
