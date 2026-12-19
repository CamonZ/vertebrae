import { createMockStep, testProjectScope } from "../test/test-utils";
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StepTransitionChangedEvent } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { useNotificationStore } from "../stores";

type Handler = (event: { payload: StepTransitionChangedEvent }) => void;
const { handlers, listen } = vi.hoisted(() => ({ handlers: [] as Handler[], listen: vi.fn() }));

vi.mock("../bindings", () => ({
  events: {
    stepTransitionChangedEvent: {
      listen: (handler: Handler) => { handlers.push(handler); listen(handler); return Promise.resolve(() => {}); },
    },
  },
}));

import { useStepTransitionChangeListener } from "./useStepTransitionChangeListener";

const emit = (handler: Handler | undefined, overrides: Partial<StepTransitionChangedEvent> = {}) => {
  if (!handler) throw new Error("handler missing");
  act(() => {
    handler({
      payload: {
        scope: { ...testProjectScope }, transition_id: "t-1", from_step_id: "from",
        to_step_id: "to", label: null, session: null, change_type: "Created", ...overrides,
      },
    });
  });
};

describe("useStepTransitionChangeListener", () => {
  beforeEach(() => {
    resetProjectScopedStores();
    useNotificationStore.getState().clearNotifications();
    handlers.length = 0;
    listen.mockClear();
    queryClient.clear();
  });

  it("applies created/updated/deleted edges to the source step cache and ignores stale listeners after reset", async () => {
    const key = queryKeys.steps.byId(getSelectedProjectScope(), "from");
    queryClient.setQueryData(key, createMockStep({ id: "from", transitions_to: ["other"] }));
    const onChange = vi.fn();
    renderHook(() => { useStepTransitionChangeListener({ onStepTransitionChange: onChange }); });
    await waitFor(() => { expect(listen).toHaveBeenCalledTimes(1); });
    const staleHandler = handlers.at(0);

    emit(staleHandler);
    expect(queryClient.getQueryData(key)).toMatchObject({ transitions_to: ["other", "to"], transition_sessions: {} });
    emit(staleHandler, { change_type: "Updated", session: { mode: "fork", step_id: null } });
    expect(queryClient.getQueryData(key)).toMatchObject({ transitions_to: ["other", "to"], transition_sessions: { to: { mode: "fork", step_id: null } } });
    emit(staleHandler, { change_type: "Deleted" });
    expect(queryClient.getQueryData(key)).toMatchObject({ transitions_to: ["other"], transition_sessions: {} });

    onChange.mockClear();
    act(() => { resetProjectScopedStores(); });
    await waitFor(() => { expect(listen).toHaveBeenCalledTimes(2); });
    emit(staleHandler, { transition_id: "stale-transition", from_step_id: "old-from", to_step_id: "old-to" });
    expect(onChange).not.toHaveBeenCalled();
    expect(useNotificationStore.getState().notifications).toHaveLength(0);
  });
});
