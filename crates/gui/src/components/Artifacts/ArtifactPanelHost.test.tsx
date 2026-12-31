import { useUIStore } from "../../stores/uiStore";
import { testProjectScope } from "../../test/test-utils";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { localServerRpcResult } from "../../localServerClient";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, useLocation } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Artifact } from "../../bindings";
import { queryKeys } from "../../query";
import { useGlassPanel } from "../../hooks/useGlassPanel";
import { MarkdownContent } from "../shared/MarkdownContent";
import { ArtifactPanelHost } from "./ArtifactPanelHost";

vi.mock("../../localServerClient", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
const first = "11111111-1111-4111-8111-111111111111";
const second = "22222222-2222-4222-8222-222222222222";
const missing = "33333333-3333-4333-8333-333333333333";
const other = "44444444-4444-4444-8444-444444444444";
const project = "55555555-5555-4555-8555-555555555555";

function artifact(
  id: string,
  title: string,
  body: string,
  format = "markdown"
): Artifact {
  return {
    id,
    project_id: "fixture-project",
    filename: title,
    body,
    logical_name: null,
    metadata: {
      version: 1,
      content_kind: "document",
      format,
      presentation: "rendered",
      origin: "test",
      extensions: {},
    },
    created_at: null,
    updated_at: null,
  };
}

const report = artifact(first, "report.md", "## Markdown fixture");
const payload = artifact(
  second,
  "payload.json",
  '{"fixture":"JSON fixture"}',
  "json"
);
const unrelated = artifact(other, "other.md", "## Other ticket fixture");
const projectReport = artifact(project, "project.md", "## Project fixture");
const files = [report, payload, unrelated, projectReport];

async function expectJsonPreview() {
  await waitFor(() => {
    const code = screen
      .getByTestId("artifact-json-preview")
      .querySelector("diffs-container")?.shadowRoot;
    const lines = Array.from(code?.querySelectorAll("[data-line]") ?? []);
    expect(lines.map((line) => line.textContent).join("\n")).toContain(
      '"fixture": "JSON fixture"'
    );
  });
}

function deferredArtifact() {
  let resolve!: (artifact: Artifact) => void;
  const promise = new Promise<Artifact>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function ChatFixture() {
  const { pathname } = useLocation();
  const { focusProps } = useGlassPanel({
    id: "fixture-chat",
    isOpen: true,
    onClose: () => {},
  });
  const ticketOpen = useUIStore(
    (state) => state.project.selection?.type === "task"
  );
  return (
    <>
      <main aria-label="Fixture conversation" {...focusProps}>
        <output aria-label="Current page">{pathname}</output>
        <section aria-label="Conversation history">
          <MarkdownContent
            text={`[Report](vtb://artifact/${first}) [Payload](vtb://artifact/${second}) [Missing](vtb://artifact/${missing}) [Other](vtb://artifact/${other}) [Project](vtb://artifact/${project})`}
          />
        </section>
        <textarea aria-label="Message draft" />
      </main>
      {ticketOpen && <aside aria-label="Current ticket">Fixture ticket</aside>}
      <ArtifactPanelHost />
    </>
  );
}

describe("artifact links in the shared inspector", () => {
  let client: QueryClient;

  beforeEach(() => {
    client = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: Infinity } },
    });
    vi.mocked(localServerRpcResult).mockReset();
    useUIStore.getState().resetEntityPanel();
    useUIStore.getState().resetPanelFocus();
  });

  afterEach(() => {
    cleanup();
    client.clear();
    useUIStore.getState().resetEntityPanel();
    useUIStore.getState().resetPanelFocus();
    vi.mocked(localServerRpcResult).mockReset();
  });

  function renderChat() {
    const user = userEvent.setup();
    render(
      <QueryClientProvider client={client}>
        <MemoryRouter initialEntries={["/chat/fixture"]}>
          <ChatFixture />
        </MemoryRouter>
      </QueryClientProvider>
    );
    return user;
  }

  const link = (id: string) =>
    screen.getByRole("link", { name: `Open artifact ${id}` });

  it("shows attached Markdown and JSON and replaces the ticket for an unrelated project artifact", async () => {
    vi.mocked(localServerRpcResult).mockImplementation(async (command, args) => {
      if (command === "list_task_artifacts") return { status: "ok", data: [report, payload] };
      if (command === "find_artifact_presentation") {
        return {
          status: "ok",
          data:
            files.find(
              (file) => file.id === (args as { artifact_id: string }).artifact_id
            ) ?? null,
        };
      }
      return { status: "ok", data: [] };
    });
    useUIStore.getState().openTask("current-ticket");
    const user = renderChat();
    const history = screen.getByRole("region", {
      name: "Conversation history",
    });
    history.scrollTop = 164;
    await user.type(
      screen.getByRole("textbox", { name: "Message draft" }),
      "Unsent fixture"
    );

    await user.click(link(first));
    expect(
      await screen.findByRole("heading", { name: "Markdown fixture" })
    ).toBeInTheDocument();
    expect(screen.getByText("report.md")).toBeInTheDocument();
    expect(screen.getByTestId("artifact-inspector-panel")).toHaveAttribute(
      "data-above-chat",
      "true"
    );
    expect(
      screen.getByRole("complementary", { name: "Current ticket" })
    ).toBeInTheDocument();

    await user.click(link(second));
    await expectJsonPreview();
    expect(screen.getByText("payload.json")).toBeInTheDocument();
    // Clicking the already selected link from chat raises its inspector again.
    await user.click(link(second));
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByText("payload.json")).not.toBeInTheDocument()
    );
    expect(
      screen.getByRole("complementary", { name: "Current ticket" })
    ).toBeInTheDocument();

    await user.click(link(project));
    expect(
      await screen.findByRole("heading", { name: "Project fixture" })
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(
        screen.queryByRole("complementary", { name: "Current ticket" })
      ).not.toBeInTheDocument()
    );
    await user.click(
      screen.getByRole("button", { name: "Close artifact inspector" })
    );
    await waitFor(() =>
      expect(screen.queryByText("project.md")).not.toBeInTheDocument()
    );

    act(() => useUIStore.getState().openTask("current-ticket"));
    await user.click(link(other));
    expect(
      await screen.findByRole("heading", { name: "Other ticket fixture" })
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(
        screen.queryByRole("complementary", { name: "Current ticket" })
      ).not.toBeInTheDocument()
    );
    expect(screen.getByLabelText("Current page")).toHaveTextContent(
      "/chat/fixture"
    );
    expect(screen.getByRole("textbox", { name: "Message draft" })).toHaveValue(
      "Unsent fixture"
    );
    expect(screen.getByRole("region", { name: "Conversation history" })).toBe(
      history
    );
    expect(history.scrollTop).toBe(164);
  });

  it.each([
    {
      source: "ticket",
      currentProject: true,
      invalidated: false,
      cached: true,
    },
    {
      source: "project",
      currentProject: true,
      invalidated: false,
      cached: true,
    },
    {
      source: "presentations",
      currentProject: true,
      invalidated: false,
      cached: true,
    },
    {
      source: "ticket",
      currentProject: false,
      invalidated: false,
      cached: false,
    },
    {
      source: "presentations",
      currentProject: true,
      invalidated: true,
      cached: false,
    },
  ] as const)(
    "resolves a chat or ticket open from $source (current: $currentProject, invalidated: $invalidated)",
    async ({ source, currentProject, invalidated, cached }) => {
      const scope = currentProject
        ? testProjectScope
        : { ...testProjectScope, project_id: "other-project" };
      const keys = queryKeys.artifacts;
      const key =
        source === "ticket"
          ? keys.task(scope, "current-ticket")
          : keys[source](scope);
      const cachedReport = { ...report, body: "# Cached preview" };
      const serverReport = { ...report, body: "# Server preview" };
      client.setQueryData(key, [cachedReport]);
      vi.mocked(localServerRpcResult).mockImplementation(async (command) => {
        if (command === "find_artifact_presentation") return { status: "ok", data: serverReport };
        if (command === "list_task_artifacts") return { status: "ok", data: [cachedReport] };
        return { status: "ok", data: [] };
      });

      const user = renderChat();
      if (invalidated) {
        await client.invalidateQueries({ queryKey: key, refetchType: "none" });
      }
      if (source === "ticket" && currentProject) {
        act(() => {
          useUIStore.getState().openTask("current-ticket");
          useUIStore.getState().openArtifact(first);
        });
      } else {
        await user.click(link(first));
      }

      expect(
        await screen.findByRole("heading", {
          name: cached ? "Cached preview" : "Server preview",
        })
      ).toBeInTheDocument();
      const lookups = vi
        .mocked(localServerRpcResult)
        .mock.calls.filter(
          ([command]) => command === "find_artifact_presentation"
        );
      expect(lookups).toHaveLength(cached ? 0 : 1);
    }
  );

  it("refreshes the open preview after inspector invalidation", async () => {
    const keys = queryKeys.artifacts;
    client.setQueryData(keys.presentations(testProjectScope), [report]);
    vi.mocked(localServerRpcResult).mockImplementation(async (command) => ({
      status: "ok",
      data:
        command === "find_artifact_presentation"
          ? { ...report, body: "# Updated preview" }
          : [report],
    }));

    const user = renderChat();
    await user.click(link(first));
    expect(
      await screen.findByRole("heading", { name: "Markdown fixture" })
    ).toBeInTheDocument();
    expect(localServerRpcResult).not.toHaveBeenCalledWith(
      "find_artifact_presentation",
      expect.anything()
    );

    await act(() =>
      client.invalidateQueries({ queryKey: keys.inspectors(testProjectScope, first) })
    );

    expect(
      await screen.findByRole("heading", { name: "Updated preview" })
    ).toBeInTheDocument();
    expect(
      vi.mocked(localServerRpcResult).mock.calls.filter(
        ([command]) => command === "find_artifact_presentation"
      )
    ).toEqual([["find_artifact_presentation", { artifact_id: first }]]);
  });

  it("opens a run attachment that no project or task lists", async () => {
    vi.mocked(localServerRpcResult).mockImplementation((command) => {
      const data = { get_run_artifact: report, find_artifact_presentation: null }[command];
      return Promise.resolve({ status: "ok", data: data === undefined ? [] : data });
    });
    renderChat();

    act(() => {
      useUIStore.getState().openRunArtifact("run-1", first, {
        kind: "project",
        scope: testProjectScope,
      });
    });

    expect(await screen.findByText("Markdown fixture")).toBeVisible();
    expect(localServerRpcResult).toHaveBeenCalledWith("get_run_artifact", {
      run_id: "run-1",
      artifact_id: first,
    });
  });

  const runTarget = { kind: "project", scope: testProjectScope } as const;

  function openFromRun(runId: string) {
    act(() => { useUIStore.getState().openRunArtifact(runId, first, runTarget); });
  }

  function serveRunArtifacts(byRun: Record<string, Artifact>) {
    vi.mocked(localServerRpcResult).mockImplementation((command, args) => {
      if (command === "find_artifact_presentation") {
        return Promise.resolve({ status: "ok", data: null });
      }
      const data = command === "get_run_artifact"
        ? byRun[(args as { run_id: string }).run_id] ?? null
        : [];
      return Promise.resolve({ status: "ok", data });
    });
  }

  it.each([{ closeFirst: false }, { closeFirst: true }])(
    "opens a run attachment after its plain link found nothing (closed first: $closeFirst)",
    async ({ closeFirst }) => {
      serveRunArtifacts({ "run-1": report });
      renderChat();
      act(() => { useUIStore.getState().openArtifact(first, runTarget); });
      expect(await screen.findByRole("alert")).toHaveTextContent("missing or unavailable");

      if (closeFirst) {
        act(() => { useUIStore.getState().closeArtifact(); });
        await waitFor(() => { expect(screen.queryByRole("alert")).not.toBeInTheDocument(); });
      }
      openFromRun("run-1");

      expect(await screen.findByRole("heading", { name: "Markdown fixture" })).toBeVisible();
      expect(localServerRpcResult).toHaveBeenCalledWith("get_run_artifact", {
        run_id: "run-1",
        artifact_id: first,
      });
    }
  );

  it("reads an attachment through each run, whatever the project or another run holds", async () => {
    client.setQueryData(queryKeys.artifacts.project(testProjectScope), [
      { ...report, body: "# Project copy" },
    ]);
    serveRunArtifacts({ "run-1": report });
    renderChat();

    openFromRun("run-1");
    expect(await screen.findByRole("heading", { name: "Markdown fixture" })).toBeVisible();

    openFromRun("run-2");
    expect(await screen.findByRole("alert")).toHaveTextContent("missing or unavailable");
  });

  it("refreshes an open run attachment when its file changes", async () => {
    serveRunArtifacts({ "run-1": report });
    renderChat();
    openFromRun("run-1");
    expect(await screen.findByRole("heading", { name: "Markdown fixture" })).toBeVisible();

    serveRunArtifacts({ "run-1": { ...report, body: "# Updated by the run" } });
    await act(() =>
      client.invalidateQueries({ queryKey: queryKeys.artifacts.inspectors(testProjectScope, first) })
    );

    expect(await screen.findByRole("heading", { name: "Updated by the run" })).toBeVisible();
  });

  it("keeps the ticket and conversation accessible when an artifact is missing", async () => {
    vi.mocked(localServerRpcResult).mockImplementation(async (command) => ({
      status: "ok",
      data: command === "find_artifact_presentation" ? null : [],
    }));
    useUIStore.getState().openTask("current-ticket");
    const user = renderChat();

    await user.click(link(missing));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "This artifact is missing or unavailable in this project."
    );
    expect(
      screen.getByRole("complementary", { name: "Current ticket" })
    ).toBeInTheDocument();
    expect(
      screen.getByRole("main", { name: "Fixture conversation" })
    ).toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: "Close artifact inspector" })
    );
    await waitFor(() =>
      expect(screen.queryByRole("alert")).not.toBeInTheDocument()
    );
  });

  it("keeps the newer preview when the prior artifact request finishes last", async () => {
    const a = deferredArtifact();
    const b = deferredArtifact();
    vi.mocked(localServerRpcResult).mockImplementation(async (command, args) => {
      if (command !== "find_artifact_presentation") return { status: "ok", data: [] };
      const data = await ((args as { artifact_id: string }).artifact_id === first
        ? a.promise
        : b.promise);
      return { status: "ok", data };
    });
    const user = renderChat();

    await user.click(link(first));
    await waitFor(() =>
      expect(localServerRpcResult).toHaveBeenCalledWith("find_artifact_presentation", {
        artifact_id: first,
      })
    );
    await user.click(link(second));
    await waitFor(() =>
      expect(localServerRpcResult).toHaveBeenCalledWith("find_artifact_presentation", {
        artifact_id: second,
      })
    );
    b.resolve(payload);
    await expectJsonPreview();

    await act(async () => a.resolve(report));
    expect(screen.getByText("payload.json")).toBeInTheDocument();
    expect(
      screen.queryByRole("heading", { name: "Markdown fixture" })
    ).not.toBeInTheDocument();
    expect(
      screen.getAllByRole("button", { name: "Close artifact inspector" })
    ).toHaveLength(1);
    // Settle the mounted panel before retiring the isolated cache.
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByText("payload.json")).not.toBeInTheDocument()
    );
  });
});
