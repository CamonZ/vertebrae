import { describe, expect, it, vi } from "vitest";
import { doStartSession } from "../hooks/useLocalChat";
import { applyCatalogEntries, recoverCatalog } from "../query/localChatSessionQueries";

import { commands } from "../bindings";
import * as persistence from "../query/localChatPersistence";
import { loadPersistedLocalChatSession as saved } from "../query/localChatPersistence";

import {
  actions,
  at,
  current,
  delayReplay,
  failure,
  gate,
  input,
  line,
  load,
  loaded,
  open,
  page,
  reopen,
  replay,
  resetRuntime,
  seed,
  session,
  text,
  user,
} from "./chatFixture";
describe("history recovery", () => {
  const changed = "transcript replay cursor no longer matches the transcript revision";
  const history = (n: number) => input(n, `message ${String(n)}`);

  async function olderPage() {
    const id = await replay([history(2)], [history(1)]);
    const request = load().mockReset();
    return { id, request, older: () => actions.loadOlderReplayMessages(id) };
  }

  it("retries a transient failure at the same cursor", async () => {
    const { id, request, older } = await olderPage();
    request.mockResolvedValueOnce(failure("offline")).mockResolvedValueOnce(page([history(1)]));
    expect(await older()).toBe(false);
    expect(session(id).providerReplay?.error).toBe("offline");

    actions.refreshProviderThreadSession(id);
    await vi.waitFor(() => {
      expect(session(id).providerReplay).toMatchObject({ paging:{kind:"complete"}, error: null });
    });
    expect(request.mock.calls.map(([args]) => args.cursor)).toEqual(["older", "older"]);
    expect(session(id).messages).toMatchObject([{ text: "message 1" }, { text: "message 2" }]);
  });

  it.each([changed, "transcript replay cursor is outside the retained event window"])(
    "rebases without duplicating live messages after %s",
    async (reason) => {
      const { id, request, older } = await olderPage();
      request
        .mockResolvedValueOnce(failure(reason))
        .mockImplementationOnce(() => {
          actions.addMessage(id, { kind: "user", text: "message 3", timestamp: at(3) });
          actions.addMessage(id, { kind: "user", text: "live", timestamp: at(4) });
          return Promise.resolve(page([history(2), history(3)], "new", "updated"));
        })
        .mockResolvedValueOnce(page([history(1)], null, "updated"));

      expect(await older()).toBe(true);
      expect(request.mock.calls.map(([args]) => args.cursor)).toEqual(["older", null, "new"]);
      expect(session(id)).toMatchObject({
        messages: ["message 1", "message 2", "message 3", "live"].map((text) => ({ kind: "user", text })),
        providerReplay: { cacheKey: "updated", error: null, paging:{kind:"complete"} },
      });
    }
  );

  it("bounds recovery and preserves history if the transcript changes twice", async () => {
    const { id, request, older } = await olderPage();
    const before = session(id).messages;
    request
      .mockResolvedValueOnce(failure(changed))
      .mockResolvedValueOnce(page([history(2)], "new", "updated"))
      .mockResolvedValueOnce(failure("changed again"));

    expect(await older()).toBe(false);
    expect(request).toHaveBeenCalledTimes(3);
    expect(session(id).messages).toBe(before);
    expect(session(id).providerReplay).toMatchObject({ error: "changed again" });
  });

  it("ignores recovery after close", async () => {
    const { id, request, older } = await olderPage();
    request.mockResolvedValueOnce(failure(changed)).mockImplementationOnce(() => {
      actions.closeSession(id);
      return Promise.resolve(page([history(1), history(2)]));
    });
    expect(await older()).toBe(false);
    expect(current().sessions[id]).toBeUndefined();
  });
});

it("only replaces live gate details on a new execution", async () => {
  const live = { ...gate, draftable: true, instructions: "Choose an outcome" };
  const { sessionId: id } = actions.openGateSession(live, "/repo");
  const existing = session(id);
  const refresh = vi.spyOn(persistence, "refreshLocalChatSessionIndex");
  for (const remote of [gate, { ...gate, execution_id: "new" }]) {
    refresh.mockResolvedValue({ [id]: { ...existing, gate: remote } });
    await recoverCatalog(() => true);
    expect(session(id).gate).toBe(remote === gate ? existing.gate : remote);
  }
});

it("merges remote metadata without replacing live execution or pending local changes", () => {
  const id = actions.openSession("Live");
  const saved = session(id);
  actions.addMessage(id, { kind: "user", text: "local", timestamp: at(1) });
  actions.setBackendSessionId(id, "runtime");
  actions.setSessionLifecycle(id, "streaming");
  const messages = session(id).messages;

  const apply = vi.spyOn(persistence, "applyRemoteLocalChatSession");
  const update = () => {
    applyCatalogEntries([{ id, session: null }]);
  };
  apply.mockReturnValue({ ...saved, title: "Remote", titleStatus: "manual", hasUserMessage: true });
  update();
  expect(session(id)).toMatchObject({ phase: { backend: "runtime", kind: "unbound", activity: "streaming" }, title: "Remote" });
  expect(session(id).messages).toBe(messages);
  apply.mockReturnValue(null);
  update();
  expect(session(id)).toBeDefined();
  const before = current().sessions;
  apply.mockReturnValue(undefined);
  update();
  expect(current().sessions).toBe(before);
});

describe("openSession", () => {
  it("reuses the newest chat in each project including unscoped chats", () => {
    const byPath = new Map<string | null, string>();
    for (const path of [null, "/a", "/b", "/a", null, "/b"]) {
      actions.setPanelOpen(false);
      const id = actions.openSession("Chat", path);
      expect(current()).toMatchObject({ activeSessionId: id, panelOpen: true });
      if (!byPath.has(path)) {
        expect(session(id)).toMatchObject({ phase: { kind: "idle" }, projectPath: path, messages: [], titleStatus: "pending", providerResumeId: null });
        for (const row of [session(id), saved(id)]) {
          expect(row).not.toHaveProperty("scope");
          expect(row).not.toHaveProperty("entityId");
        }
        actions.setProviderResumeId(id, "thread-" + id);
        byPath.set(path, id);
      }
      expect(id).toBe(byPath.get(path));
      expect(session(id).providerResumeId).toBe("thread-" + id);
    }
    expect(new Set(byPath.values()).size).toBe(3);
    const newer = actions.startFreshSession("Newer", "/a");
    actions.addMessage(newer, { ...user("latest"), timestamp: "2099-01-01T00:00:00Z" });
    expect(actions.openSession("Reopen", "/a")).toBe(newer);
  });

  it.each(["fast", "default"])("restores settings and usage without the old backend (%s)", (tier) => {
    const id = seed();
    const usage = { used: 50, max: 200000 };
    actions.addMessage(id, user("remember"));
    actions.setBackendSessionId(id, "old");
    actions.setSessionSelectedModel(id, "opus");
    actions.setSessionReasoningEffort(id, "high");
    actions.setSessionSpeedTier(id, tier);
    actions.setSessionUsage(id, "sonnet", usage);
    resetRuntime();

    expect(open()).toBe(id);
    expect(session(id)).toMatchObject({ phase: { backend: null }, selectedSpeedTier: tier, selectedModelId: "opus", selectedReasoningEffort: "high", model: "sonnet", tokenUsage: usage, messages: [], providerResumeId: "conv" });
  });

  it("shows the latest page while an older speed preference is pending", async () => {
    const id = open();
    actions.setProviderResumeId(id, "conv");
    load().mockResolvedValueOnce(page([text(1, "Newest")], "older"));
    const finish = delayReplay();

    reopen(id);
    await loaded(id);
    expect(session(id).messages).toMatchObject([{ text: "Newest" }]);

    await finish();
    expect(session(id).messages).toMatchObject([{ text: "Newest" }]);
  });

  it.each(["fast", "default"])("recovers %s on resume unless the user chooses another tier", async (tier) => {
    const id = open();
    actions.setProviderResumeId(id, "conv");
    const event = line(1, "session_started", { provider_resume_id: "conv", speed_tier_status: { requested: tier } });
    const request = load();
    for (const local of [undefined, null, "manual"]) {
      if (local === null) actions.setSessionSpeedTier(id, null);
      request
        .mockResolvedValueOnce(page([JSON.stringify({ type: "future_event" })], "older"))
        .mockResolvedValueOnce(page([event]));
      reopen(id);
      const expected = local === "manual" ? (tier === "fast" ? "default" : "fast") : tier;
      if (local === "manual") actions.setSessionSpeedTier(id, expected);
      await loaded(id);
      expect(session(id).selectedSpeedTier).toBe(expected);
      expect(saved(id)?.selectedSpeedTier).toBe(expected);
      expect(session(id).providerReplay).toMatchObject({paging:{cursor:"older"}});
    }
    const create = vi.spyOn(commands, "createLocalChatSession").mockResolvedValue({ status: "ok", data: null });
    await doStartSession(session(id), id);
    expect(create).toHaveBeenCalledWith(
      expect.objectContaining({ provider_resume_id: "conv", speed_tier: tier === "fast" ? "default" : "fast" })
    );
  });

  it.each([false, true])("normalizes the initial page after an empty page %s", async (deferred) => {
    const id = seed();
    const request = load();
    const start = line(0, "session_started", {
      provider: "anthropic",
      model: "sonnet",
      provider_resume_id: "conv",
      tools: [],
    });
    const events = [start, input(1, "remember"), text(2, "welcome")];
    if (deferred) request.mockResolvedValueOnce(page([], "older"));
    request.mockResolvedValueOnce(page(events));
    reopen(id);
    await loaded(id);

    expect(request.mock.calls.map(([args]) => args.cursor)).toEqual(deferred ? [null, "older"] : [null]);
    expect(request.mock.calls.at(0)?.[0]).toMatchObject({
      session_id: id,
      harness: "claude",
      provider_resume_id: "conv",
      project_path: "/repo/root",
      limit: 200,
    });
    const messages = [
      { kind: "session_start", model: "sonnet", timestamp: at(0) },
      user("remember"),
      { kind: "assistant", text: "welcome", timestamp: at(2) },
    ];
    expect(session(id).messages).toEqual(messages);
    expect(session(id).providerReplay).toMatchObject({
      lines: events,
      installedMessages: messages,
      paging:{kind:"complete"},

      error: null,
    });
  });
});
