import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  commands,
  type ArtifactVersion,
  type Evidence,
  type ExecutionStatus,
  type StepEvidence,
} from "../../../bindings";
import { queryClient } from "../../../query";
import { reloadExecutionHistory } from "../../../query/runHistoryQueries";
import { useUIStore } from "../../../stores/uiStore";
import { testProjectScope as scope } from "../../../test/projectScope";
import { StepArtifactsMenu } from "./StepArtifactsMenu";

const at = "2027-01-01T06:00:00Z";
const offline = { status: "error", error: { message: "offline" } } as never;
const second: ArtifactVersion = { artifact_id: "report", revision: 2, filename: "report.md", written_at: at };

function evidence(artifacts: Evidence<ArtifactVersion[]>, status: ExecutionStatus = "completed") {
  return {
    status: "ok" as const,
    data: { execution: { id: "execution-1", task_run_id: "run-1", status }, artifacts } as StepEvidence,
  };
}

const renderMenu = () => render(<StepArtifactsMenu scope={scope} runId="run-1" executionId="execution-1" />);

describe("StepArtifactsMenu", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    queryClient.clear();
    useUIStore.getState().resetEntityPanel();
  });

  it("opens the version the step wrote", async () => {
    vi.spyOn(commands, "getStepEvidence").mockResolvedValue(evidence({ state: "recorded", value: [second] }));
    renderMenu();

    await userEvent.click(await screen.findByRole("button", { name: "Wrote 1 artifact" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "report.md · version 2" }));

    expect(useUIStore.getState().project.artifact).toEqual({
      kind: "version",
      id: "report",
      source: { kind: "execution", runId: "run-1", executionId: "execution-1", revision: 2 },
      target: { kind: "project", scope },
    });
  });

  it("says so when a finished step has no recorded artifact", async () => {
    vi.spyOn(commands, "getStepEvidence").mockResolvedValue(evidence({ state: "not_recorded" }));
    renderMenu();

    expect(await screen.findByText("No artifact recorded")).toBeVisible();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it.each<[string, ReturnType<typeof evidence>]>([
    ["is still running", evidence({ state: "not_recorded" }, "in_progress")],
    ["never writes artifacts", evidence({ state: "not_applicable" })],
  ])("claims nothing for a step that %s", async (_name, reply) => {
    const read = vi.spyOn(commands, "getStepEvidence").mockResolvedValue(reply);
    const { container } = renderMenu();

    await waitFor(() => { expect(queryClient.isFetching()).toBe(0); });
    expect(read).toHaveBeenCalledOnce();
    expect(container).toBeEmptyDOMElement();
  });

  it("does not report a missing artifact it could not check, and retries", async () => {
    const read = vi.spyOn(commands, "getStepEvidence").mockResolvedValue(evidence({ state: "not_recorded" }));
    renderMenu();
    await screen.findByText("No artifact recorded");

    read.mockResolvedValue(offline);
    act(() => { reloadExecutionHistory(scope, "run-1", "execution-1"); });
    expect(await screen.findByText("Could not load artifacts.")).toBeVisible();

    read.mockResolvedValue(evidence({ state: "recorded", value: [second] }));
    await userEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("button", { name: "Wrote 1 artifact" })).toBeVisible();
  });
});
