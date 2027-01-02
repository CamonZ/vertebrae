import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ProjectNumbering, ProjectScope, SavedProject } from "../../bindings";
import { queryClient } from "../../query/queryClient";
import { queryKeys } from "../../query/queryKeys";
import { useUIStore } from "../../stores/uiStore";
import { render } from "../../test/test-utils";
import { GlobalEntityPanelHost } from "../GlobalEntityPanelHost";
import { ProjectSwitcher } from "../ProjectSwitcher/ProjectSwitcher";

const NOTES: SavedProject = { slug: "orchard-notes", project_id: "notes-id", path: "/Users/dev/orchard-notes" };

const backend = vi.hoisted(() => ({
  numbering: { key_prefix: null, key_prefix_locked: false, ticket_count: 0 } as ProjectNumbering,
  failure: null as string | null,
  saved: [] as (string | null)[],
}));

vi.mock("@tauri-apps/api/path", () => ({ homeDir: () => Promise.resolve("/Users/dev") }));

vi.mock("../../bindings", () => {
  const ok = <T,>(data: T) => Promise.resolve({ status: "ok", data });

  return {
    commands: {
      getProjects: () => ok([NOTES]),
      getSacrumConnectionIdentity: () => ok(null),
      getProjectNumbering: () => ok({ ...backend.numbering }),
      setProjectKeyPrefix: (_id: string, prefix: string | null) => {
        backend.saved.push(prefix);
        if (backend.failure) return Promise.resolve({ status: "error", error: { message: backend.failure } });

        backend.numbering.key_prefix = prefix;
        if (prefix !== null && backend.numbering.ticket_count > 0) {
          backend.numbering.key_prefix_locked = true;
        }
        return ok(null);
      },
    },
  };
});

function renderPanel() {
  render(
    <>
      <ProjectSwitcher name="alpha" path="/Users/dev/alpha" />
      <GlobalEntityPanelHost />
    </>
  );
}

function openPanel(numbering: ProjectNumbering) {
  backend.numbering = numbering;
  renderPanel();
  act(() => { useUIStore.getState().openProject(NOTES); });
}

const prefixField = () => screen.findByLabelText("Ticket prefix");
const save = () => screen.getByTestId("project-prefix-save");

describe("the project panel", () => {
  beforeEach(() => {
    Element.prototype.scrollIntoView = vi.fn();
    queryClient.clear();
    useUIStore.getState().resetEntityPanel();
    useUIStore.getState().closeSwitcher();
    Object.assign(backend, { failure: null, saved: [] });
  });

  it("opens from the project's row in ⌘O without switching to it", async () => {
    backend.numbering = { key_prefix: null, key_prefix_locked: false, ticket_count: 0 };
    renderPanel();

    await userEvent.keyboard("{Meta>}o{/Meta}");
    await userEvent.click(await screen.findByRole("button", { name: "Details of orchard-notes" }));

    expect(await screen.findByRole("heading", { name: "orchard-notes" })).toBeInTheDocument();
    expect(await prefixField()).toHaveValue("ON");
    expect(screen.queryByTestId("project-switcher")).not.toBeInTheDocument();
  });

  it("saves at once while there are no tickets, and lets the prefix change again", async () => {
    openPanel({ key_prefix: null, key_prefix_locked: false, ticket_count: 0 });
    await prefixField();
    await userEvent.click(save());
    expect(await screen.findByText("Prefix saved")).toBeInTheDocument();

    await userEvent.clear(await prefixField());
    await userEvent.type(await prefixField(), "orc{Enter}");

    await waitFor(() => { expect(backend.saved).toEqual(["ON", "ORC"]); });
    expect(screen.queryByTestId("confirm-numbering")).not.toBeInTheDocument();
  });

  it("confirms before numbering existing tickets, then locks the prefix", async () => {
    openPanel({ key_prefix: null, key_prefix_locked: false, ticket_count: 12 });
    await prefixField();
    await userEvent.click(save());

    expect(await screen.findByText(/Number 12 tickets as ON-1 to ON-12\?/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Go back" })).toHaveFocus();
    await userEvent.keyboard("{Meta>}{Enter}{/Meta}");
    expect(backend.saved).toEqual([]);

    await userEvent.click(screen.getByTestId("confirm-numbering-submit"));

    await waitFor(async () => { expect(await prefixField()).toHaveAttribute("readonly"); });
    expect(backend.saved).toEqual(["ON"]);
    expect(screen.queryByTestId("project-prefix-save")).not.toBeInTheDocument();
  });

  it("asks again when the prefix is edited after the confirmation opened", async () => {
    openPanel({ key_prefix: null, key_prefix_locked: false, ticket_count: 2 });
    await prefixField();
    await userEvent.click(save());
    await screen.findByTestId("confirm-numbering");

    await userEvent.type(await prefixField(), "x");

    expect(screen.queryByTestId("confirm-numbering")).not.toBeInTheDocument();
    expect(backend.saved).toEqual([]);
  });

  it("shows a prefix that tickets already use as locked", async () => {
    openPanel({ key_prefix: "VTB", key_prefix_locked: true, ticket_count: 3 });

    expect(await prefixField()).toHaveValue("VTB");
    expect(await prefixField()).toHaveAttribute("readonly");
    expect(screen.queryByTestId("project-prefix-save")).not.toBeInTheDocument();
  });

  it("allows replacing and clearing a saved prefix when zero tasks and unlocked", async () => {
    openPanel({ key_prefix: "ON", key_prefix_locked: false, ticket_count: 0 });
    const field = await prefixField();
    expect(field).not.toHaveAttribute("readonly");

    await userEvent.clear(field);
    await userEvent.type(field, "ORC");
    await userEvent.click(save());
    await waitFor(() => { expect(backend.saved).toEqual(["ORC"]); });
    expect(await screen.findByText("Prefix saved")).toBeInTheDocument();

    // Simulate reload after replace
    queryClient.clear();
    await waitFor(async () => { expect(await prefixField()).toHaveValue("ORC"); });

    await userEvent.clear(await prefixField());
    await userEvent.click(save());
    await waitFor(() => { expect(backend.saved).toEqual(["ORC", null]); });
    expect(await screen.findByText("Prefix saved")).toBeInTheDocument();

    // Simulate reload after clear
    queryClient.clear();
    await waitFor(async () => { expect(await prefixField()).toHaveValue(""); });
  });

  it("explains the lock and prevents editing or clearing when zero tasks and locked", async () => {
    openPanel({ key_prefix: "ON", key_prefix_locked: true, ticket_count: 0 });
    const field = await prefixField();

    expect(field).toHaveValue("ON");
    expect(field).toHaveAttribute("readonly");
    expect(screen.queryByTestId("project-prefix-save")).not.toBeInTheDocument();
    expect(screen.getByText(/prefix is locked because task identifiers have already been issued/i)).toBeInTheDocument();

    await userEvent.type(field, "{Backspace}X");
    expect(field).toHaveValue("ON");
    expect(backend.saved).toEqual([]);
  });

  it("reports a refusal and locks when tickets appeared in the meantime", async () => {
    openPanel({ key_prefix: "ON", key_prefix_locked: false, ticket_count: 0 });
    await userEvent.type(await prefixField(), "X");
    backend.failure = "key_prefix cannot be changed after task identifiers have been issued";
    backend.numbering.key_prefix_locked = true;
    await userEvent.click(save());

    expect(await screen.findByRole("alert")).toHaveTextContent("cannot be changed");
    await waitFor(async () => { expect(await prefixField()).toHaveAttribute("readonly"); });
    expect(await prefixField()).toHaveValue("ON");
  });

  it("asks before Escape discards a typed prefix", async () => {
    openPanel({ key_prefix: null, key_prefix_locked: false, ticket_count: 0 });
    await userEvent.type(await prefixField(), "X");

    await userEvent.keyboard("{Escape}");
    expect(await screen.findByText(/Press Esc again to discard/)).toBeInTheDocument();
    await userEvent.keyboard("{Escape}");

    await waitFor(() => { expect(screen.queryByTestId("project-panel")).not.toBeInTheDocument(); });
  });

  it("clears an unused prefix and persists the empty value", async () => {
    openPanel({ key_prefix: "ON", key_prefix_locked: false, ticket_count: 0 });
    const field = await prefixField();
    expect(field).toHaveValue("ON");

    await userEvent.clear(field);
    await userEvent.click(save());

    await waitFor(() => { expect(backend.saved).toEqual([null]); });
    expect(await screen.findByText("Prefix saved")).toBeInTheDocument();
    expect(await prefixField()).toHaveValue("");
  });

  it("shows invalid and immutable backend prefix errors inline at the field and preserves the draft", async () => {
    openPanel({ key_prefix: "ON", key_prefix_locked: false, ticket_count: 0 });
    const field = await prefixField();

    await userEvent.clear(field);
    await userEvent.type(field, "BAD");
    backend.failure = "Invalid key prefix: rejected by server";
    await userEvent.click(save());

    const invalidAlert = await screen.findByRole("alert");
    expect(invalidAlert).toHaveTextContent("Invalid key prefix: rejected by server");
    expect(field).toBeInvalid();
    expect(field).toHaveAttribute("aria-describedby", expect.stringContaining(invalidAlert.id));
    expect(field).toHaveValue("BAD");

    await userEvent.type(field, "2");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    backend.failure = "Key prefix is immutable: cannot be changed after task identifiers have been issued";
    await userEvent.click(save());

    const immutableAlert = await screen.findByRole("alert");
    expect(immutableAlert).toHaveTextContent("Key prefix is immutable");
    expect(field).toBeInvalid();
    expect(field).toHaveValue("BAD2");
  });

  it("invalidates cached task lists and details for inactive projects after backfill", async () => {
    const scope: ProjectScope = { connection_id: "account", project_id: NOTES.project_id };
    const listKey = queryKeys.tasks.list(scope, null);
    const detailKey = queryKeys.tasks.detail(scope, "task-1");
    queryClient.setQueryData(listKey, []);
    queryClient.setQueryData(detailKey, { id: "task-1" });
    queryClient.setQueryData(queryKeys.backendProjects(), [{ slug: NOTES.slug, key_prefix: null }]);

    openPanel({ key_prefix: null, key_prefix_locked: false, ticket_count: 2 });
    await prefixField();
    await userEvent.click(save());
    await userEvent.click(await screen.findByTestId("confirm-numbering-submit"));

    await waitFor(() => {
      expect(queryClient.getQueryState(listKey)?.isInvalidated).toBe(true);
      expect(queryClient.getQueryState(detailKey)?.isInvalidated).toBe(true);
      expect(queryClient.getQueryState(queryKeys.backendProjects())?.isInvalidated).toBe(true);
    });
  });
});
