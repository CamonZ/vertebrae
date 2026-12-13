import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import { MemoryRouter, useNavigate } from "react-router-dom";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { GlobalEntityPanelHost } from "./GlobalEntityPanelHost";
import {
  GLOBAL_ENTITY_PANEL_ID,
  TASK_DETAIL_PANEL_ID,
  useEntityPanelStore,
} from "../stores/entityPanelStore";
import {
  selectFocusedPanel,
  usePanelFocusStore,
} from "../stores/panelFocusStore";
import { useGlassPanel } from "../hooks/useGlassPanel";
import { FloatingDetailPanel } from "./panels";

vi.mock("./TaskDetail", () => ({
  TaskDetailPanel: ({
    taskId,
    closing,
    onClose,
    onExitAnimationEnd,
  }: {
    taskId: string;
    closing?: boolean;
    onClose?: () => void;
    onExitAnimationEnd?: (event: {
      target: EventTarget;
      currentTarget: EventTarget;
    }) => void;
  }) => (
    <FloatingDetailPanel
      panelId={TASK_DETAIL_PANEL_ID}
      widthStorageKey="task-detail-panel-width"
      closing={closing ?? false}
      onClose={onClose ?? (() => {})}
      {...(onExitAnimationEnd ? { onExitAnimationEnd } : {})}
      testId="task-detail-stub"
    >
      {taskId}
    </FloatingDetailPanel>
  ),
}));
vi.mock("./Artifacts/ArtifactPanelHost", () => ({
  ArtifactPanelHost: () => null,
}));
vi.mock("../hooks/usePipelineSummary", () => ({
  usePipelineSummary: () => ({ summary: null, isLoading: false, error: null }),
}));

let navigate: ReturnType<typeof useNavigate>;
function Probe() {
  navigate = useNavigate();
  return null;
}

function ChatSurfaceFixture() {
  const { focusProps } = useGlassPanel({
    id: "chat",
    isOpen: true,
    onClose: () => {},
  });

  return (
    <div data-testid="chat-surface" {...focusProps}>
      <button
        type="button"
        onClick={() => {
          useEntityPanelStore.getState().openTask("task-1");
        }}
      >
        Task 1
      </button>
      <button
        type="button"
        onClick={() => {
          useEntityPanelStore.getState().openTask("task-2");
        }}
      >
        Task 2
      </button>
      <button
        type="button"
        onClick={() => {
          useEntityPanelStore.getState().openWorkflow("wf-1");
        }}
      >
        Workflow 1
      </button>
      <button
        type="button"
        onClick={() => {
          useEntityPanelStore.getState().openWorkflow("wf-2");
        }}
      >
        Workflow 2
      </button>
      <button
        type="button"
        onClick={() => {
          useEntityPanelStore.getState().openStep("step-1");
        }}
      >
        Step 1
      </button>
    </div>
  );
}

describe("GlobalEntityPanelHost page switching", () => {
  beforeEach(() => {
    useEntityPanelStore.getState().reset();
    usePanelFocusStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    useEntityPanelStore.getState().reset();
    usePanelFocusStore.getState().reset();
  });

  it("closes the task detail panel when the page changes", () => {
    render(
      <MemoryRouter initialEntries={["/tasks"]}>
        <Probe />
        <GlobalEntityPanelHost />
      </MemoryRouter>
    );

    act(() => {
      useEntityPanelStore.getState().openTask("task-1");
    });
    expect(screen.getByTestId("task-detail-stub")).toHaveTextContent("task-1");

    act(() => {
      void navigate("/artifacts");
    });
    expect(useEntityPanelStore.getState().selection).toBeNull();
  });

  it("keeps the panel open while the page stays the same", () => {
    render(
      <MemoryRouter initialEntries={["/tasks"]}>
        <Probe />
        <GlobalEntityPanelHost />
      </MemoryRouter>
    );

    act(() => {
      useEntityPanelStore.getState().openTask("task-1");
    });
    act(() => {
      useEntityPanelStore.getState().openTask("task-2");
    });
    expect(useEntityPanelStore.getState().selection).toEqual({
      type: "task",
      taskId: "task-2",
      target: { kind: "selected" },
    });
  });

  it("model: consecutive same-type and cross-type link clicks from chat always focus the opened entity panel above chat", () => {
    hegel.test(
      (tc) => {
        const clicks = tc.draw(
          gs.arrays(
            gs.sampledFrom([
              "Task 1",
              "Task 2",
              "Workflow 1",
              "Workflow 2",
              "Step 1",
            ] as const),
            { minSize: 1, maxSize: 16 }
          )
        );

        useEntityPanelStore.getState().reset();
        usePanelFocusStore.getState().reset();

        const ui = render(
          <MemoryRouter initialEntries={["/chat"]}>
            <ChatSurfaceFixture />
            <GlobalEntityPanelHost />
          </MemoryRouter>
        );

        const prefix = [
          "Workflow 1",
          "Workflow 2",
          "Step 1",
          "Task 1",
          "Task 1",
          "Task 2",
        ] as const;

        try {
          for (const label of [...prefix, ...clicks]) {
            const button = screen.getByRole("button", { name: label });
            fireEvent.mouseDown(button);
            fireEvent.click(button);

            const isTask = label.startsWith("Task");
            const expectedPanelId = isTask
              ? TASK_DETAIL_PANEL_ID
              : GLOBAL_ENTITY_PANEL_ID;
            const expectedTestId = isTask
              ? "task-detail-stub"
              : "global-entity-panel";

            expect(selectFocusedPanel(usePanelFocusStore.getState())).toBe(
              expectedPanelId
            );
            expect(screen.getByTestId(expectedTestId)).toHaveAttribute(
              "data-focused",
              "true"
            );
          }
        } finally {
          ui.unmount();
        }
      },
      { testCases: 40 }
    );
  });
});
