import { vi, type Mock } from "vitest";
import { render, screen } from "@testing-library/react";
import type userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { useProjectSwitcherStore } from "../../stores/projectSwitcherStore";
import { ProjectSwitcher } from "./ProjectSwitcher";

export const PROJECTS = [
  { slug: "alpha", project_id: "a", path: "/Users/dev/Code/alpha" },
  { slug: "elixir", project_id: "e1", path: "/Users/dev/Code/elixir" },
  { slug: "elixir-2", project_id: "e2", path: "/Users/dev/Code/elixir-2" },
  { slug: "elixir-3", project_id: "e3", path: "/opt/clients/elixir-3" },
  { slug: "zeta", project_id: "z", path: "/Users/dev/Code/zeta" },
];

export const SELECTED = {
  status: "ok",
  data: {
    scope: { project_id: "project-b", connection_id: "account" },
    same_connection: true,
  },
} as const;

export const GAMMA = {
  status: "ok",
  data: {
    slug: "gamma",
    project_id: "g",
    project_name: "gamma",
    path: "/Users/dev/Code/gamma",
    project_created: true,
  },
} as const;

export interface SwitcherMocks {
  getProjects: Mock;
  setCurrentProject: Mock;
  initializeProject: Mock;
  openDialog: Mock;
  selectProjectScope: Mock;
}

export function resetSwitcher(mocks: SwitcherMocks) {
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = vi.fn();
  useProjectSwitcherStore.setState({ open: false });

  mocks.getProjects.mockResolvedValue({ status: "ok", data: PROJECTS });
  mocks.setCurrentProject.mockResolvedValue(SELECTED);
  mocks.initializeProject.mockResolvedValue(GAMMA);
}

function LocationProbe() {
  const { pathname, search } = useLocation();
  return <div data-testid="location">{pathname + search}</div>;
}

export function renderSwitcher(entry = "/tasks") {
  render(
    <MemoryRouter initialEntries={[entry]}>
      <header data-tauri-drag-region>
        <span className="pointer-events-none">
          <ProjectSwitcher name="alpha" path="/Users/dev/Code/alpha" />
        </span>
      </header>
      <Routes>
        <Route path="*" element={<LocationProbe />} />
      </Routes>
    </MemoryRouter>
  );
}

export function trigger() {
  return screen.getByRole("button", { name: /switch project/i });
}

export function dialog() {
  return screen.queryByRole("dialog", { name: "Switch project" });
}

export async function openWithShortcut(
  user: ReturnType<typeof userEvent.setup>
) {
  await user.keyboard("{Meta>}o{/Meta}");
  await screen.findByRole("option", { name: /elixir-2/ });
  return screen.getByRole("dialog", { name: "Switch project" });
}

export function optionNames() {
  return screen
    .getAllByRole("option")
    .map((option) =>
      option.getAttribute("data-testid")?.replace("project-switcher-entry-", "")
    );
}
