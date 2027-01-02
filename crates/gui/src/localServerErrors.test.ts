import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, it, vi } from "vitest";
import { commands } from "./bindings";
import { daemonErrorKind } from "./daemons/errors";
import {
  localServerRpcResult,
  resetLocalServerClientForTests,
  setLocalServerConnectionForTests,
  type LocalServerConnection,
} from "./localServerClient";
import { CommandResultError, unwrapCommand } from "./query/commandResult";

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

function mockRpcError(error: { code?: string; message: string }) {
  const fetchMock = vi.fn().mockResolvedValue({
    status: 400,
    json: () => Promise.resolve({ status: "error", error }),
  });
  setLocalServerConnectionForTests(
    CONNECTION,
    fetchMock as unknown as typeof fetch,
  );
}

describe("local server error codes", () => {
  afterEach(() => {
    resetLocalServerClientForTests();
  });

  it.each([
    ["fetch_failed", "Could not fetch topic from origin: timed out"],
    ["checkout_failed", "Could not check out topic: disk full"],
  ])("keeps the daemon's %s code through the command and its unwrapped error", async (code, message) => {
    mockRpcError({ code, message });
    const open = () =>
      commands.openReview("proj-1", {
        branch: "topic",
        remote: "origin",
        base: null,
        ticket_id: null,
        pr: null,
      });

    expect(await open()).toEqual({ status: "error", error: { code, message } });

    const thrown: unknown = await unwrapCommand(open()).catch(
      (error: unknown) => error,
    );
    expect(thrown).toBeInstanceOf(CommandResultError);
    expect(thrown).toMatchObject({ message, cause: { code, message } });
  });

  it.each(["ambiguous_transport", "locations_unsupported"] as const)(
    "lets the daemons page recognise a real %s answer",
    async (code) => {
      mockRpcError({ code, message: "no" });

      const thrown: unknown = await unwrapCommand(
        commands.setProjectLocation("conn-1", "proj-1", "loc-1", true),
      ).catch((error: unknown) => error);

      expect(daemonErrorKind(thrown)).toBe(code);
    },
  );

  it.each([
    "placement_policy_unsupported",
    "policy_version_unsupported",
    "active_run",
  ] as const)("tells a policy editor apart a %s answer", async (code) => {
    mockRpcError({ code, message: "no" });

    const answers: Promise<unknown>[] = [
      unwrapCommand(commands.getProjectPlacement("conn-1", "proj-1")),
      unwrapCommand(commands.setProjectPlacementPolicy("conn-1", "proj-1", null)),
      unwrapCommand(commands.setTaskPlacementAdditions("conn-1", "task-1", null)),
    ];

    for (const answer of answers) {
      const thrown: unknown = await answer.catch((error: unknown) => error);
      expect(daemonErrorKind(thrown)).toBe(code);
    }
  });

  it("omits the code when the daemon sent none or could not be reached", async () => {
    mockRpcError({ message: "old daemon" });
    expect(await localServerRpcResult("get_task")).toStrictEqual({
      status: "error",
      error: { message: "old daemon" },
    });

    const refused = Object.assign(new Error("refused"), { code: "ECONNREFUSED" });
    setLocalServerConnectionForTests(CONNECTION, () => Promise.reject(refused));
    expect(await localServerRpcResult("get_task")).toStrictEqual({
      status: "error",
      error: { message: "refused" },
    });
  });

  it("keeps the shell's message when it has no connection to give", async () => {
    const message = "Local server descriptor unavailable at /ipc/local-server.json";
    vi.mocked(invoke).mockRejectedValueOnce({ message });

    expect(await localServerRpcResult("get_task")).toStrictEqual({
      status: "error",
      error: { message },
    });
  });
});
