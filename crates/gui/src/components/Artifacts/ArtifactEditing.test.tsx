import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { localServerRpcResult } from "../../localServerClient";
import {
  act,
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Artifact } from "../../bindings";
import { useUIStore } from "../../stores/uiStore";
import { ArtifactPanelHost } from "./ArtifactPanelHost";

vi.mock("../../localServerClient", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
vi.mock("../shared/PanelCode", () => ({
  PanelCode: ({
    source,
    label,
    onChange,
  }: import("../shared/PanelCode").PanelCodeProps) =>
    onChange ? (
      <textarea
        aria-label={label}
        value={source}
        onChange={(event) => {
          onChange(event.target.value);
        }}
      />
    ) : (
      <pre>{source}</pre>
    ),
}));

const payload: Artifact = {
  id: "11111111-1111-4111-8111-111111111111",
  project_id: "project",
  filename: "payload.json",
  body: '{"fixture": 1}',
  logical_name: null,
  metadata: {
    version: 1,
    content_kind: "document",
    format: "json",
    origin: "test",
    presentation: "rendered",
    extensions: {},
  },
  created_at: null,
  updated_at: null,
};

type Invocation = [string, Record<string, unknown>];

function respond(
  command: string,
  input: Record<string, unknown>,
  created: Artifact | null
) {
  switch (command) {
    case "find_artifact_presentation":
      return payload;
    case "update_artifact":
      return { ...payload, body: input.body };
    case "create_artifact":
      return created;
    default:
      return [];
  }
}

function backend(created: Artifact | null = null) {
  vi.mocked(localServerRpcResult).mockImplementation((op, args) =>
    Promise.resolve({
      status: "ok" as const,
      data: respond(op, args ?? {}, created),
    })
  );
}

function invocations(command: string): Invocation[] {
  return vi
    .mocked(localServerRpcResult)
    .mock.calls.filter(([name]) => name === command) as Invocation[];
}

function renderHost() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });

  render(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <ArtifactPanelHost />
      </MemoryRouter>
    </QueryClientProvider>
  );

  return userEvent.setup();
}

const source = (name: string) =>
  screen.getByRole("textbox", { name: `${name} source` });
const saveButton = () => screen.getByTestId("artifact-save");

describe("editing artifacts in the side panel", () => {
  beforeEach(() => {
    vi.mocked(localServerRpcResult).mockReset();
    useUIStore.getState().resetEntityPanel();
  });

  afterEach(() => {
    cleanup();
    useUIStore.getState().resetEntityPanel();
  });

  it("refuses invalid JSON at its line and saves valid JSON into the tree", async () => {
    backend();
    act(() => {
      useUIStore.getState().openArtifact(payload.id);
    });
    const user = renderHost();

    await user.click(await screen.findByRole("radio", { name: "Edit" }));
    await user.clear(source("payload.json"));
    await user.type(source("payload.json"), '{{"a": 1,{enter}"b" 2}}');

    expect(screen.getByRole("alert")).toHaveTextContent("Line 2");
    expect(saveButton()).toBeDisabled();

    await user.clear(source("payload.json"));
    await user.type(source("payload.json"), '{{"tree": {{"leaf": true}}');

    expect(
      within(screen.getByTestId("artifact-json-tree")).getByText("leaf")
    ).toBeInTheDocument();
    await user.click(saveButton());

    await waitFor(() => {
      expect(invocations("update_artifact")).toHaveLength(1);
    });
    expect(invocations("update_artifact")[0]?.[1]).toMatchObject({
      artifact_id: payload.id,
      body: '{"tree": {"leaf": true}}',
    });
    expect(screen.queryByTestId("artifact-unsaved")).not.toBeInTheDocument();
  });

  it("asks before closing unsaved changes and keeps editing on cancel", async () => {
    backend();
    act(() => {
      useUIStore.getState().openArtifact(payload.id);
    });
    const user = renderHost();

    await user.click(await screen.findByRole("radio", { name: "Edit" }));
    await user.type(source("payload.json"), " ");
    await user.click(
      screen.getByRole("button", { name: "Close artifact inspector" })
    );

    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveTextContent("payload.json has unsaved changes.");

    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(useUIStore.getState().project.artifact).toMatchObject({
      kind: "file",
      id: payload.id,
    });

    await user.click(
      screen.getByRole("button", { name: "Close artifact inspector" })
    );
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", {
        name: "Discard",
      })
    );
    expect(useUIStore.getState().project.artifact).toBeNull();
  });

  it("creates a draft from a ticket attached to that ticket and opens it", async () => {
    const created = {
      ...payload,
      id: "22222222-2222-4222-8222-222222222222",
      filename: "notes.md",
    };
    backend(created);
    act(() => {
      useUIStore.getState().openTask("ticket");
      useUIStore.getState().openArtifactDraft("ticket");
    });
    const user = renderHost();

    expect(saveButton()).toBeDisabled();
    await user.type(
      screen.getByRole("textbox", { name: "Artifact name" }),
      "notes.md"
    );
    await user.type(source("notes.md"), "# Notes");
    await user.click(saveButton());

    await waitFor(() => {
      expect(invocations("create_artifact")).toHaveLength(1);
    });
    expect(invocations("create_artifact")[0]?.[1]).toMatchObject({
      filename: "notes.md",
      body: "# Notes",
      attachment: { kind: "task", task_id: "ticket" },
      metadata: { content_kind: "document", format: "markdown", origin: "gui" },
    });
    await waitFor(() => {
      expect(useUIStore.getState().project.artifact).toMatchObject({
        kind: "file",
        id: created.id,
      });
    });
  });
});
