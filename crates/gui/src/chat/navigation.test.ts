import { describe, expect, it } from "vitest";
import { listPersistedLocalChatSessions } from "../query/localChatPersistence";

import { persistLocalChatSession, loadPersistedLocalChatSession as saved } from "../query/localChatPersistence";
import { associationDriverSessionIds } from "../utils/chatAssociation/driverSessions";

import { actions, at, current, session } from "./chatFixture";
it("isolates bound discussions from chat navigation, persistence and associations", () => {
  const discussion = { parentChatId: "main", reviewThreadId: "thread", worktreePath: "/repo" };
  const options = { harness: "codex", providerId: "custom", projectPath: "/repo" } as const;
  const id = actions.openDiscussionSession({ ...options, discussionBinding: discussion });
  expect(session(id)).toMatchObject({ ...options, discussion });
  expect(current()).toMatchObject({ activeSessionId: null, paneLayout: { order: [] } });

  const before = session(id).association;
  actions.setSessionAssociation(id, { ticketId: "ticket", entityLevel: "task" });
  actions.setBackendSessionId(id, "backend");
  expect(session(id).association).toBe(before);
  expect(associationDriverSessionIds(current())).toEqual([]);

  actions.addMessage(id, { kind: "user", text: "Why?", timestamp: at(1) });
  void persistLocalChatSession(session(id));
  expect(saved(id)).toBeNull();
  expect(listPersistedLocalChatSessions("/repo")).toEqual([]);

  for (const launch of [actions.openSession, actions.openProjectSession]) {
    const chat = launch("Chat", "/repo");
    expect(chat).not.toBe(id);
    actions.closeSession(chat);
    expect(current().activeSessionId).toBeNull();
  }
  actions.closeSession(id);
  expect(current().sessions[id]).toBeUndefined();
});

describe("openProjectSession", () => {
  const main = { path: "/repo/main", branch: "trunk" };
  const feature = { path: "/repo/feature", branch: "feature" };
  it.each([main, feature, null])("retains the original worktree %j on reopen", (initial) => {
    const id = actions.openProjectSession("New Chat", main.path, initial);
    const association = session(id).association ?? null;
    if (initial) expect(association).toMatchObject({ worktreePath: initial.path, branch: initial.branch });
    else expect(association).toBeNull();
    expect(saved(id)?.association).toEqual(association);

    actions.closeSession(id);
    expect(actions.openSession("New Chat", main.path, main)).toBe(id);
    expect(session(id)).toMatchObject({ messages: [], association });
  });

  it("reuses an empty project tab while preserving durable chats and other projects", () => {
    const other = actions.openSession("Other", "/other");
    const closed = actions.openSession("Closed", "/target");
    actions.closeSession(closed);
    const empty = actions.openProjectSession("New Chat", "/target/");
    expect(empty).not.toBe(closed);
    expect(empty).not.toBe(other);
    expect(session(other)).toBeDefined();
    expect(session(empty)).toMatchObject({ projectPath: "/target", messages: [], providerResumeId: null });
    expect(current().paneLayout.order).toMatchObject([{ sessionId: other }, { sessionId: empty }]);

    const durable = actions.startFreshSessionInNewTab("Durable", "/target");
    const row = { kind: "user", text: "keep", timestamp: "now" } as const;
    actions.addMessage(durable, row);
    actions.focusSession(empty);
    actions.focusSession(other);
    for (const path of ["/target", "/target/"]) {
      expect(actions.openProjectSession("New Chat", path)).toBe(empty);
      expect(current().activeSessionId).toBe(empty);
      expect(current().paneLayout.order.map((p) => p.sessionId)).toEqual([other, empty, durable]);
      expect(session(durable).messages).toEqual([row]);
    }
  });
});

it("activates an existing tab and restores it when the other chats close", () => {
  const first = actions.openSession("First", "/first");
  const second = actions.startFreshSession("Second");
  expect(current().paneLayout.order).toMatchObject([{ sessionId: first }, { sessionId: second }]);
  actions.focusSession(first);
  const { paneLayout } = current();
  expect(paneLayout.order).toMatchObject([{ sessionId: first, id: paneLayout.activeId }, { sessionId: second }]);
  const third = actions.startFreshSession("Third");
  actions.closeSession("missing");
  actions.closeSession(second);
  expect(current().activeSessionId).toBe(third);
  actions.closeSession(third);
  expect(current().paneLayout.order).toMatchObject([{ id: current().paneLayout.activeId, sessionId: first }]);
  expect(current()).toMatchObject({ panelOpen: true, activeSessionId: first });
  actions.setProviderResumeId(first, "thread");
  actions.closeSession(first);
  expect(current()).toMatchObject({ panelOpen: false, activeSessionId: null });
  expect(current().sessions[first]).toBeUndefined();
  expect(actions.openSession("Reopen", "/first")).toBe(first);
  expect(session(first).providerResumeId).toBe("thread");
});

it.each([2, 3, 5])("keeps %i distinct tabs and closes panes independently of chats", (count) => {
  const ids = [actions.startFreshSession("New Chat", "/repo")];
  const layout = () => current().paneLayout;
  const visible = () => layout().order.map((p) => p.sessionId);
  while (ids.length < count) {
    const id = actions.startFreshSessionInNewTab("New Chat", "/repo");
    expect(ids).not.toContain(id);
    ids.push(id);
    expect(session(id)).toMatchObject({ messages: [], hasUserMessage: false });
    expect(current().activeSessionId).toBe(id);
    expect(visible()).toEqual(ids);
  }

  const first = layout().order.at(0);
  const last = layout().order.at(-1);
  if (!first || !last?.sessionId) throw new Error("Missing pane");
  expect(actions.bindPaneToSession(first.id, last.sessionId)).toBe(true);
  expect(layout().activeId).toBe(last.id);
  expect(visible()).toEqual(ids);
  actions.closePane(last.id);
  expect(visible()).toEqual(ids.slice(0, -1));
  expect(session(last.sessionId)).toBeDefined();
  if (count === 2) expect(current().activeSessionId).toBe(ids[0]);
});
