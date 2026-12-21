import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { queryClient } from "../query/queryClient";
import { replaceSessions } from "../query/localChatSessionQueries";
import { setConversationScope } from "../stores/projectSelection";
import { FALLBACK_CHAT_PROJECT_LABEL } from "../utils/localChatSessionGroups";
import type { LocalChatSessionSummary } from "../utils/localChatPersistence";
import { ALL_PROJECTS_LOAD_WARNING, useLocalChatHistory } from "./useLocalChatHistory";

const { getProjects, getCurrentProjectPath } = vi.hoisted(() => ({
  getProjects: vi.fn(),
  getCurrentProjectPath: vi.fn(),
}));

vi.mock("../bindings", async (original) => {
  const actual = await original<typeof import("../bindings")>();
  return { ...actual, commands: { ...actual.commands, getCurrentProjectPath, getProjects } };
});

const NAMES = ["delta", "alpha", "charlie", "bravo"];
const pathOf = (name: string) => `/work/${name}`;

const chat = (id: string, projectPath: string, minute: number): LocalChatSessionSummary => ({
  id,
  label: id,
  harness: "claude",
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: `2026-01-01T00:${String(minute).padStart(2, "0")}:00Z`,
  projectPath,
  providerResumeId: null,
  messageCount: 1,
  lifecycle: "idle",
});

function storeChats(chats: LocalChatSessionSummary[]) {
  replaceSessions(
    Object.fromEntries(
      chats.map((row) => [row.id, { ...row, status: "open" as const, messages: [], backendSessionId: null }])
    ),
    true
  );
}

const listed = (history: ReturnType<typeof useLocalChatHistory>) =>
  history.shownProjects.map(({ label, sessions }) => ({
    label,
    ids: sessions.map((session) => session.id).sort(),
  }));

afterEach(() => {
  setConversationScope("project");
  localStorage.clear();
  queryClient.clear();
});

test("All projects lists every chat once under its own project, in a fixed order; a project shows only its own", async () => {
  await hegel.testAsync(async (tc) => {
    const names = NAMES.slice(0, tc.draw(gs.integers({ minValue: 2, maxValue: NAMES.length })));
    const currentName = tc.draw(gs.sampledFrom(names));
    const recentName = tc.draw(gs.optional(gs.sampledFrom(names)));
    const owners = tc.draw(gs.arrays(gs.sampledFrom([...names, "elsewhere"]), { maxSize: 10 }));
    const chats = owners.map((owner, index) =>
      chat(`chat-${String(index)}`, pathOf(owner), tc.draw(gs.integers({ minValue: 0, maxValue: 59 })))
    );

    const idsOf = (owner: string) =>
      chats.filter((row) => row.projectPath === pathOf(owner)).map((row) => row.id).sort();
    const alphabetical = [...names].sort();
    const ordered = recentName
      ? [recentName, ...alphabetical.filter((name) => name !== recentName)]
      : alphabetical;
    const everyProject = [
      ...ordered.map((name) => ({ label: name, ids: idsOf(name) })),
      ...(idsOf("elsewhere").length
        ? [{ label: FALLBACK_CHAT_PROJECT_LABEL, ids: idsOf("elsewhere") }]
        : []),
    ];

    queryClient.clear();
    localStorage.setItem("vertebrae.projectSwitcher.uses", JSON.stringify(recentName ? { [recentName]: 1 } : {}));
    setConversationScope("project");
    storeChats(chats);
    getCurrentProjectPath.mockResolvedValue({ status: "ok", data: pathOf(currentName) });
    getProjects.mockResolvedValue({
      status: "ok",
      data: names.map((name) => ({ slug: name, project_id: name, path: pathOf(name) })),
    });

    const view = renderHook(() => useLocalChatHistory());
    try {
      const single = [{ label: currentName, ids: idsOf(currentName) }];
      await waitFor(() => { expect(listed(view.result.current)).toEqual(single); });

      act(() => { setConversationScope("all"); });
      expect(listed(view.result.current)).toEqual(everyProject);

      act(() => { setConversationScope("project"); });
      expect(listed(view.result.current)).toEqual(single);
    } finally {
      view.unmount();
    }
  }, { testCases: 40 });
}, 60_000);

test("when the project list cannot load, All projects still lists every chat and says what is missing", async () => {
  queryClient.clear();
  storeChats([chat("one", "/work/alpha", 1), chat("two", "/work/bravo", 2)]);
  setConversationScope("all");
  getCurrentProjectPath.mockResolvedValue({ status: "ok", data: "/work/alpha" });
  getProjects.mockResolvedValue({ status: "error", error: { message: "offline" } });

  const { result } = renderHook(() => useLocalChatHistory());

  await waitFor(() => {
    expect(result.current.projectGroupingWarning).toBe(ALL_PROJECTS_LOAD_WARNING);
  });
  expect(listed(result.current).flatMap(({ ids }) => ids)).toEqual(["one", "two"]);
});
