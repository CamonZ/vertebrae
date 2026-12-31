import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type RunArtifact } from "../../../bindings";
import { queryClient } from "../../../query";
import { applyArtifactChanges } from "../../../query/artifactChanges";
import { projectTargetForScope } from "../../../query/projectTarget";
import { useUIStore } from "../../../stores/uiStore";
import { testProjectScope as scope } from "../../../test/projectScope";
import { RunArtifactsMenu } from "./RunArtifactsMenu";

const report: RunArtifact = { artifact_id: "artifact-1", filename: "report.md", logical_name: "report/final" };
const notes: RunArtifact = { artifact_id: "artifact-2", filename: "notes.md", logical_name: null };
const ok = (data: RunArtifact[]) => ({ status: "ok" as const, data });

describe("RunArtifactsMenu", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    queryClient.clear();
  });

  it("opens a run's artifact in the run's project", async () => {
    vi.spyOn(commands, "getRunArtifacts").mockResolvedValue(ok([report, notes]));
    render(<RunArtifactsMenu runId="run-1" scope={scope} />);

    await userEvent.click(await screen.findByRole("button", { name: "Run artifacts, 2 artifacts" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "report.md" }));

    expect(useUIStore.getState().project.artifact).toMatchObject({
      kind: "file", id: "artifact-1", source: { kind: "run", runId: "run-1" }, target: projectTargetForScope(scope),
    });
  });

  it("refreshes for this account's artifact events only", async () => {
    const read = vi.spyOn(commands, "getRunArtifacts").mockResolvedValue(ok([report]));
    render(<RunArtifactsMenu runId="run-1" scope={scope} />);
    await screen.findByRole("button", { name: "Run artifacts, 1 artifact" });

    const change = { artifactId: "artifact-2", taskIds: [], changeType: "Updated" as const, fileChanged: false };
    await act(async () => {
      applyArtifactChanges([{ ...change, scope: { ...scope, connection_id: "other" } } as never]);
      await Promise.resolve();
    });
    expect(read).toHaveBeenCalledOnce();

    read.mockResolvedValue(ok([report, notes]));
    act(() => { applyArtifactChanges([{ ...change, scope } as never]); });
    expect(await screen.findByRole("button", { name: "Run artifacts, 2 artifacts" })).toBeVisible();
  });

  it("reports a failed read and retries it", async () => {
    vi.spyOn(commands, "getRunArtifacts")
      .mockResolvedValueOnce({ status: "error", error: { message: "offline" } } as never)
      .mockResolvedValue(ok([]));
    render(<RunArtifactsMenu runId="run-1" scope={scope} />);

    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load artifacts.");
    await userEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => { expect(screen.queryByRole("alert")).toBeNull(); });
  });
});
