import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands as commandBindings, events } from "../../../bindings";
import { required } from "../../../test/required";
import { useWorktreeWatch } from "./useWorktreeWatch";

const commands = vi.mocked(commandBindings);
vi.mock("../../../bindings", () => ({ commands: { watchWorktree: vi.fn(), unwatchWorktree: vi.fn() }, events: { worktreeChangedEvent: { listen: vi.fn() } } }));
const watch = commands.watchWorktree, stop = commands.unwatchWorktree;
const listen = vi.mocked(events.worktreeChangedEvent.listen), unlisten = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
  watch.mockResolvedValue({ status: "ok", data: "watch-1" }); stop.mockResolvedValue({ status: "ok", data: null }); listen.mockResolvedValue(unlisten);
});

describe("worktree watch ownership", () => {
  it("refreshes only its own watch, stops on unmount, and survives unlisten error", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    unlisten.mockImplementationOnce(() => { throw new Error("unlisten failed"); });
    const refresh = vi.fn(), { unmount } = renderHook(() => useWorktreeWatch("/worktree", refresh));
    await waitFor(() => { expect(refresh).toHaveBeenCalledTimes(1); });
    const emit = (watch_id: string) => { act(() => { required(listen.mock.calls[0])[0]({ event: "worktree-changed-event", id: 1, payload: { watch_id } }); }); };
    emit("other"); expect(refresh).toHaveBeenCalledTimes(1);
    emit("watch-1"); expect(refresh).toHaveBeenCalledTimes(2);
    unmount();
    expect(unlisten).toHaveBeenCalledOnce(); expect(stop).toHaveBeenCalledWith("watch-1"); expect(warn).toHaveBeenCalled();
    emit("watch-1"); expect(refresh).toHaveBeenCalledTimes(2);
    warn.mockRestore();
  });

  it("cleans up late listener or late watch setup after unmount and surfaces startup errors", async () => {
    let doneListen: (v: () => void) => void = () => {};
    listen.mockReturnValueOnce(new Promise((r) => { doneListen = r; }));
    renderHook(() => useWorktreeWatch("/old", vi.fn())).unmount();
    await act(async () => { doneListen(unlisten); });
    expect(unlisten).toHaveBeenCalledOnce(); expect(watch).not.toHaveBeenCalled();
    let doneWatch: (v: Awaited<ReturnType<typeof watch>>) => void = () => {};
    watch.mockReturnValueOnce(new Promise((r) => { doneWatch = r; }));
    const refresh = vi.fn(), late = renderHook(() => useWorktreeWatch("/old", refresh));
    await waitFor(() => { expect(watch).toHaveBeenCalledWith("/old"); });
    late.unmount();
    await act(async () => { doneWatch({ status: "ok", data: "late" }); });
    expect(stop).toHaveBeenCalledWith("late"); expect(refresh).not.toHaveBeenCalled();
    unlisten.mockClear(); watch.mockResolvedValue({ status: "error", error: { message: "watch limit" } });
    const { result } = renderHook(() => useWorktreeWatch("/worktree", vi.fn()));
    await waitFor(() => { expect(result.current).toContain("watch limit"); });
    expect(unlisten).toHaveBeenCalled();
  });
});
