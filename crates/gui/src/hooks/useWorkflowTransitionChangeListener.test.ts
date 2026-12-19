import { createMockWorkflow, testProjectScope } from "../test/test-utils";
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkflowTransitionChangedEvent } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { useNotificationStore } from "../stores";

type Handler = (event: { payload: WorkflowTransitionChangedEvent }) => void;
const listen = vi.fn();
let handlers: Handler[] = [];

vi.mock("../bindings", () => ({
  events: {
    workflowTransitionChangedEvent: {
      listen: (handler: Handler) => { handlers.push(handler); listen(handler); return Promise.resolve(() => {}); },
    },
  },
}));

import { useWorkflowTransitionChangeListener } from "./useWorkflowTransitionChangeListener";

const emit = (handler: Handler | undefined, overrides: Partial<WorkflowTransitionChangedEvent>) => {
  if (!handler) throw new Error("handler missing");
  act(() => {
    handler({
      payload: {
        scope: { ...testProjectScope }, transition_id: "transition-1", from_workflow_id: "from",
        to_workflow_id: "to", target_step_id: null, label: "go", change_type: "Created", ...overrides,
      },
    });
  });
};

describe("useWorkflowTransitionChangeListener", () => {
  beforeEach(() => {
    resetProjectScopedStores();
    queryClient.clear();
    useNotificationStore.getState().clearNotifications();
    handlers = [];
    listen.mockClear();
  });

  it("derives names from the matching background workflow cache and ignores stale listeners after reset", async () => {
    const background = { ...testProjectScope, project_id: "background" };
    queryClient.setQueryData(queryKeys.workflows.list(testProjectScope), [createMockWorkflow({ id: "from", name: "Foreground" })]);
    queryClient.setQueryData(queryKeys.workflowTransitions.list(background), []);
    queryClient.setQueryData(queryKeys.workflows.list(background), [
      createMockWorkflow({ id: "from", name: "From renamed" }), createMockWorkflow({ id: "to", name: "To renamed" }),
    ]);

    renderHook(() => { useWorkflowTransitionChangeListener(); });
    await waitFor(() => { expect(listen).toHaveBeenCalledTimes(1); });
    const staleHandler = handlers.at(0);
    emit(staleHandler, { scope: { ...background } });

    expect(queryClient.getQueryData(queryKeys.workflowTransitions.list(background))).toEqual([
      expect.objectContaining({ from_workflow_name: "From renamed", to_workflow_name: "To renamed" }),
    ]);
    expect(queryClient.getQueryData(queryKeys.workflowTransitions.list({ connection_id: "account", project_id: "second" }))).toBeUndefined();

    act(() => { resetProjectScopedStores(); });
    await waitFor(() => { expect(listen).toHaveBeenCalledTimes(2); });
    emit(staleHandler, { transition_id: "stale-transition", label: "stale" });
    expect(queryClient.getQueryData(queryKeys.workflowTransitions.list(getSelectedProjectScope()))).toBeUndefined();
  });
});
