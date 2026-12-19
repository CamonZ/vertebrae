import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { sessionLogs } from "../query/sessionLogs";
import { useScopedSessionLogs } from "./useScopedSessionLogs";

const log = (id: string, step_execution_id: string) => ({ id, step_execution_id, content: "{}", created_at: "2026-01-01T00:00:00.000Z" });

describe("useScopedSessionLogs", () => {
  beforeEach(() => { sessionLogs.reset(); });

  it("ignores out-of-scope logs without rerendering and returns the bucket when in-scope logs arrive", async () => {
    let renders = 0;
    const { result } = renderHook(() => { renders += 1; return useScopedSessionLogs(["e1"]); });
    const initial = renders;

    act(() => { sessionLogs.appendLog("e2", log("l2", "e2")); sessionLogs.flushPending(); });
    expect(renders).toBe(initial);
    expect(result.current).toEqual({});

    act(() => { sessionLogs.appendLog("e1", log("l1", "e1")); sessionLogs.flushPending(); });
    await waitFor(() => { expect(result.current).toEqual({ e1: { logs: [log("l1", "e1")], fallbackCost: 0 } }); });
  });
});
