import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StepChangedEvent } from "../bindings";
import { createMockStep, testProjectScope } from "../test/test-utils";
import { queryClient, queryKeys } from "../query";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { useNotificationStore } from "../stores";

let handler: ((event: { payload: StepChangedEvent }) => void) | null = null;
const { listen } = vi.hoisted(() => ({ listen: vi.fn() }));
vi.mock("../bindings", () => ({ events: { stepChangedEvent: { listen } } }));

import { useStepChangeListener } from "./useStepChangeListener";

function deliver(overrides: Partial<StepChangedEvent>) {
  const cb = handler;
  if (!cb) throw new Error("handler missing");
  act(() => {
    cb({
      payload: {
        scope: { ...testProjectScope }, step_id: "step-1", workflow_id: "workflow-1",
        change_type: "Updated", step: null, includes_transitions: true, ...overrides,
      },
    });
  });
}

describe("useStepChangeListener", () => {
  beforeEach(() => {
    resetProjectScopedStores();
    queryClient.clear();
    useNotificationStore.getState().clearNotifications();
    handler = null;
    listen.mockClear().mockImplementation((next: (event: { payload: StepChangedEvent }) => void) => {
      handler = next;
      return Promise.resolve(() => {});
    });
  });

  it("upserts, deletes, isolates project scopes, preserves cached edges, and skips uncached sparse steps", async () => {
    const scope = getSelectedProjectScope();
    const background = { ...testProjectScope, project_id: "project-b" };
    const retired = { ...testProjectScope, connection_id: "retired" };
    const onUpdated = vi.fn();
    renderHook(() => { useStepChangeListener({ onUpdated }); });
    await waitFor(() => { expect(listen).toHaveBeenCalled(); });

    const step = createMockStep({ id: "step-1", name: "Renamed" });
    deliver({ step_id: "step-1", workflow_id: step.workflow_id, step });
    expect(queryClient.getQueryData(queryKeys.steps.byId(scope, "step-1"))).toEqual(step);
    expect(onUpdated).toHaveBeenCalledWith(step);
    expect(useNotificationStore.getState().notifications).toEqual([]);

    deliver({ step_id: "step-1", workflow_id: step.workflow_id, change_type: "Deleted", includes_transitions: false });
    expect(queryClient.getQueryData(queryKeys.steps.byId(scope, "step-1"))).toBeUndefined();

    onUpdated.mockClear();
    const local = createMockStep({ id: "shared", name: "Local" });
    for (const s of [background, retired]) queryClient.setQueryData(queryKeys.steps.byId(s, "shared"), local);
    deliver({ scope: { ...background }, step_id: "shared", workflow_id: local.workflow_id, step: { ...local, name: "Bg" } });
    deliver({ scope: { ...retired }, step_id: "shared", workflow_id: local.workflow_id, step: { ...local, name: "Ret" } });
    deliver({ scope: { ...testProjectScope }, step_id: "shared", workflow_id: local.workflow_id, step: { ...local, name: "Sel" } });
    expect(onUpdated.mock.calls).toEqual([[{ ...local, name: "Sel" }]]);
    expect(queryClient.getQueryData(queryKeys.steps.byId(background, "shared"))).toMatchObject({ name: "Bg" });
    expect(queryClient.getQueryData(queryKeys.steps.byId(retired, "shared"))).toEqual(local);

    const key = queryKeys.steps.byId(scope, "step-1");
    queryClient.setQueryData(key, createMockStep({ id: "step-1", transitions_to: ["step-2", "step-3"], transition_sessions: { "step-2": { mode: "fork", step_id: null } } }));
    deliver({ step_id: "step-1", step: createMockStep({ id: "step-1", name: "Renamed", transitions_to: [], transition_sessions: {} }), includes_transitions: false });
    expect(queryClient.getQueryData(key)).toMatchObject({ name: "Renamed", transitions_to: ["step-2", "step-3"], transition_sessions: { "step-2": { mode: "fork", step_id: null } } });

    deliver({ step_id: "step-9", change_type: "Created", step: createMockStep({ id: "step-9", transitions_to: [] }), includes_transitions: false });
    expect(queryClient.getQueryData(queryKeys.steps.byId(scope, "step-9"))).toBeUndefined();
  });
});
