import { beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryRouter, useLocation } from "react-router-dom";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { queryClient } from "../../query/queryClient";
import { getSelectedProjectScope, initializeProjectScope } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { VtbEntityMarkdownLink } from "./VtbEntityLink";
import { parseVtbEntityHref } from "./vtbEntityLinkTarget";

vi.mock("../../bindings", () => ({
  commands: {
    getProjects: () => Promise.resolve({ status: "ok", data: [{ slug: "alpha", project_id: "alpha-id", path: "/work/alpha" }] }),
    setCurrentProject: () => Promise.resolve({ status: "ok", data: { scope: { project_id: "alpha-id", connection_id: "account" }, same_connection: true } }),
  },
}));

function Location() {
  return <output data-testid="location">{useLocation().pathname}</output>;
}

function renderLink(projectId: string) {
  const target = parseVtbEntityHref(`vtb://project/${projectId}`);
  if (!target) throw new Error("project link did not parse");

  render(
    <MemoryRouter initialEntries={["/design"]}>
      <VtbEntityMarkdownLink target={target}>Project</VtbEntityMarkdownLink>
      <Location />
    </MemoryRouter>
  );
}

describe("project links", () => {
  beforeEach(() => {
    queryClient.clear();
    initializeProjectScope({ project_id: "other", connection_id: "account" });
    useUIStore.getState().closeSwitcher();
  });

  it("switches to the linked project and shows its tasks", async () => {
    renderLink("alpha-id");
    await userEvent.click(screen.getByRole("link"));

    await waitFor(() => { expect(screen.getByTestId("location")).toHaveTextContent("/tasks"); });
    expect(getSelectedProjectScope()?.project_id).toBe("alpha-id");
  });

  it("opens the switcher when the project is not on this machine", async () => {
    renderLink("elsewhere");
    await userEvent.click(screen.getByRole("link"));

    await waitFor(() => { expect(useUIStore.getState().overlay.kind).toBe("project_switcher"); });
    expect(screen.getByTestId("location")).toHaveTextContent("/design");
    expect(getSelectedProjectScope()?.project_id).toBe("other");
  });
});
