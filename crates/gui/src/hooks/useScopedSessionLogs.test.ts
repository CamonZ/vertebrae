import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { sessionLogs } from "../query/sessionLogs";
import { useScopedSessionLogs } from "./useScopedSessionLogs";

function log(id: string, executionId: string) {
  return {
    id,
    step_execution_id: executionId,
    content: "{}",
    created_at: "2026-01-01T00:00:00.000Z",
  };
}

describe("useScopedSessionLogs", () => {
  beforeEach(() => {
    sessionLogs.reset();
  });

  it("does not rerender for an execution outside the requested scope", () => {
    let renderCount = 0;
    const { result } = renderHook(() => {
      renderCount += 1;
      return useScopedSessionLogs(["e1"]);
    });
    const initialRenderCount = renderCount;

    act(() => {
      sessionLogs.appendLog("e2", log("l2", "e2"));
      sessionLogs.flushPending();
    });

    expect(renderCount).toBe(initialRenderCount);
    expect(result.current).toEqual({});
  });

  it("returns the complete bucket when an execution in scope changes", async () => {
    const { result } = renderHook(() => useScopedSessionLogs(["e1"]));

    act(() => {
      sessionLogs.appendLog("e1", log("l1", "e1"));
      sessionLogs.flushPending();
    });

    await waitFor(()=>{ expect(result.current.e1.logs).toEqual([log("l1", "e1")]); });
    expect(result.current.e1.fallbackCost).toBe(0);
  });
});
