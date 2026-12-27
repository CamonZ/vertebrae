import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { afterEach, expect, it, vi } from "vitest";
import transcript from "../../../daemon/tests/fixtures/acp-transcript.json";
import { commands } from "../bindings";
import { resetLocalServerClientForTests, setLocalServerConnectionForTests } from "../localServerClient";
import { readSessions } from "./localChatCatalog";
import { hydrateLocalChatSessionIndex, toIndexEntry } from "./localChatPersistence";
import { queryClient } from "./queryClient";

afterEach(() => {
  resetLocalServerClientForTests();
  vi.restoreAllMocks();
  queryClient.clear();
});

function installTransport(badIndex: number, malformed: unknown) {
  const rows = Array.from({ length: 18 }, (_, i) => toIndexEntry({
    id: String(i), label: String(i), projectPath: "/test", status: "open",
    harness: i === 0 ? "claude" : i === 17 ? "codex" : "acp",
    providerResumeId: String(i), backendSessionId: null, messages: [],
    messageCount: 1, updatedAt: "2026-12-26T12:00:00Z",
  }));
  setLocalServerConnectionForTests({
    httpUrl: "http://localhost", wsUrl: "ws://localhost", host: "localhost",
    port: 80, protocolVersion: 1, pid: 1, bootEpoch: 1, bearerToken: "test",
  }, (_, init) => {
    if (typeof init?.body !== "string") throw new Error("Missing request");
    const { op, params } = JSON.parse(init.body) as { op: string; params?: { session_id: string } };
    if (op === "load_acp_transcript") {
      const bad = params?.session_id === String(badIndex);
      return Promise.resolve(Response.json(bad ? malformed : transcript));
    }
    const value = op === "load_local_chat_session_index" ? rows : [];
    return Promise.resolve(Response.json({ status: "ok", data: { kind: "rows", value } }));
  });
}

it("hydrates the daemon's serialized transcript during a cold mixed-provider load", async () => {
  installTransport(-1, null);
  await hydrateLocalChatSessionIndex();
  expect(readSessions()["1"]).toMatchObject({ messages: transcript.data.value.data });
});

it("accepts a transcript with zero messages", async () => {
  installTransport(1, { status: "ok", data: { kind: "chat_snapshot", value: { kind: "acp_transcript", data: [] } } });
  expect(await commands.loadAcpTranscript("1")).toEqual({ status: "ok", data: [] });
});

it("isolates failed transcripts across hydration batches", async () => {
  const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
  await hegel.testAsync(async (tc) => {
    queryClient.clear();
    warn.mockClear();
    const bad = tc.draw(gs.integers({ minValue: 1, maxValue: 16 }));
    const response = tc.draw(gs.sampledFrom([
      { status: "error", error: { message: "private details" } },
      { status: "ok", data: { kind: "chat_snapshot", value: { kind: "catalog", data: [] } } },
      { status: "ok", data: { kind: "chat_snapshot", value: { kind: "acp_transcript", data: {} } } },
    ]));
    installTransport(bad, response);
    await hydrateLocalChatSessionIndex();
    const sessions = readSessions();
    expect(Object.keys(sessions)).toHaveLength(18);
    expect(sessions["0"]).toMatchObject({ harness: "claude" });
    expect(sessions["17"]).toMatchObject({ harness: "codex" });
    for (let i = 1; i <= 16; i++) {
      expect(sessions[String(i)]).toMatchObject({ messages: i === bad ? [] : transcript.data.value.data });
    }
    expect(warn).toHaveBeenCalledWith("Could not load local ACP transcript", String(bad));
  }, { testCases: 32 });
});
