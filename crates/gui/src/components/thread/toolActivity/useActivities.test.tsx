import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { commands, type ActivityInput } from "../../../bindings";
import type { ToolMessage } from "../types";
import { associationSyntax, useActivities } from "./useActivities";

vi.mock("../../../bindings", () => ({ commands: { analyzeToolActivities: vi.fn() } }));

const analyze = vi.mocked(commands.analyzeToolActivities);
const mkCall = (cmd: string): ToolMessage => ({
  evt: cmd, type: "tool", status: "done",
  activityInput: { name: "exec_command", input: { cmd, ignored: "raw only" } },
});
const ok = (...sources: string[]) => ({
  status: "ok" as const,
  data: sources.map((source) => ({ operations: [{ source, activities: ["checks"], relationships: [] }] })),
});

beforeEach(() => { analyze.mockReset(); });

it("batches projected calls, ignores result-only updates, and reuses completed rows on append", async () => {
  analyze.mockResolvedValueOnce(ok("a", "b"));
  const view = renderHook(({ calls }) => useActivities(calls), { initialProps: { calls: [mkCall("a"), mkCall("b")] } });
  expect(view.result.current.map((r) => r.analysisState)).toEqual(["loading", "loading"]);
  await waitFor(() => { expect(view.result.current).toEqual(ok("a", "b").data); });
  expect(analyze).toHaveBeenCalledExactlyOnceWith([
    { name: "exec_command", input: { cmd: "a" } },
    { name: "exec_command", input: { cmd: "b" } },
  ]);

  view.rerender({ calls: [{ ...mkCall("a"), recordedResult: "done" }, mkCall("b")] });
  expect(analyze).toHaveBeenCalledTimes(1);

  let resolveNext: ((v: Awaited<ReturnType<typeof analyze>>) => void) | undefined;
  analyze.mockReturnValueOnce(new Promise((r) => { resolveNext = r; }));
  view.rerender({ calls: [mkCall("a"), mkCall("b"), mkCall("c")] });
  expect(view.result.current.at(0)).toEqual(ok("a").data.at(0));
  expect(view.result.current.at(2)?.analysisState).toBe("loading");
  await act(async () => { resolveNext?.(ok("c")); await Promise.resolve(); });
  expect(view.result.current).toEqual(ok("a", "b", "c").data);
});

it("handles oversized inputs, command/IPC errors, retry, and associationSyntax", async () => {
  analyze
    .mockResolvedValueOnce(ok("small"))
    .mockResolvedValueOnce({ status: "error", error: { message: "queue full" } })
    .mockRejectedValueOnce(new Error("IPC down"))
    .mockResolvedValueOnce(ok("a"));

  const big = renderHook(() => useActivities([mkCall("x".repeat(131_073)), mkCall("small")]));
  await waitFor(() => { expect(big.result.current.at(1)).toEqual(ok("small").data.at(0)); });
  expect(big.result.current.at(0)?.analysisState).toBe("unavailable");

  const retry = renderHook(({ token }) => useActivities([mkCall("a")], token), { initialProps: { token: 0 } });
  await waitFor(() => { expect(retry.result.current.at(0)?.operations.at(0)?.unresolved).toBe("queue full"); });
  retry.rerender({ token: 1 });
  await waitFor(() => { expect(retry.result.current.at(0)?.operations.at(0)?.unresolved).toBe("IPC down"); });
  retry.rerender({ token: 2 });
  await waitFor(() => { expect(retry.result.current).toEqual(ok("a").data); });

  const input: ActivityInput = { name: "exec_command", input: { cmd: "vtb add" } };
  analyze.mockResolvedValueOnce(ok("vtb add"));
  await expect(associationSyntax(input)).resolves.toEqual(ok("vtb add").data.at(0));
});
