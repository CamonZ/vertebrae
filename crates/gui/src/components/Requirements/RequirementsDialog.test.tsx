import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DaemonCommandError } from "../../bindings";
import { queryClient } from "../../query";
import { chooseDropdownValue } from "../../test/dropdown";
import { NOTHING, resetSacrum, sacrum } from "../../test/fakeRequirements";
import { render } from "../../test/test-utils";
import { ProjectRequirements } from "./ProjectRequirements";
import { RequirementsDialog } from "./RequirementsDialog";

vi.mock("../../bindings", async () => ({ commands: (await import("../../test/fakeRequirements")).commands }));

const button = (name: string | RegExp) => screen.getByRole("button", { name });
const press = (name: string | RegExp) => userEvent.click(button(name));
const type = (label: string, value: string) => { fireEvent.change(screen.getByLabelText(label), { target: { value } }); };
const changes = () => within(screen.getByRole("region", { name: "What changes" }));

const changed = async (text: string) => {
  await screen.findByText("Studio");
  return changes().getByText(text);
};

async function openProject() {
  render(<ProjectRequirements projectId="project" />);
  await userEvent.click(await screen.findByRole("button", { name: "Edit requirements…" }));
  await screen.findByRole("button", { name: "Review changes" });
}

describe("the requirements dialog", () => {
  beforeEach(() => {
    queryClient.clear();
    resetSacrum();
  });

  it("shows what a project's change means before anything is saved", async () => {
    await openProject();
    expect(screen.getByText(/only permission/)).toBeInTheDocument();

    await userEvent.click(screen.getByRole("checkbox", { name: "Enforce requirements" }));
    await press("Add a requirement");
    type("Requirement 1: name", "rust");
    type("Requirement 1: lowest version", "1.85");
    await press("Add an alternative to Requirement 1");
    chooseDropdownValue(button("Requirement 1, alternative 2: kind"), "service");
    type("Requirement 1, alternative 2: name", "docker");
    await press("Reserve a resource");
    type("Resource 1: amount", "4");
    await press("Review changes");

    expect(await screen.findByText("Studio")).toBeInTheDocument();
    expect(changes().getByText("tool:rust >=1.85 or service:docker")).toBeInTheDocument();
    expect(changes().getByText("cpu_cores:4")).toBeInTheDocument();
    expect(changes().getByText(/After: Only allowed locations/)).toBeInTheDocument();
    expect(sacrum.saved).toEqual([]);

    await press("Save");

    expect(await screen.findByText("Saved. Running work stays where it is.")).toBeInTheDocument();
    expect(sacrum.saved).toEqual([{
      kind: "project",
      project_id: "project",
      enforcement: { locations: false, capabilities: true },
      policy: {
        repository_ids: [],
        requirements: [{ any_of: [
          { kind: "tool", name: "rust", minimum_version: "1.85", below_version: null },
          { kind: "service", name: "docker", minimum_version: null, below_version: null },
        ] }],
        resources: [{ name: "cpu_cores", amount: 4 }],
      },
    }]);

    await press("Done");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(button("Edit requirements…")).toHaveFocus();
    expect(screen.getByText(/^Only allowed locations/)).toBeInTheDocument();
  });

  it("reads back what was saved and removes single parts of it", async () => {
    sacrum.policy = {
      ...NOTHING,
      requirements: ["rust", "node"].map((name) => ({
        any_of: [{ kind: "tool", name, minimum_version: null, below_version: null }],
      })),
    };
    await openProject();

    expect(screen.getByLabelText("Requirement 2: name")).toHaveValue("node");
    await press("Remove Requirement 1");
    await press("Review changes");

    expect(await changed("tool:rust")).toBeInTheDocument();
    expect(changes().queryByText("tool:node")).not.toBeInTheDocument();
  });

  it("offers nothing to save without a change or while a row is incomplete", async () => {
    await openProject();
    await press("Review changes");
    expect(await screen.findByText(/Nothing\. This is what is saved already/)).toBeInTheDocument();
    expect(button("Save")).toBeDisabled();

    await press("Back");
    await press("Add a requirement");
    await press("Review changes");
    expect(screen.getByRole("alert")).toHaveTextContent("Fill in the empty names");
    expect(screen.getByLabelText("Requirement 1: name")).toBeInvalid();
  });

  it.each([
    [{ code: "unknown_refusal", message: "forbidden" }, /^Not saved\. This account may not/],
    [{ code: "ambiguous_transport", message: "timed out" }, /did not confirm/],
  ] as [DaemonCommandError, RegExp][])("keeps the draft after a failed save: %o", async (error, message) => {
    sacrum.saveError = error;
    await openProject();
    await userEvent.click(screen.getByRole("checkbox", { name: "Enforce locations" }));
    await press("Review changes");
    await screen.findByText("Studio");
    await press("Save");

    expect(await screen.findByRole("alert")).toHaveTextContent(message);
    await press("Back");
    expect(screen.getByRole("checkbox", { name: "Enforce locations" })).toBeChecked();
  });

  it("says when only the requirements were saved and lets the rest be saved again", async () => {
    sacrum.enforcementError = "forbidden";
    await openProject();
    await userEvent.click(screen.getByRole("checkbox", { name: "Enforce requirements" }));
    await press("Reserve a resource");
    type("Resource 1: amount", "4");
    await press("Review changes");
    await screen.findByText("Studio");
    await press("Save");

    expect(await screen.findByRole("alert")).toHaveTextContent(/requirements are saved, but what is enforced is not: forbidden/);
    expect(changes().queryByText("cpu_cores:4")).not.toBeInTheDocument();

    sacrum.enforcementError = null;
    await press("Save");
    expect(await screen.findByText(/^Saved\./)).toBeInTheDocument();
  });

  it("names why no machine is eligible", async () => {
    sacrum.online = false;
    await openProject();
    await press("Review changes");

    expect(await screen.findByText("Not eligible")).toBeInTheDocument();
    expect(screen.getByText("offline")).toBeInTheDocument();
    expect(screen.getByTestId("requirements-warnings")).toHaveTextContent("No machine is eligible");
  });

  it("asks before it discards edits", async () => {
    await openProject();
    await userEvent.click(screen.getByRole("checkbox", { name: "Enforce locations" }));

    await userEvent.keyboard("{Escape}");
    await userEvent.click(await screen.findByRole("button", { name: "Keep editing" }));
    expect(screen.getByRole("checkbox", { name: "Enforce locations" })).toBeChecked();

    await press("Close");
    await userEvent.click(await screen.findByRole("button", { name: "Discard" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(sacrum.saved).toEqual([]);
  });

  it("declares a repository without a login and without submitting the panel around it", async () => {
    const submitPanel = vi.fn();
    render(<form onSubmit={submitPanel}><ProjectRequirements projectId="project" /></form>);
    await userEvent.click(await screen.findByRole("button", { name: "Edit requirements…" }));
    await userEvent.click(await screen.findByRole("button", { name: "Declare a repository…" }));

    type("Name", "market");
    type("Git remote", "https://someone:secret@example.com/team/market.git");
    expect(button("Declare")).toBeDisabled();
    type("Git remote", "git@example.com:team/market.git");
    await press("Declare");

    expect(await screen.findByRole("checkbox", { name: /market/ })).not.toBeChecked();
    expect(sacrum.changes).toEqual([
      { kind: "declare", project_id: "project", name: "market", origin: "git@example.com:team/market.git" },
    ]);
    expect(submitPanel).not.toHaveBeenCalled();
  });

  it("explains a Sacrum that has no requirements", async () => {
    sacrum.readError = { code: "placement_policy_unsupported", message: "unsupported" };
    render(<ProjectRequirements projectId="project" />);

    expect(await screen.findByText(/does not support requirements yet/)).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});

describe("a ticket's requirements", () => {
  const ticket = { id: "task", name: "VTB-1", running: false, decision: "Can start at Studio" };
  const open = (running: boolean) => {
    render(<RequirementsDialog projectId="project" ticket={{ ...ticket, running }} onClose={vi.fn()} />);
  };

  beforeEach(() => {
    queryClient.clear();
    resetSacrum({
      enforcement: { locations: false, capabilities: true },
      policy: { ...NOTHING, resources: [{ name: "cpu_cores", amount: 2 }] },
    });
  });

  it("adds to the project's without changing the project", async () => {
    open(false);
    await screen.findByText(/Sacrum’s decision now: Can start at Studio/);
    expect(screen.queryByText("What Sacrum enforces")).not.toBeInTheDocument();

    await press("Add a requirement");
    chooseDropdownValue(button("Requirement 1: kind"), "os");
    type("Requirement 1: name", "macos");
    await press("Review changes");
    await screen.findByText("Studio");
    expect(screen.getByText("Also required by the project").parentElement).toHaveTextContent("cpu_cores:2");
    await press("Save");

    await waitFor(() => {
      expect(sacrum.saved).toEqual([{
        kind: "task",
        task_id: "task",
        additions: {
          ...NOTHING,
          requirements: [{ any_of: [{ kind: "os", name: "macos", minimum_version: null, below_version: null }] }],
        },
      }]);
    });
  });

  it("cannot be changed while the ticket is running", async () => {
    open(true);

    expect(await screen.findByText(/so its requirements cannot change now/)).toBeInTheDocument();
    expect(button("Add a requirement")).toBeDisabled();
    await press("Check machines");
    await screen.findByText("Studio");
    expect(button("Save")).toBeDisabled();
  });
});
