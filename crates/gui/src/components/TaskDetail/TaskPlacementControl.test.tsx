import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  DaemonCommandError,
  Obstacle,
  PlacementChange,
  PlacementOutcome,
  TaskPlacement,
} from "../../bindings";
import { queryClient } from "../../query";
import { blockingStep } from "../../test/blockingStep";
import { deferred } from "../../test/deferred";
import { chooseDropdownValue } from "../../test/dropdown";
import { createMockTask, render } from "../../test/test-utils";
import { TaskPlacementControl } from "./TaskPlacementControl";

const CONNECTION = "identity-a";
const NAMES: Record<string, string> = { studio: "Studio", attic: "Attic" };

interface Placed {
  pin: string | null;
  at: string | null;
  requirements: string[];
  running: boolean;
}

/** Sacrum: a Mac with Xcode (studio), a Linux machine (attic), and the tasks. */
const sacrum = vi.hoisted(() => ({
  tasks: new Map<string, Placed>(),
  enforced: true,
  readError: null as DaemonCommandError | null,
  saveError: null as DaemonCommandError | null,
  unanswered: new Set<string>(),
  /** Replaces what stands in the way at a location. */
  obstacles: new Map<string, Obstacle[]>(),
  gate: Promise.resolve(),
  changes: [] as { ids: string[]; change: PlacementChange }[],
}));

function placementOf(id: string): TaskPlacement {
  const task = sacrum.tasks.get(id);
  if (!task) throw new Error(`unknown task ${id}`);

  const obstacles = (location: string): Obstacle[] =>
    sacrum.obstacles.get(location) ??
    (location === "attic" && task.requirements.includes("tool:xcode")
      ? [{ kind: "missing_capability", requirement: "tool:xcode" }]
      : []);
  return {
    task_id: id,
    key: id,
    title: `Title of ${id}`,
    requested: task.pin ? { kind: "pinned", location_id: task.pin } : { kind: "automatic" },
    resolved: task.at ? { daemon_id: `${task.at}-daemon`, location_id: task.at, name: NAMES[task.at] ?? null } : null,
    worktree_path: null,
    requirements: task.requirements,
    requirements_enforced: sacrum.enforced,
    has_active_run: task.running,
    candidates: ["studio", "attic"].map((location) => ({
      location_id: location,
      name: NAMES[location] ?? location,
      considered: (!task.pin || task.pin === location) && (!task.at || task.at === location),
      last_reported_at: new Date(Date.now() - 180_000).toISOString(),
      obstacles: obstacles(location),
    })),
  };
}

function refusal(task: Placed, pin: string | null, released: boolean): PlacementOutcome | null {
  if (task.running) return { kind: "refused", reason: { kind: "active_run" } };

  const staysElsewhere = pin && task.at && task.at !== pin && !released;
  return staysElsewhere ? { kind: "refused", reason: { kind: "workspace_elsewhere" } } : null;
}

function place(id: string, change: PlacementChange): PlacementOutcome {
  const task = sacrum.tasks.get(id);
  if (!task || sacrum.unanswered.has(id)) return { kind: "unconfirmed" };

  const pin = change.requested?.kind === "pinned" ? change.requested.location_id : null;
  const refused = refusal(task, pin, change.release_workspace);
  if (refused) return refused;

  if (change.requested) task.pin = pin;
  if (change.requirements) task.requirements = change.requirements;
  if (change.release_workspace) task.at = null;
  return { kind: "saved" };
}

vi.mock("../../bindings", () => ({
  commands: {
    getSacrumConnectionIdentity: () => Promise.resolve({ status: "ok", data: "identity-a" }),
    listTaskPlacements: (_: string, ids: string[]) =>
      Promise.resolve(
        sacrum.readError
          ? { status: "error", error: sacrum.readError }
          : { status: "ok", data: { connection_id: "identity-a", placements: ids.map(placementOf) } }
      ),
    placeTasks: async (_: string, ids: string[], change: PlacementChange) => {
      await sacrum.gate;
      sacrum.changes.push({ ids, change });
      if (sacrum.saveError) return { status: "error", error: sacrum.saveError };
      const results = ids.map((id) => ({ task_id: id, outcome: place(id, change) }));
      return { status: "ok", data: { connection_id: CONNECTION, results } };
    },
  },
}));

const EPIC = createMockTask({ id: "VTB-0", key: "VTB-0", title: "Epic", level: "epic" });
const TICKETS = [1, 2, 3, 4, 5, 6].map((number) =>
  createMockTask({ id: `VTB-${String(number)}`, key: `VTB-${String(number)}`, title: `Ticket ${String(number)}`, parent_id: "VTB-0" })
);
const OTHER = createMockTask({ id: "VTB-9", key: "VTB-9", title: "Unrelated work" });

const set = (id: string, change: Partial<Placed>) => {
  sacrum.tasks.set(id, { pin: null, at: null, requirements: [], running: false, ...change });
};

/** What each listed task shows as requested and assigned. */
const shown = () =>
  Object.fromEntries(
    screen.getAllByTestId(/^placement-row-/).map((row) => {
      const [, ...cells] = within(row).getAllByRole("cell").map((cell) => cell.textContent);
      return [String(row.dataset.testid).replace("placement-row-", ""), cells.join(" / ")];
    })
  );
const row = (id: string) => within(screen.getByTestId(`placement-row-${id}`));
const box = (id: string) => screen.getByRole("checkbox", { name: id });
const saveButton = () => screen.getByRole("button", { name: /^Save/ });

async function open(task = EPIC, subtasks = TICKETS) {
  const user = userEvent.setup();
  render(<TaskPlacementControl task={task} subtasks={subtasks} allTasks={[EPIC, ...TICKETS, OTHER]} />);
  await user.click(await screen.findByRole("button", { name: /^Location:/ }));
  await waitFor(() => { expect(box(task.id)).toBeEnabled(); });
  return user;
}

async function assign(user: ReturnType<typeof userEvent.setup>, ids: string[], location: string) {
  for (const id of ids) {
    if (!(box(id) as HTMLInputElement).checked) await user.click(box(id));
  }
  chooseDropdownValue(screen.getByRole("button", { name: "Location" }), location);
  await user.click(saveButton());
}

describe("TaskPlacementControl", () => {
  beforeEach(() => {
    queryClient.clear();
    Object.assign(sacrum, { enforced: true, readError: null, saveError: null, gate: Promise.resolve(), changes: [] });
    sacrum.unanswered.clear();
    sacrum.obstacles.clear();
    sacrum.tasks.clear();
    for (const { id } of [EPIC, ...TICKETS, OTHER]) set(id, {});
  });

  it("links to the task's work once a location holds it", async () => {
    const task = createMockTask({ id: "VTB-1", project_id: "project-1" });
    const { unmount } = render(<TaskPlacementControl task={task} subtasks={[]} allTasks={[task]} />);
    await screen.findByRole("button", { name: /^Location:/ });
    expect(screen.queryByRole("link")).toBeNull();
    unmount();

    queryClient.clear();
    set("VTB-1", { at: "attic" });
    render(<TaskPlacementControl task={task} subtasks={[]} allTasks={[task]} />);
    expect(await screen.findByRole("link", { name: "View work" }))
      .toHaveAttribute("href", "/daemons/locations/attic/projects/project-1/tasks/VTB-1");
  });

  it.each([false, true])("names the step that waits for a provider (running: %s)", async (running) => {
    const task = createMockTask({ id: "VTB-1" });
    set("VTB-1", { at: "attic", running });
    sacrum.obstacles.set("attic", [{ kind: "cannot_launch", steps: [blockingStep({ problem: "unavailable" })] }]);

    render(<TaskPlacementControl task={task} subtasks={[]} allTasks={[task]} />);

    expect(await screen.findByRole("status")).toHaveTextContent(
      `Cannot ${running ? "continue" : "start"} at Attic ` +
        "(Ticket › Implement: antigravity_wf through acp is not installed, configured or signed in there)"
    );
  });

  it("assigns tickets 1, 2, 5 to one location and 3, 4, 6 to another", async () => {
    const user = await open();
    await user.click(box("VTB-0"));

    await assign(user, ["VTB-1", "VTB-2", "VTB-5"], "studio");
    expect(await screen.findByText("Saved 3 of 3.")).toBeInTheDocument();
    await assign(user, ["VTB-3", "VTB-4", "VTB-6"], "attic");

    await waitFor(() => {
      expect(shown()).toEqual({
        "VTB-0": "Automatic / Not yet",
        "VTB-1": "Studio / Not yet",
        "VTB-2": "Studio / Not yet",
        "VTB-3": "Attic / Not yet",
        "VTB-4": "Attic / Not yet",
        "VTB-5": "Studio / Not yet",
        "VTB-6": "Attic / Not yet",
      });
    });
    expect(sacrum.changes.map(({ ids }) => ids)).toEqual([
      ["VTB-1", "VTB-2", "VTB-5"],
      ["VTB-3", "VTB-4", "VTB-6"],
    ]);
  });

  it("reports each task of a partial failure and keeps only the unsaved ones selected", async () => {
    set("VTB-2", { at: "attic" });
    sacrum.unanswered.add("VTB-3");
    const user = await open();
    await user.click(box("VTB-0"));

    await assign(user, ["VTB-1", "VTB-2", "VTB-3"], "studio");

    expect(await screen.findByText(/^Saved 1 of 3\./)).toBeInTheDocument();
    expect(row("VTB-1").getByText("Saved")).toBeInTheDocument();
    expect(row("VTB-2").getByText(/assigned to another location/)).toBeInTheDocument();
    expect(row("VTB-3").getByText(/did not confirm/)).toBeInTheDocument();
    expect(box("VTB-1")).not.toBeChecked();
    expect(box("VTB-2")).toBeChecked();
    expect(box("VTB-3")).toBeChecked();
    expect(shown()).toMatchObject({ "VTB-1": "Studio / Not yet", "VTB-2": "Automatic / Attic" });
  });

  it("moves a task away from its worktree only when told to leave it behind", async () => {
    set("VTB-1", { at: "attic" });
    const user = await open(TICKETS[0], []);
    expect(screen.queryByRole("checkbox", { name: /Leave existing worktrees/ })).not.toBeInTheDocument();

    await assign(user, [], "studio");
    expect(await screen.findByText(/^Saved 0 of 1\./)).toBeInTheDocument();
    expect(shown()).toEqual({ "VTB-1": "Automatic / Attic" });

    await user.click(screen.getByRole("checkbox", { name: /Leave existing worktrees behind \(1 task\)/ }));
    await user.click(saveButton());
    await waitFor(() => { expect(shown()).toEqual({ "VTB-1": "Studio / Not yet" }); });
    expect(sacrum.changes.map(({ change }) => change.release_workspace)).toEqual([false, true]);
  });

  it("shows where Xcode work can start, and that a pin elsewhere is blocked", async () => {
    const user = await open(TICKETS[0], []);
    expect(row("VTB-1").getByText("Can start at Studio, Attic")).toBeInTheDocument();

    await user.type(screen.getByRole("textbox", { name: "Requirements" }), "Tool:Xcode");
    await user.click(saveButton());
    expect(await row("VTB-1").findByText("Can start at Studio")).toBeInTheDocument();
    expect(sacrum.changes[0]?.change).toEqual({ requested: null, requirements: ["tool:xcode"], release_workspace: false });

    await user.click(box("VTB-1"));
    chooseDropdownValue(screen.getByRole("button", { name: "Location" }), "attic");
    expect(screen.getByText(/cannot start at Attic now: does not have tool:xcode/)).toBeInTheDocument();
    await user.click(saveButton());

    expect(await row("VTB-1").findByText("Cannot start at Attic (does not have tool:xcode)")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.getByRole("button", { name: "Location: Only Attic" })).toHaveFocus();
    expect(screen.getByText("Cannot start at Attic (does not have tool:xcode)")).toBeInTheDocument();
  });

  it("announces why a task has to wait, and shows the age of the reports quietly", async () => {
    sacrum.obstacles.set("studio", [{ kind: "insufficient_resources", resources: ["memory_mib"] }]);
    sacrum.obstacles.set("attic", [{ kind: "checkout_missing" }]);
    const task = createMockTask({ id: "VTB-1" });
    render(<TaskPlacementControl task={task} subtasks={[]} allTasks={[task]} />);

    await screen.findByText("Cannot start at Studio (not enough free memory)");
    expect(screen.getByRole("status")).toHaveTextContent(/^Cannot start at Studio \(not enough free memory\)$/);
    expect(screen.getByText("Studio last reported 3m ago.")).toBeInTheDocument();

    sacrum.obstacles.set("studio", [{ kind: "checkout_missing" }]);
    await queryClient.invalidateQueries();
    await waitFor(() => { expect(screen.getByRole("status")).toHaveTextContent(/Vertebrae does not clone one/); });
    expect(screen.queryByText(/last reported/)).not.toBeInTheDocument();

    sacrum.obstacles.set("studio", []);
    await queryClient.invalidateQueries();
    await waitFor(() => { expect(screen.getByRole("status")).toBeEmptyDOMElement(); });
  });

  it("says when the project ignores requirements", async () => {
    sacrum.enforced = false;
    set("VTB-1", { requirements: ["tool:xcode"] });
    await open(TICKETS[0], []);
    expect(screen.getByText(/does not enforce requirements/)).toBeInTheDocument();
  });

  it("cannot change a running task", async () => {
    set("VTB-1", { running: true, at: "studio" });
    await open();
    expect(box("VTB-1")).toBeDisabled();
    expect(row("VTB-1").getByText(/location cannot change/)).toBeInTheDocument();
  });

  it("adds any other task to the selection", async () => {
    const user = await open(TICKETS[0], []);
    await user.click(screen.getByRole("button", { name: "Add a task…" }));
    await user.type(screen.getByRole("combobox"), "unrelated{Enter}");
    await waitFor(() => { expect(box("VTB-9")).toBeChecked(); });
    expect(screen.getByRole("button", { name: "Add a task…" })).toHaveFocus();

    await assign(user, [], "studio");
    await waitFor(() => { expect(shown()).toEqual({ "VTB-1": "Studio / Not yet", "VTB-9": "Studio / Not yet" }); });
  });

  it("cannot be closed or repeated while saving", async () => {
    const pending = deferred<undefined>();
    sacrum.gate = pending.promise;
    const user = await open(TICKETS[0], []);
    await assign(user, [], "studio");

    expect(saveButton()).toBeDisabled();
    await user.keyboard("{Escape}");
    expect(screen.getByRole("dialog")).toBeInTheDocument();

    pending.resolve(undefined);
    expect(await screen.findByText("Saved 1 of 1.")).toBeInTheDocument();
    expect(sacrum.changes).toHaveLength(1);
  });

  it("keeps the selection when nothing could be sent", async () => {
    sacrum.saveError = { code: "unavailable", message: "Sacrum could not be reached." };
    const user = await open(TICKETS[0], []);
    await assign(user, [], "studio");

    expect(await screen.findByRole("alert")).toHaveTextContent("Not saved. Sacrum could not be reached.");
    expect(box("VTB-1")).toBeChecked();
  });

  it("stays out of the way on a Sacrum without placement, but reports a failed read", async () => {
    sacrum.readError = { code: "locations_unsupported", message: "unsupported" };
    const { container, unmount } = render(<TaskPlacementControl task={EPIC} subtasks={[]} allTasks={[]} />);
    await waitFor(() => { expect(queryClient.isFetching()).toBe(0); });
    expect(container).toBeEmptyDOMElement();
    unmount();
    queryClient.clear();

    sacrum.readError = { code: "unavailable", message: "Sacrum could not be reached." };
    render(<TaskPlacementControl task={EPIC} subtasks={[]} allTasks={[]} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("The location could not be read.");
  });
});
