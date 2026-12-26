import { beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryRouter, useLocation } from "react-router-dom";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { BackendProject, ProjectNameCheck, SavedProject, TicketNumbering } from "../../bindings";
import { queryClient } from "../../query/queryClient";
import { getSelectedProjectScope, initializeProjectScope } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { GuardedRoute } from "../../machineSetup/FirstRun";
import { GlobalEntityPanelHost } from "../GlobalEntityPanelHost";
import { ProjectSwitcher } from "../ProjectSwitcher/ProjectSwitcher";

const backend = vi.hoisted(() => ({
  projects: [] as SavedProject[],
  failures: [] as string[],
  held: null as Promise<void> | null,
  remote: [] as BackendProject[],
  added: [] as { path: string; name: string; numbering: TicketNumbering }[],
  pickFolder: vi.fn<() => Promise<string | null>>(),
}));

vi.mock("../../machineSetup/useMachineSetup", () => ({ useMachineReadiness: () => "ready" }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: backend.pickFolder }));
vi.mock("@tauri-apps/api/path", () => ({ homeDir: () => Promise.resolve("/Users/dev") }));

vi.mock("../../bindings", () => {
  const ok = <T,>(data: T) => ({ status: "ok", data });
  const slugOf = (name: string) => name.toLowerCase().replace(/ /g, "-");

  const checkName = (path: string, name: string): ProjectNameCheck => {
    const slug = slugOf(name);
    const same = backend.projects.find((project) => project.path === path);
    const taken = backend.projects.find((project) => project.slug === slug);

    if (same) return { status: "already_added", slug: same.slug };
    return taken ? { status: "taken", slug, path: taken.path } : { status: "available", slug };
  };

  return {
    commands: {
      getProjects: () => Promise.resolve(ok([...backend.projects])),
      getCurrentProject: () => Promise.resolve(ok(null)),
      checkProjectName: (path: string, name: string) => Promise.resolve(ok(checkName(path, name))),
      listBackendProjects: () => Promise.resolve(ok([...backend.remote])),
      initializeProject: async (path: string, name: string, numbering: TicketNumbering) => {
        backend.added.push({ path, name, numbering });
        await backend.held;

        const failure = backend.failures.shift();
        if (failure) return { status: "error", error: { message: failure } };

        const slug = slugOf(name);
        const project = { slug, project_id: `${slug}-id`, path };
        if (!backend.projects.some((saved) => saved.path === path)) backend.projects.push(project);
        return ok({ ...project, project_name: name, project_created: true });
      },
      setCurrentProject: (slug: string) =>
        Promise.resolve(ok({ scope: { project_id: `${slug}-id`, connection_id: "account" }, same_connection: true })),
    },
  };
});

function Location() {
  const { pathname, search } = useLocation();
  return <output data-testid="location">{pathname + search}</output>;
}

function renderApp(entry = "/tasks") {
  render(
    <MemoryRouter initialEntries={[entry]}>
      <ProjectSwitcher name={null} path={null} />
      <GuardedRoute><h1>Tasks</h1></GuardedRoute>
      <GlobalEntityPanelHost />
      <Location />
    </MemoryRouter>
  );
}

const ALPHA: SavedProject = { slug: "alpha", project_id: "alpha-id", path: "/Users/dev/alpha" };
const nameField = () => screen.findByLabelText("Name");
const prefixField = () => screen.findByLabelText("Ticket prefix");
const submit = () => screen.getByTestId("add-project-submit");

async function chooseFolder(path: string) {
  backend.pickFolder.mockResolvedValueOnce(path);
  await userEvent.click(screen.getByTestId("add-project-folder"));
}

const ENTRY_POINTS = {
  "the no-project prompt": async () => {
    await userEvent.click(await screen.findByRole("button", { name: "Add project…" }));
  },
  "⌘O": async () => {
    await userEvent.keyboard("{Meta>}o{/Meta}");
    await userEvent.click(await screen.findByTestId("project-switcher-add"));
  },
};

describe("adding a project", () => {
  beforeEach(() => {
    Element.prototype.scrollIntoView = vi.fn();
    queryClient.clear();
    initializeProjectScope(null);
    useUIStore.getState().resetEntityPanel();
    useUIStore.getState().closeSwitcher();
    Object.assign(backend, { projects: [], failures: [], held: null, added: [], remote: [] });
  });

  it.each(Object.entries(ENTRY_POINTS))("asks for the folder and the name from %s", async (_entry, openPanel) => {
    backend.projects = [ALPHA];
    renderApp("/tasks?taskId=old");

    await openPanel();
    expect(await screen.findByTestId("add-project-folder")).toHaveFocus();
    expect(submit()).toBeDisabled();

    await chooseFolder("/work/gamma");
    expect(await nameField()).toHaveValue("gamma");
    expect(await nameField()).toHaveFocus();
    await userEvent.clear(await nameField());
    await userEvent.type(await nameField(), "My Gamma{Enter}");

    expect(await screen.findByRole("heading", { name: "Tasks" })).toBeInTheDocument();
    await waitFor(() => { expect(screen.queryByTestId("add-project-panel")).not.toBeInTheDocument(); });
    expect(backend.added).toEqual([
      { path: "/work/gamma", name: "My Gamma", numbering: { key_prefix: "MG", number_existing: false } },
    ]);
    expect(getSelectedProjectScope()?.project_id).toBe("my-gamma-id");
    expect(screen.getByTestId("location")).toHaveTextContent(/^\/tasks$/);
  });

  it("shows a clash before submitting and clears it once the name is free", async () => {
    backend.projects = [ALPHA];
    renderApp();
    await ENTRY_POINTS["⌘O"]();

    await chooseFolder("/elsewhere/alpha");
    expect(await screen.findByText("“alpha” is already used by ~/alpha. Choose another name.")).toBeInTheDocument();
    expect(await nameField()).toBeInvalid();
    expect(submit()).toBeDisabled();

    await userEvent.type(await nameField(), " two");
    await waitFor(() => { expect(submit()).toBeEnabled(); });
    expect(await nameField()).toBeValid();
    expect(backend.added).toEqual([]);
  });

  it("opens the existing project when its folder is chosen again", async () => {
    backend.projects = [ALPHA];
    renderApp();
    await ENTRY_POINTS["⌘O"]();

    await chooseFolder(ALPHA.path);
    await userEvent.click(await screen.findByRole("button", { name: "Open project" }));

    await waitFor(() => { expect(getSelectedProjectScope()?.project_id).toBe("alpha-id"); });
    expect(backend.projects).toEqual([ALPHA]);
  });

  it("keeps the draft through a failure and retries once per click", async () => {
    backend.failures = ["Unauthorized"];
    backend.projects = [ALPHA];
    renderApp();
    await ENTRY_POINTS["the no-project prompt"]();
    await chooseFolder("/work/gamma");
    await userEvent.click(submit());

    expect(await screen.findByRole("alert")).toHaveTextContent("Update it in Settings › This machine");
    expect(await nameField()).toHaveValue("gamma");
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));

    await waitFor(() => { expect(getSelectedProjectScope()?.project_id).toBe("gamma-id"); });
    expect(backend.added).toHaveLength(2);
  });

  it("stays open and ignores repeated submits while the project is being added", async () => {
    let finish = () => {};
    backend.held = new Promise((resolve) => { finish = resolve; });
    backend.projects = [ALPHA];
    renderApp();
    await ENTRY_POINTS["the no-project prompt"]();
    await chooseFolder("/work/gamma");

    await userEvent.keyboard("{Escape}");
    expect(await screen.findByText(/Press Esc again to discard/)).toBeInTheDocument();

    await userEvent.click(submit());
    await userEvent.click(submit());
    expect(screen.queryByText(/Press Esc again to discard/)).not.toBeInTheDocument();
    await userEvent.keyboard("{Escape}{Escape}");
    expect(screen.getByTestId("add-project-panel")).toBeInTheDocument();

    finish();
    await waitFor(() => { expect(getSelectedProjectScope()?.project_id).toBe("gamma-id"); });
    expect(backend.added).toHaveLength(1);
  });

  it("asks before Escape discards a chosen folder", async () => {
    backend.projects = [ALPHA];
    renderApp();
    await ENTRY_POINTS["the no-project prompt"]();
    await chooseFolder("/work/gamma");

    await userEvent.keyboard("{Escape}");
    expect(await screen.findByText(/Press Esc again to discard/)).toBeInTheDocument();
    await userEvent.keyboard("{Escape}");

    await waitFor(() => { expect(screen.queryByTestId("add-project-panel")).not.toBeInTheDocument(); });
    expect(backend.added).toEqual([]);
  });

  it("reports a folder picker that cannot open", async () => {
    backend.projects = [ALPHA];
    renderApp();
    await ENTRY_POINTS["the no-project prompt"]();
    backend.pickFolder.mockRejectedValueOnce(new Error("Picker unavailable"));
    await userEvent.click(screen.getByTestId("add-project-folder"));

    expect(await screen.findByText("Picker unavailable")).toBeInTheDocument();
  });

  it("offers the switcher in place when projects exist but none is selected", async () => {
    backend.projects = [ALPHA];
    renderApp();

    await userEvent.click(await screen.findByTestId("pick-project"));
    await userEvent.click(await screen.findByTestId("project-switcher-entry-alpha"));

    expect(await screen.findByRole("heading", { name: "Tasks" })).toBeInTheDocument();
    expect(screen.getByTestId("location")).toHaveTextContent(/^\/tasks$/);
  });

  it("shows the whole form on the page for the first project, with no panel", async () => {
    renderApp("/tasks?taskId=old");

    expect(await screen.findByRole("heading", { name: "Add your first project" })).toBeInTheDocument();
    expect(screen.getByTestId("add-project-folder")).toHaveFocus();
    expect(screen.queryByTestId("add-project-panel")).not.toBeInTheDocument();

    await chooseFolder("/work/orchard-notes");
    expect(await prefixField()).toHaveValue("ON");
    expect(screen.getByText(/Tickets will be numbered ON-1, ON-2/)).toBeInTheDocument();
    await userEvent.keyboard("{Meta>}{Enter}{/Meta}");

    expect(await screen.findByRole("heading", { name: "Tasks" })).toBeInTheDocument();
    expect(getSelectedProjectScope()?.project_id).toBe("orchard-notes-id");
    expect(screen.getByTestId("location")).toHaveTextContent(/^\/tasks$/);
  });

  it("keeps the first-project form and its draft through a failure", async () => {
    backend.failures = ["Unauthorized"];
    renderApp();
    await screen.findByRole("heading", { name: "Add your first project" });
    await chooseFolder("/work/gamma");
    await userEvent.click(submit());

    expect(await screen.findByRole("alert")).toHaveTextContent("Update it in Settings › This machine");
    expect(await nameField()).toHaveValue("gamma");
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));

    expect(await screen.findByRole("heading", { name: "Tasks" })).toBeInTheDocument();
  });

  it("leads ⌘O to the form on the page while there are no projects", async () => {
    renderApp("/artifacts");
    await screen.findByRole("heading", { name: "Add your first project" });

    await ENTRY_POINTS["⌘O"]();

    await waitFor(() => { expect(screen.getByTestId("location")).toHaveTextContent(/^\/tasks$/); });
    expect(screen.getByTestId("add-project-folder")).toHaveFocus();
    expect(screen.queryByTestId("add-project-panel")).not.toBeInTheDocument();
  });

  it("blocks a prefix the backend would reject and accepts none at all", async () => {
    renderApp();
    await screen.findByRole("heading", { name: "Add your first project" });
    await chooseFolder("/work/gamma");

    await userEvent.clear(await prefixField());
    await userEvent.type(await prefixField(), "1st");
    expect(await prefixField()).toBeInvalid();
    expect(submit()).toBeDisabled();

    await userEvent.clear(await prefixField());
    await userEvent.click(submit());
    await waitFor(() => { expect(backend.added[0]?.numbering.key_prefix).toBeNull(); });
  });

  it("shows the prefix of a project the backend already has, without letting it change", async () => {
    backend.remote = [{ slug: "gamma", key_prefix: "GMA" }];
    renderApp();
    await screen.findByRole("heading", { name: "Add your first project" });
    await chooseFolder("/work/gamma");

    expect(await screen.findByText(/Your backend already has “gamma”/)).toBeInTheDocument();
    expect(await prefixField()).toHaveValue("GMA");
    expect(await prefixField()).toHaveAttribute("readonly");
  });

  it("numbers an existing backend project's tickets only when a prefix is typed", async () => {
    backend.remote = [{ slug: "gamma", key_prefix: null }];
    renderApp();
    await screen.findByRole("heading", { name: "Add your first project" });
    await chooseFolder("/work/gamma");
    await screen.findByText(/Your backend already has “gamma”/);
    expect(await prefixField()).toHaveValue("");

    await userEvent.type(await prefixField(), "gm");
    expect(await screen.findByText(/already has will be numbered GM-1/)).toBeInTheDocument();
    await userEvent.click(submit());

    await waitFor(() => { expect(backend.added[0]?.numbering).toEqual({ key_prefix: "GM", number_existing: true }); });
  });

  it("shows backend invalid prefix errors inline at the field in first-run and keeps the draft for retry", async () => {
    backend.failures = ["Invalid key prefix: must be 1-10 uppercase letters or digits, starting with a letter"];
    renderApp();
    await screen.findByRole("heading", { name: "Add your first project" });
    await chooseFolder("/work/gamma");
    await userEvent.clear(await prefixField());
    await userEvent.type(await prefixField(), "BAD");
    await userEvent.click(submit());

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Invalid key prefix");
    const field = await prefixField();
    expect(field).toBeInvalid();
    expect(field).toHaveAttribute("aria-describedby", expect.stringContaining(alert.id));
    expect(field).toHaveValue("BAD");

    await userEvent.clear(field);
    await userEvent.type(field, "GAM");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    await userEvent.click(submit());

    expect(await screen.findByRole("heading", { name: "Tasks" })).toBeInTheDocument();
    expect(backend.added[1]?.numbering.key_prefix).toBe("GAM");
  });

  it("shows backend immutable prefix errors inline at the field in the add-project panel and keeps the draft", async () => {
    backend.projects = [ALPHA];
    backend.remote = [{ slug: "gamma", key_prefix: null }];
    backend.failures = ["Key prefix is immutable: cannot be changed after task identifiers have been issued"];
    renderApp();
    await ENTRY_POINTS["⌘O"]();
    await chooseFolder("/work/gamma");
    await userEvent.type(await prefixField(), "GAM");
    await userEvent.click(submit());

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Key prefix is immutable");
    const field = await prefixField();
    expect(field).toBeInvalid();
    expect(field).toHaveAttribute("aria-describedby", expect.stringContaining(alert.id));
    expect(field).toHaveValue("GAM");
  });
});
