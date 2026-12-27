import { PaneFrame } from "../test/PaneFrame";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { localServerRpcResult } from "../localServerClient";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Artifact } from "../bindings";
import { useUIStore } from "../stores/uiStore";

const { useProjectArtifacts, useTaskArtifacts } = vi.hoisted(() => ({
  useProjectArtifacts: vi.fn(),
  useTaskArtifacts: vi.fn(),
}));

vi.mock("../localServerClient", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
vi.mock("../hooks/useProjectArtifacts", () => ({ useProjectArtifacts }));
vi.mock("../hooks/useTaskArtifacts", () => ({ useTaskArtifacts }));
vi.mock("../hooks/useShellHeader", () => ({ useShellHeader: vi.fn() }));

import { ArtifactPanelHost } from "../components/Artifacts/ArtifactPanelHost";
import { ArtifactsPage } from "./ArtifactsPage";

const mkArtifact = (id: string, name: string, format = "markdown"): Artifact => ({
  id, project_id: "project-1", filename: `${name}.${format === "json" ? "json" : "md"}`,
  body: `# ${name}`, logical_name: name,
  metadata: { version: 1, content_kind: "document", format, origin: "test", presentation: "rendered", extensions: {} },
  created_at: null, updated_at: null,
});

describe("ArtifactsPage", () => {
  let client: QueryClient;
  const renderPage = (path = "/artifacts") =>
    render(<ArtifactsPage />, {
      wrapper: ({ children }) => (
        <QueryClientProvider client={client}>
          <MemoryRouter initialEntries={[path]}>
            <PaneFrame>{children}</PaneFrame>
            <ArtifactPanelHost />
          </MemoryRouter>
        </QueryClientProvider>
      ),
    });

  beforeEach(() => {
    client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.mocked(localServerRpcResult).mockImplementation((op, args) => {
      if (op !== "find_artifact_presentation") return Promise.resolve({ status: "ok", data: [] });
      const list = (useProjectArtifacts() as { artifacts: Artifact[] }).artifacts;
      const targetId = (args as { artifact_id: string }).artifact_id;
      return Promise.resolve({ status: "ok", data: list.find((f) => f.id === targetId) ?? null });
    });
    useProjectArtifacts.mockReset().mockReturnValue({ artifacts: [mkArtifact("a-1", "First"), mkArtifact("a-2", "Second")], isLoading: false, error: null });
    useTaskArtifacts.mockReset().mockReturnValue({ artifacts: [], isLoading: false, error: null, refetch: vi.fn() });
    useUIStore.getState().resetEntityPanel();
  });

  afterEach(() => {
    cleanup();
    client.clear();
    useUIStore.getState().resetEntityPanel();
    useUIStore.getState().resetPanelFocus();
    vi.mocked(localServerRpcResult).mockReset();
  });

  it("opens, navigates by keyboard, and closes the artifact inspector", async () => {
    renderPage();
    fireEvent.click(screen.getByRole("treeitem", { name: /First/i }));
    expect(await screen.findByText("First", { selector: "[data-testid=artifact-inspector-title]" })).toBeInTheDocument();

    fireEvent.keyDown(screen.getByRole("treeitem", { selected: true }), { key: "ArrowDown" });
    await waitFor(() => { expect(screen.getByTestId("artifact-inspector-title")).toHaveTextContent("Second"); });
    expect(screen.getByRole("treeitem", { name: /Second/i })).toHaveAttribute("aria-selected", "true");

    fireEvent.click(screen.getByTestId("artifact-inspector-close"));
    expect(screen.queryByTestId("artifact-inspector-panel")).toHaveAttribute("data-closing", "true");
  });

  it("resolves legacy artifactId URL and renders loading/empty/error states", async () => {
    useProjectArtifacts.mockReturnValue({ artifacts: [], isLoading: true, error: null });
    vi.mocked(localServerRpcResult).mockResolvedValue({ status: "ok", data: mkArtifact("a-2", "Second") });
    const { rerender } = renderPage("/artifacts?artifactId=a-2");
    expect(screen.getByLabelText("Loading artifacts")).toBeInTheDocument();
    await waitFor(() => { expect(screen.getByTestId("artifact-inspector-title")).toHaveTextContent("Second"); });

    useProjectArtifacts.mockReturnValue({ artifacts: [], isLoading: false, error: null });
    rerender(<ArtifactsPage />);
    expect(screen.getByText("No project artifacts yet")).toBeInTheDocument();

    useProjectArtifacts.mockReturnValue({ artifacts: [], isLoading: false, error: "No service" });
    rerender(<ArtifactsPage />);
    expect(screen.getByRole("alert")).toHaveTextContent("No service");
  });

  it("filters by artifact type and toggles back to all", () => {
    useProjectArtifacts.mockReturnValue({
      artifacts: [mkArtifact("a-1", "First"), mkArtifact("a-2", "Second"), mkArtifact("a-3", "Payload", "json")],
      isLoading: false, error: null,
    });
    renderPage();
    const filter = within(screen.getByTestId("artifacts-type-filter"));
    expect(filter.getAllByRole("button").map((c) => c.textContent)).toEqual(["All3", "Markdown2", "JSON1"]);

    fireEvent.click(filter.getByRole("button", { name: /^JSON/ }));
    expect(screen.getByRole("treeitem", { name: /Payload/ })).toBeInTheDocument();
    expect(screen.queryByRole("treeitem", { name: /First/ })).toBeNull();
    fireEvent.click(filter.getByRole("button", { name: /^JSON/ }));
    expect(screen.getByRole("treeitem", { name: /First/ })).toBeInTheDocument();
  });

  it("collapses folders, navigates visible leaves, and preserves selection across reorders", async () => {
    const first = mkArtifact("a-1", "docs/one.md");
    const second = mkArtifact("a-2", "docs/two.md");
    const root = mkArtifact("a-3", "root.md");
    useProjectArtifacts.mockReturnValue({ artifacts: [first, second, root], isLoading: false, error: null });
    const { rerender } = renderPage();

    const folder = screen.getByTestId("artifact-tree-folder-folder:docs");
    expect(folder).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(screen.getByTestId("artifact-tree-leaf-a-1"));
    fireEvent.keyDown(screen.getByRole("treeitem", { selected: true }), { key: "ArrowDown" });
    await waitFor(() => { expect(screen.getByTestId("artifact-inspector-title")).toHaveTextContent("docs/two.md"); });

    fireEvent.click(within(folder).getByRole("button", { name: "Collapse" }));
    expect(screen.queryByTestId("artifact-tree-leaf-a-2")).not.toBeInTheDocument();
    fireEvent.keyDown(folder, { key: "ArrowDown" });
    expect(screen.getByTestId("artifact-tree-leaf-a-3")).toHaveFocus();
    fireEvent.keyDown(screen.getByTestId("artifact-tree-leaf-a-3"), { key: "Enter" });
    await waitFor(() => { expect(screen.getByTestId("artifact-inspector-title")).toHaveTextContent("root.md"); });

    useProjectArtifacts.mockReturnValue({ artifacts: [root, second, first], isLoading: false, error: null });
    rerender(<ArtifactsPage />);
    expect(screen.getByTestId("artifact-tree-leaf-a-3")).toHaveAttribute("aria-selected", "true");
  });

  it("coordinates artifact selection with an open ticket", async () => {
    useTaskArtifacts.mockReturnValue({ artifacts: [mkArtifact("a-1", "First")], isLoading: false, error: null, refetch: vi.fn() });
    useUIStore.getState().openTask("t-1");
    renderPage();

    fireEvent.click(screen.getByRole("treeitem", { name: /First/i }));
    expect(useUIStore.getState().project.selection).toEqual({ type: "task", taskId: "t-1", target: { kind: "selected" } });
    expect(screen.getByTestId("artifact-inspector-panel")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("treeitem", { name: /Second/i }));
    await waitFor(() => { expect(useUIStore.getState().project.selection).toBeNull(); });
  });
});
