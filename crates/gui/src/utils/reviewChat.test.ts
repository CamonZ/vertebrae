import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { BranchReviewDetail } from "../bindings";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { knownWorkingDir, sessionLaunchInput } from "../hooks/localChatLaunch";
import { queryClient } from "../query/queryClient";
import { reviewPath } from "../reviewRoutes";
import { useChatStore } from "../stores/chatStore";
import { initializeProjectScope, setConversationScope } from "../stores/projectSelection";
import { useUIStore } from "../stores/uiStore";
import { testProjectScope } from "../test/projectScope";
import { required } from "../test/required";
import { applyChatIntent, openFreshChat } from "./chatVisibility";
import { reviewPlaceOf } from "./chatAssociation/review";
import { readRecord } from "./chatAssociation/state";

const { getReview, getCurrentProjectPath } = vi.hoisted(() => ({
  getReview: vi.fn(),
  getCurrentProjectPath: vi.fn(),
}));
vi.mock("../bindings", async (original) => {
  const actual = await original<typeof import("../bindings")>();
  return { ...actual, commands: { ...actual.commands, getReview, getCurrentProjectPath } };
});
vi.mock("./chatAssociation/defaultWorktree", async (original) => ({
  ...(await original<typeof import("./chatAssociation/defaultWorktree")>()),
  loadMainChatWorktree: () => Promise.resolve({ path: "/repo", branch: "main" }),
}));

const BASE = "refs/remotes/origin/main";
let worktrees: Record<string, string | null> = {};

const at = (path: string) => { window.history.replaceState(null, "", path); };
const chat = () => useChatStore.getState();
const active = () => required(chat().sessions[required(chat().activeSessionId)]);
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));
const close = () => { chat().setPanelOpen(false); };
async function openChat() {
  applyChatIntent("toggle-side-chat");
  await settled();
  return active();
}
const spoken = (id: string) => {
  useChatStore.setState(({ sessions }) => ({
    sessions: { ...sessions, [id]: { ...required(sessions[id]), messageCount: 1 } },
  }));
};

beforeEach(() => {
  worktrees = { r1: "/w/one", r2: "/w/two", gone: null };
  initializeProjectScope(testProjectScope);
  getCurrentProjectPath.mockResolvedValue({ status: "ok", data: "/repo" });
  getReview.mockImplementation((id: string) => {
    const path = worktrees[id];
    return Promise.resolve({
      status: "ok",
      data: {
        review: { id, project_id: testProjectScope.project_id, branch: `branch-${id}`, base: BASE },
        worktree: path ? { path, main: false, rebasing: false } : null,
      } as BranchReviewDetail,
    });
  });
});

afterEach(() => {
  at("/");
  queryClient.clear();
  setConversationScope("project");
  initializeProjectScope(null);
  useUIStore.getState().setChatPanelPresentation("compact");
  useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: EMPTY_WORKSPACE, panelOpen: false });
});

test("a chat opened over a review works in its checkout and is told which review it is", async () => {
  at(reviewPath("r1"));
  const session = await openChat();

  expect(sessionLaunchInput(session, "backend", knownWorkingDir(session))).toMatchObject({
    working_dir: "/w/one",
    recording_worktree: "/w/one",
    recording_branch: "branch-r1",
    review: { id: "r1", branch: "branch-r1", base: BASE },
  });
  expect(session.projectPath).toBe("/repo");
  // What is saved is read back whole.
  expect(readRecord(JSON.parse(JSON.stringify(session.association)))).toEqual(session.association);
});

test("a chat over a merged branch is told where its changes begin", async () => {
  const known = getReview.getMockImplementation();
  getReview.mockImplementation(async (id: string) => {
    const answer = (await required(known)(id)) as { data: BranchReviewDetail };
    const { review } = answer.data;
    review.merged = { at: null, commits_missing: false };
    review.revision = { capture: { merge_base: "a1b2c3" } } as BranchReviewDetail["review"]["revision"];
    return answer;
  });
  at(reviewPath("r1"));
  const session = await openChat();

  expect(sessionLaunchInput(session, "backend", knownWorkingDir(session)).review?.base).toBe("a1b2c3");
});

test("each review has its own chat, and the project's is not one of them", async () => {
  at("/tasks");
  const project = await openChat();
  spoken(project.id);
  close();
  at(reviewPath("r1"));
  const first = await openChat();
  spoken(first.id);
  close();
  at(reviewPath("r2"));
  const second = await openChat();
  close();
  at(reviewPath("r1"));
  const again = await openChat();

  expect(project.association).not.toHaveProperty("review");
  expect(reviewPlaceOf(second.association)?.review.id).toBe("r2");
  expect(again.id).toBe(first.id);
});

test("a review's empty chat is not taken for the project's next one", async () => {
  at(reviewPath("r1"));
  const review = await openChat();
  close();
  at("/tasks");
  const project = await openChat();

  expect(project.id).not.toBe(review.id);
  expect(knownWorkingDir(project)).toBe("/repo");
});

test("a chat last read full screen elsewhere gives way to the review's", async () => {
  at("/tasks");
  applyChatIntent("show-chat");
  await settled();
  spoken(active().id);
  applyChatIntent("show-page");
  at(reviewPath("r1"));

  expect(reviewPlaceOf((await openChat()).association)?.review.id).toBe("r1");
});

test("a new chat over a review is about it, whichever projects are shown", async () => {
  at(reviewPath("r1"));
  const first = await openChat();
  setConversationScope("all");
  await openFreshChat();

  expect(active().id).not.toBe(first.id);
  expect(knownWorkingDir(active())).toBe("/w/one");
});

test("a review not checked out has the project's own chat", async () => {
  at(reviewPath("gone"));
  const session = await openChat();

  expect(reviewPlaceOf(session.association)).toBeNull();
  expect(knownWorkingDir(session)).toBe("/repo");
});

test("a cleared chat stays with its review", async () => {
  at(reviewPath("r1"));
  const session = await openChat();
  chat().clearConversation(session.id, reviewPlaceOf(session.association));

  expect(active().id).not.toBe(session.id);
  expect(reviewPlaceOf(active().association)).toEqual(reviewPlaceOf(session.association));
});
