import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { commands } from "../../bindings";
import { useProjectRoots } from "./useProjectRoots";

afterEach(() => {
  vi.restoreAllMocks();
});

const read = (data: string[]) =>
  vi
    .spyOn(commands, "getLocalFileRoots")
    .mockResolvedValue({ status: "ok", data });
const settle = () =>
  act(async () => {
    await Promise.resolve();
  });

it("starts from the project's last roots, reads them again, and keeps their identity when unchanged", async () => {
  const request = read(["/repo", "/repo-tree"]);
  const first = renderHook(() => useProjectRoots("/repo"));
  expect(first.result.current).toEqual([]);
  await settle();
  const roots = first.result.current;
  expect(roots).toEqual(["/repo", "/repo-tree"]);
  first.unmount();

  request.mockResolvedValue({ status: "ok", data: ["/repo", "/repo-tree"] });
  const second = renderHook(({ path }) => useProjectRoots(path), {
    initialProps: { path: "/repo" },
  });
  expect(second.result.current).toBe(roots);
  await settle();
  expect(request).toHaveBeenCalledTimes(2);
  expect(second.result.current).toBe(roots);

  request.mockResolvedValue({ status: "ok", data: ["/other"] });
  second.rerender({ path: "/other" });
  expect(second.result.current).toEqual([]);
  await settle();
  expect(second.result.current).toEqual(["/other"]);
});

it("shows a worktree added since the last read", async () => {
  read(["/grown"]);
  renderHook(() => useProjectRoots("/grown")).unmount();
  await settle();
  read(["/grown", "/grown-tree"]);
  const view = renderHook(() => useProjectRoots("/grown"));
  expect(view.result.current).toEqual(["/grown"]);
  await settle();
  expect(view.result.current).toEqual(["/grown", "/grown-tree"]);
});
