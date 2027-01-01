import { QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands, type Artifact, type ArtifactRevision, type StepEvidence } from "../../bindings";
import { queryClient } from "../../query";
import { projectTargetForScope } from "../../query/projectTarget";
import { selectProjectScope } from "../../stores/projectLifecycle";
import { useUIStore } from "../../stores/uiStore";
import { testProjectScope as scope } from "../../test/projectScope";
import { ArtifactPanelHost } from "./ArtifactPanelHost";

const ID = "11111111-1111-4111-8111-111111111111";
const target = projectTargetForScope(scope);
const ok = <T,>(data: T) => ({ status: "ok" as const, data });

const latest: Artifact = {
  id: ID, filename: "report.md", logical_name: "report", body: "# Latest body", created_at: null, updated_at: null,
  metadata: { version: 1, content_kind: "document", format: "markdown", origin: "test", presentation: "rendered", extensions: {} },
};
const original: ArtifactRevision = {
  artifact_id: ID, revision: 1, filename: "report.md", body: "# Original body",
  written_at: "2027-01-01T06:00:00Z", producing_execution_id: "execution-1",
};

function openVersion() {
  act(() => {
    useUIStore.getState().openArtifactVersion({
      kind: "version", id: ID, target,
      source: { kind: "execution", runId: "run-1", executionId: "execution-1", revision: 1 },
    });
  });
}

beforeEach(() => {
  queryClient.clear();
  selectProjectScope({ scope, same_connection: false });
  useUIStore.getState().resetEntityPanel();
  vi.spyOn(commands, "listTaskArtifacts").mockResolvedValue(ok([latest]));
  vi.spyOn(commands, "findArtifactPresentation").mockResolvedValue(ok(latest));
  vi.spyOn(commands, "getArtifactRevision").mockResolvedValue(ok(original));
  vi.spyOn(commands, "getStepEvidence").mockResolvedValue(ok({
    execution: { id: "execution-1", task_run_id: "run-1", step_name: "build", attempt: 2 },
  } as StepEvidence));
  render(<QueryClientProvider client={queryClient}><ArtifactPanelHost /></QueryClientProvider>);
});

afterEach(() => {
  cleanup();
  useUIStore.getState().resetEntityPanel();
  vi.restoreAllMocks();
});

it("shows what the step wrote beside a ticket that attaches the latest version", async () => {
  act(() => { useUIStore.getState().openTask("task-1", target); });
  openVersion();

  expect(await screen.findByRole("heading", { name: "Original body" })).toBeVisible();
  expect(screen.getByTestId("artifact-version")).toHaveTextContent("Version 1");
  expect(await screen.findByText(/Written by build, attempt 2/)).toBeVisible();
  expect(useUIStore.getState().project.selection).toMatchObject({ type: "task", taskId: "task-1" });
});

it("offers editing for the latest version only", async () => {
  act(() => { useUIStore.getState().openArtifact(ID, target); });
  expect(await screen.findByRole("heading", { name: "Latest body" })).toBeVisible();
  expect(screen.getByText("Latest version")).toBeVisible();
  expect(screen.getByRole("radio", { name: "Edit" })).toBeVisible();

  openVersion();
  expect(await screen.findByRole("heading", { name: "Original body" })).toBeVisible();
  expect(screen.queryByText("Latest version")).toBeNull();
  expect(screen.queryByRole("radio", { name: "Edit" })).toBeNull();
});

it("a run's reading is not replaced by the open ticket's attachment", async () => {
  vi.spyOn(commands, "getRunArtifact").mockResolvedValue(ok({ ...latest, body: "# Read through the run" }));
  act(() => {
    useUIStore.getState().openTask("task-1", target);
    useUIStore.getState().openRunArtifact("run-1", ID, target);
  });

  expect(await screen.findByRole("heading", { name: "Read through the run" })).toBeVisible();
  expect(screen.getByText(/Latest version, linked by run/)).toBeVisible();
});

it("explains a version it could not load and retries", async () => {
  vi.spyOn(commands, "getArtifactRevision")
    .mockResolvedValueOnce({ status: "error", error: { message: "offline" } } as never)
    .mockResolvedValue(ok(original));
  openVersion();

  expect(await screen.findByRole("alert")).toHaveTextContent("Could not load this artifact version.");
  await userEvent.click(screen.getByRole("button", { name: "Retry version" }));
  expect(await screen.findByRole("heading", { name: "Original body" })).toBeVisible();
});
