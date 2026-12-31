import { afterEach, describe, expect, it, vi } from "vitest";
import { commands } from "./bindings";
import {
  localServerRpc,
  localServerRpcResult,
  resetLocalServerClientForTests,
  setLocalServerConnectionForTests,
  type LocalServerConnection,
} from "./localServerClient";

const CONNECTION: LocalServerConnection = {
  protocolVersion: 1,
  host: "127.0.0.1",
  port: 49999,
  httpUrl: "http://127.0.0.1:49999",
  wsUrl: "ws://127.0.0.1:49999/ws",
  bootEpoch: 42,
  pid: 1234,
  bearerToken: "secret-token-abc",
};

function mockRpc(
  handler: (body: { op: string; params?: Record<string, unknown> }) => unknown,
) {
  const fetchMock = vi.fn().mockImplementation((_url: string, init: RequestInit) => {
    const parsed = JSON.parse(init.body as string) as {
      op: string;
      params?: Record<string, unknown>;
    };
    return Promise.resolve({
      status: 200,
      json: () =>
        Promise.resolve({
          status: "ok",
          data: { kind: "mock", value: handler(parsed) },
        }),
    });
  });
  setLocalServerConnectionForTests(
    CONNECTION,
    fetchMock as unknown as typeof fetch,
  );
  return fetchMock;
}

describe("localServerClient", () => {
  afterEach(() => {
    resetLocalServerClientForTests();
  });

  it("drops a remote read's request when the read is abandoned", async () => {
    const requests: RequestInit[] = [];
    setLocalServerConnectionForTests(CONNECTION, ((_url: string, init: RequestInit) => {
      requests.push(init);
      return new Promise((_, reject) => {
        init.signal?.addEventListener("abort", () => { reject(new Error("aborted")); });
      });
    }) as typeof fetch);
    const target = { project_id: "project-1", task_id: "task-1", location_id: "location-1" };
    const leaving = new AbortController();

    const read = commands.readRemoteWorkspace("identity-a", target, "changes", leaving.signal);
    await vi.waitFor(() => { expect(requests).toHaveLength(1); });
    leaving.abort();

    expect(await read).toEqual({ status: "error", error: { message: "aborted" } });
    expect(requests).toHaveLength(1);
    expect(JSON.parse(requests[0]?.body as string)).toEqual({
      op: "read_remote_workspace",
      params: { connection_id: "identity-a", target, operation: "changes" },
    });
  });

  it("posts authenticated RPC envelopes and unwraps typed results", async () => {
    const fetchMock = mockRpc(() => [{ slug: "alpha" }]);

    const projects = await localServerRpc<{ slug: string }[]>("list_projects");
    expect(projects).toEqual([{ slug: "alpha" }]);
    expect(fetchMock).toHaveBeenCalledWith(
      "http://127.0.0.1:49999/api/v1/rpc",
      expect.objectContaining({
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: "Bearer secret-token-abc",
        },
        body: JSON.stringify({ op: "list_projects" }),
      }),
    );
  });

  it("wraps RPC errors in specta-compatible Result error values", async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      status: 400,
      json: () =>
        Promise.resolve({
          status: "error",
          error: { code: "bad_request", message: "invalid project id" },
        }),
    });
    setLocalServerConnectionForTests(
      CONNECTION,
      fetchMock as unknown as typeof fetch,
    );

    const result = await localServerRpcResult("get_task", { task_id: "bad" });
    expect(result).toEqual({
      status: "error",
      error: { code: "bad_request", message: "invalid project id" },
    });
  });

  it("omits params on unit LocalServerRequest variants", async () => {
    const scope = { connection_id: "conn-1", project_id: "proj-1" };
    const fetchMock = mockRpc(({ op }) =>
      op === "get_pipeline_summary" ? { workflows: [] } : [],
    );

    await commands.listTasks(null, scope);
    await commands.listProjectArtifacts(scope);
    await commands.listArtifactPresentations(scope);
    await commands.listWorkflows(scope);
    await commands.getPipelineSummary(scope);

    const sent = fetchMock.mock.calls.map(
      ([, init]) =>
        JSON.parse((init as RequestInit).body as string) as Record<
          string,
          unknown
        >,
    );
    expect(sent).toEqual([
      { op: "list_tasks" },
      { op: "list_project_artifacts" },
      { op: "list_artifact_presentations" },
      { op: "list_workflows" },
      { op: "get_pipeline_summary" },
    ]);
  });

  it("serializes translated struct RPC wrappers with exact LocalServerRequest shapes", async () => {
    const scope = { connection_id: "conn-1", project_id: "proj-1" };
    const fetchMock = mockRpc(() => null);

    await commands.getTask("task-1", scope);
    await commands.swapSections(scope, "task-1", "goal", [0, 1]);
    await commands.getWorkflow("wf-1");
    await commands.getWorkflowWithTasks("wf-1", scope);
    await commands.getWorkflowWithTaskDetails("wf-1");
    await commands.getRunLogPage("run-1", "cursor-1", scope);
    await commands.getTaskRunTrace("run-1", scope);
    await commands.stopRun({ task_run_id: "run-1", task_id: null });
    await commands.resolvePermissionRequest({
      request_id: "perm-1",
      behavior: "allow",
      message: null,
      updated_input: { ok: true },
    });
    await commands.createTask(scope, "Title", "Desc", "ticket", null);

    const sent = fetchMock.mock.calls.map(
      ([, init]) =>
        JSON.parse((init as RequestInit).body as string) as {
          op: string;
          params?: Record<string, unknown>;
        },
    );
    expect(sent).toEqual([
      { op: "get_task", params: { task_id: "task-1" } },
      {
        op: "swap_sections",
        params: {
          task_id: "task-1",
          section_type: "goal",
          first_ordinal: 0,
          second_ordinal: 1,
        },
      },
      { op: "get_workflow", params: { workflow_id: "wf-1" } },
      { op: "get_workflow_with_tasks", params: { workflow_id: "wf-1" } },
      { op: "get_workflow_with_task_details", params: { workflow_id: "wf-1" } },
      {
        op: "get_run_log_page",
        params: { run_id: "run-1", before: "cursor-1" },
      },
      { op: "get_task_run_trace", params: { run_id: "run-1" } },
      {
        op: "stop_run",
        params: { target: { kind: "task_run", id: "run-1" } },
      },
      {
        op: "resolve_permission_request",
        params: {
          request_id: "perm-1",
          decision: {
            behavior: "allow",
            message: null,
            updatedInput: { ok: true },
          },
        },
      },
      {
        op: "create_task",
        params: {
          request: {
            title: "Title",
            description: "Desc",
            level: "ticket",
            priority: null,
            tags: [],
            parent_id: null,
          },
        },
      },
    ]);
  });

  it("unwraps getCurrentProject slug and translates setCurrentProject slug -> ProjectSelection", async () => {
    const scope = { connection_id: "conn-1", project_id: "uuid-alpha" };
    mockRpc(({ op }) => {
      if (op === "get_current_project") {
        return {
          slug: "alpha",
          project_id: "uuid-alpha",
          path: "/tmp/alpha",
          is_active: true,
        };
      }
      if (op === "list_projects") {
        return [
          {
            slug: "alpha",
            project_id: "uuid-alpha",
            path: "/tmp/alpha",
            is_active: true,
          },
        ];
      }
      if (op === "get_current_project_scope") {
        return scope;
      }
      return null;
    });

    const current = await commands.getCurrentProject();
    expect(current).toEqual({ status: "ok", data: "alpha" });

    const selection = await commands.setCurrentProject("alpha");
    expect(selection).toEqual({
      status: "ok",
      data: { scope, same_connection: true },
    });
  });

  it("routes sacrumConfigStatus, saveSacrumSettings, and getSupportedLocalChatHarnesses through local-server without Tauri fallback", async () => {
    const { invoke } = await import("@tauri-apps/api/core");
    const invokeMock = vi.mocked(invoke).mockClear();
    setLocalServerConnectionForTests(null);

    expect(await commands.sacrumConfigStatus()).toEqual({
      status: "error",
      error: { message: "Local server connection unavailable" },
    });
    expect(await commands.saveSacrumSettings("https://example.com", "valid-tok")).toEqual({
      status: "error",
      error: { message: "Local server connection unavailable" },
    });
    expect(await commands.getSupportedLocalChatHarnesses()).toEqual({
      status: "error",
      error: { message: "Local server connection unavailable" },
    });
    expect(invokeMock).not.toHaveBeenCalledWith("sacrum_config_status", expect.anything());
    expect(invokeMock).not.toHaveBeenCalledWith("save_sacrum_settings", expect.anything());
    expect(invokeMock).not.toHaveBeenCalledWith(
      "get_supported_local_chat_harnesses",
      expect.anything(),
    );
  });

  it("does NOT fall back to Tauri invoke when a running local-server returns a validation error", async () => {
    const { invoke } = await import("@tauri-apps/api/core");
    const invokeMock = vi.mocked(invoke).mockClear();
    const fetchMock = vi.fn().mockResolvedValue({
      status: 400,
      json: () =>
        Promise.resolve({
          status: "error",
          error: {
            code: "bad_request",
            message: "Sacrum URL must use http or https",
          },
        }),
    });
    setLocalServerConnectionForTests(
      CONNECTION,
      fetchMock as unknown as typeof fetch,
    );

    const res = await commands.saveSacrumSettings("ftp://evil.example", "");
    expect(res).toEqual({
      status: "error",
      error: {
        code: "bad_request",
        message: "Sacrum URL must use http or https",
      },
    });
    expect(invokeMock).not.toHaveBeenCalledWith(
      "save_sacrum_settings",
      expect.anything(),
    );
  });
});
