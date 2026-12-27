import { beforeEach, describe, expect, it, vi } from "vitest";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getConnectionGeneration, initializeProjectScope } from "../stores/projectSelection";
import { gateProjectPath } from "./gateProjectPath";

const mocks = vi.hoisted(() => ({
  getProjects: vi.fn(),
  getCurrentProjectPath: vi.fn(),
}));

vi.mock("../bindings", () => ({ commands: mocks, events: {} }));

describe("gateProjectPath", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    initializeProjectScope(null);
  });

  it("retries non-empty project lists missing projectId and falls back to current project path when scope matches", async () => {
    const other = { slug: "other", project_id: "other", path: "/other" };
    mocks.getProjects
      .mockResolvedValueOnce({ status: "ok", data: [other] })
      .mockResolvedValueOnce({ status: "ok", data: [other, { slug: "repo", project_id: "owner", path: "/owner" }] });
    expect(await gateProjectPath("owner", getConnectionGeneration())).toEqual({ ok: true, path: "/owner" });
    expect(mocks.getProjects).toHaveBeenCalledTimes(2);

    vi.clearAllMocks();
    initializeProjectScope({ connection_id: "conn-1", project_id: "owner" });
    mocks.getProjects.mockResolvedValue({ status: "error", error: "rpc" });
    mocks.getCurrentProjectPath.mockResolvedValueOnce({ status: "ok", data: "/fallback/owner/" });
    expect(await gateProjectPath("owner", getConnectionGeneration())).toEqual({ ok: true, path: "/fallback/owner" });
  });

  it("preserves a non-empty project list when retry fails and reports distinct diagnostics", async () => {
    const other = { slug: "other", project_id: "other", path: "/shared/" };
    initializeProjectScope({ connection_id: "conn-1", project_id: "owner" });
    mocks.getProjects
      .mockResolvedValueOnce({ status: "ok", data: [other] })
      .mockResolvedValueOnce({ status: "error", error: "transient" });
    mocks.getCurrentProjectPath.mockResolvedValueOnce({ status: "ok", data: "/shared" });
    const conflict = await gateProjectPath("owner", getConnectionGeneration());
    expect(conflict).toMatchObject({ ok: false, aborted: false });
    if (!conflict.ok && !conflict.aborted) {
      expect(conflict.message).toContain("Multiple saved projects share");
    }

    vi.clearAllMocks();
    mocks.getProjects.mockResolvedValue({ status: "error", error: "rpc down" });
    const rpcErr = await gateProjectPath("owner", getConnectionGeneration());
    expect(rpcErr).toMatchObject({ ok: false, aborted: false });
    if (!rpcErr.ok && !rpcErr.aborted) {
      expect(rpcErr.message).toContain("Could not load saved projects");
      expect(rpcErr.detail).toContain("rpc down");
    }

    vi.clearAllMocks();
    initializeProjectScope({ connection_id: "conn-1", project_id: "different" });
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [other] });
    const mismatch = await gateProjectPath("owner", getConnectionGeneration());
    expect(mismatch).toMatchObject({ ok: false, aborted: false });
    if (!mismatch.ok && !mismatch.aborted) {
      expect(mismatch.message).toContain("does not match the active project");
    }

    vi.clearAllMocks();
    initializeProjectScope({ connection_id: "conn-1", project_id: "owner" });
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [other] });
    mocks.getCurrentProjectPath.mockResolvedValueOnce({ status: "ok", data: null });
    const missing = await gateProjectPath("owner", getConnectionGeneration());
    expect(missing).toMatchObject({ ok: false, aborted: false });
    if (!missing.ok && !missing.aborted) {
      expect(missing.message).toContain("No saved project path was found");
    }
  });

  it("aborts cleanly when connectionGeneration changes during lookup", async () => {
    mocks.getProjects.mockResolvedValueOnce({ status: "ok", data: [] });
    const gen = getConnectionGeneration();
    const pending = gateProjectPath("owner", gen);
    resetProjectScopedStores();
    expect(await pending).toEqual({ ok: false, aborted: true });
    expect(mocks.getProjects).toHaveBeenCalledTimes(1);
  });
});
