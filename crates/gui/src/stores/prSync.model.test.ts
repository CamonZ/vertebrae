/**
 * Model-based test of one chat branch's linked PR through the real PR sync,
 * poller and stores against a synthetic GitHub (`test/fakeGithub`). A Hegel
 * state machine shows and hides the chat, finishes and reopens its ticket,
 * merges or closes the PR on GitHub, removes the worktree, restarts the app
 * (the PR store is not persisted; the chats' links are), refreshes and lets
 * a poll tick pass. A model of the branch's watch and screen state predicts:
 *
 * - freshness: the chat shows what GitHub says about its PR after each read
 *   the sync owes it: coming on screen unless an unfinished ticket's watch
 *   reads it, a restart while on screen, leaving the watch while on screen
 *   (its ticket finished), a tick while watched with the PR still open, and
 *   a refresh, whether or not the worktree exists;
 * - truthfulness: the chat shows only a state GitHub reported, never going
 *   back from merged or closed, and the bar's entry agrees with the chats;
 * - restraint: a branch neither watched nor on screen asks GitHub nothing.
 */
import { afterEach, beforeEach, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  commands,
  type GithubPrPollRequest,
  type GithubPrState,
} from "../bindings";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";
import {
  addPr,
  chatLink,
  chatSession,
  fakeGithub,
  installFakeGithub,
  linkedPr,
  prLink,
  pullRequest,
  resetFakeGithub,
  seedChats,
  settle,
  type FakeGithub,
} from "../test/fakeGithub";
import { createMockTask } from "../test/test-utils";
import { getProjectScopeGeneration } from "./projectScopedStores";
import {
  acquireWorktreePr,
  pollWatchedPrsNow,
  refreshWorktreePr,
  resetPrSync,
  retainPrSync,
} from "./prSync";
import { prEntryOf, worktreePrKey } from "./worktreePrStore";

vi.mock("../bindings", () => ({
  commands: {
    resolveWorktreeGithub: vi.fn(),
    pollGithubPrs: vi.fn(),
    listGithubOpenPrs: vi.fn(),
    getGithubPr: vi.fn(),
    rerunGithubPrCheck: vi.fn(),
    cancelGithubPrCheck: vi.fn(),
    getWorktreePublishedHead: vi.fn(),
    getGithubPrReviewThreads: vi.fn(),
  },
}));

const WT = "/wt/model";
const BRANCH = "feature/retry";
const CHAT = "chat";
const TICKET = "model-ticket";
const NUMBER = 7;
const KEY = worktreePrKey(WT, BRANCH);
const poll = vi.mocked(commands.pollGithubPrs);

/** GitHub's states in the order a PR moves through them; no reopening. */
const RANK: Record<GithubPrState, number> = {
  open: 0,
  draft: 0,
  merged: 1,
  closed: 1,
};

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

interface Machine {
  world: FakeGithub;
  hasTicket: boolean;
  /** Model: the chat's ticket is finished. */
  done: boolean;
  worktreeGone: boolean;
  /** Releases of the chat's mounted views, newest last. */
  views: (() => void)[];
  releaseApp: () => void;
  /** Every state GitHub has reported for the PR. */
  reported: Set<GithubPrState>;
  log: string[];
}

const shown = (m: Machine) => m.views.length > 0;
/** The sync's watch rule: an unfinished ticket, or on screen without one. */
const watched = (m: Machine) => (m.hasTicket ? !m.done : shown(m));
const githubState = (m: Machine) =>
  m.world.prs.get(`example/demo-repo#${NUMBER}`)!.state;
const chatState = () => chatLink(CHAT)?.pr?.state ?? null;

function setGithubState(m: Machine, state: GithubPrState) {
  addPr(m.world, pullRequest(NUMBER, { state }));
  m.reported.add(state);
}

function cacheTicket(done: boolean) {
  queryClient.setQueryData(
    queryKeys.tasks.detail(getProjectScopeGeneration(), TICKET),
    createMockTask({
      id: TICKET,
      completed_at: done ? "2026-11-29T19:31:19Z" : null,
    })
  );
}

const asksForPr = (requests: GithubPrPollRequest[]) =>
  requests.some((request) => request.numbers.includes(NUMBER));

/**
 * Runs one step and checks what it asked GitHub: a branch neither watched
 * nor shown before and after asks nothing, unless the user refreshed.
 */
async function step(
  m: Machine,
  name: string,
  act: () => Promise<void> | void,
  { userRead = false } = {}
) {
  const quietBefore = !watched(m) && !shown(m);
  const calls = poll.mock.calls.length;
  m.log.push(name);
  await act();
  await settle(30);
  const quietAfter = !watched(m) && !shown(m);
  const asked = poll.mock.calls.slice(calls).flatMap(([requests]) => requests);
  check(
    userRead || !(quietBefore && quietAfter) || !asksForPr(asked),
    `asked for an unwatched hidden PR on "${name}"`
  );
}

function expectFresh(m: Machine, why: string) {
  check(
    chatState() === githubState(m),
    `${why}: shows ${chatState()} while GitHub says ${githubState(m)}`
  );
}

const machine: hegel.stateful.StateMachine<Machine> = {
  rules: {
    async show(tc, m) {
      tc.assume(m.views.length < 2);
      // An unfinished ticket's watch reads the branch on its own cadence.
      const owed = !shown(m) && !(m.hasTicket && !m.done);
      await step(m, "show", () => {
        m.views.push(acquireWorktreePr(WT, BRANCH));
      });
      if (owed) expectFresh(m, "came on screen");
    },
    async hide(tc, m) {
      tc.assume(shown(m));
      const view = m.views.pop()!;
      await step(m, "hide", view);
    },
    async finishTicket(tc, m) {
      tc.assume(m.hasTicket && !m.done);
      await step(m, "finish ticket", () => {
        m.done = true;
        cacheTicket(true);
      });
      if (shown(m)) expectFresh(m, "left the watch on screen");
    },
    async reopenTicket(tc, m) {
      tc.assume(m.hasTicket && m.done);
      await step(m, "reopen ticket", () => {
        m.done = false;
        cacheTicket(false);
      });
    },
    async settleOnGithub(tc, m) {
      tc.assume(RANK[githubState(m)] === 0);
      const state = tc.draw(
        gs.sampledFrom<GithubPrState>(["merged", "closed"])
      );
      await step(m, `${state} on GitHub`, () => setGithubState(m, state));
    },
    async removeWorktree(tc, m) {
      tc.assume(!m.worktreeGone);
      await step(m, "remove worktree", () => {
        m.worktreeGone = true;
        m.world.worktrees.set(WT, {
          status: "not_applicable",
          branch: null,
          reason: "Worktree is not a Git Repository",
        });
      });
    },
    async restart(_tc, m) {
      // The PR store and sync start over; the chats keep their links and
      // the mounted views acquire the branch again.
      const views = m.views.length;
      await step(m, "restart", () => {
        resetPrSync();
        m.releaseApp = retainPrSync();
        m.views = Array.from({ length: views }, () =>
          acquireWorktreePr(WT, BRANCH)
        );
      });
      if (shown(m)) expectFresh(m, "came on screen after a restart");
    },
    async tick(_tc, m) {
      const owed = watched(m) && RANK[chatState() ?? "open"] === 0;
      await step(m, "tick", () => pollWatchedPrsNow());
      if (owed) expectFresh(m, "ticked while watched");
    },
    async refresh(tc, m) {
      tc.assume(shown(m));
      await step(m, "refresh", () => refreshWorktreePr(WT, BRANCH).then(), {
        userRead: true,
      });
      expectFresh(m, "refreshed");
    },
  },
  invariants: {
    truthful: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const state = chatState();
        check(
          state === null || m.reported.has(state),
          `shows ${state}, which GitHub never reported`
        );
        check(
          chatLink(CHAT)?.pr?.number === NUMBER,
          `the chat's link changed to ${JSON.stringify(chatLink(CHAT))}`
        );
        if (shown(m))
          check(
            prEntryOf(KEY).link?.pr?.state === state,
            `the bar shows ${prEntryOf(KEY).link?.pr?.state}, the chat ${state}`
          );
      },
    },
  },
};

/** Never back from merged or closed, across every step. */
function monotonic(m: Machine) {
  let last = -1;
  return () => {
    const state = chatState();
    if (state === null) return;
    check(
      RANK[state] >= last,
      `went back to ${state}\nafter: ${m.log.join(" → ")}`
    );
    last = RANK[state];
  };
}

beforeEach(() => {
  vi.clearAllMocks();
});

afterEach(() => {
  resetFakeGithub();
  queryClient.clear();
});

test(
  "a linked PR shows what GitHub says after every read the sync owes it, and is not read while unwatched and hidden",
  () =>
    hegel.testAsync(
      async (tc) => {
        resetFakeGithub();
        queryClient.clear();
        vi.clearAllMocks();
        const world = fakeGithub();
        installFakeGithub(commands, world);
        vi.mocked(commands.getGithubPrReviewThreads).mockResolvedValue({
          status: "error",
          error: { kind: "other", message: "no threads", retryAfterSecs: null },
        });
        const hasTicket = tc.draw(gs.booleans());
        const done = hasTicket && tc.draw(gs.booleans());
        // A link read before, or one that came from Sacrum unread.
        const saved = tc.draw(gs.sampledFrom<"open" | null>(["open", null]));
        const m: Machine = {
          world,
          hasTicket,
          done,
          worktreeGone: false,
          views: [],
          releaseApp: () => {},
          reported: new Set(["open"]),
          log: [],
        };
        setGithubState(m, "open");
        if (hasTicket) cacheTicket(done);
        seedChats(
          chatSession(CHAT, WT, BRANCH, {
            ticketId: hasTicket ? TICKET : null,
            link: prLink(
              WT,
              BRANCH,
              linkedPr(pullRequest(NUMBER), {
                state: saved,
                title: saved ? "PR title 7" : "",
              })
            ),
          })
        );
        m.releaseApp = retainPrSync();
        await settle(30);
        const never = monotonic(m);
        const wrapped: hegel.stateful.StateMachine<Machine> = {
          ...machine,
          invariants: {
            ...machine.invariants,
            monotonic: { alwaysCheck: true, check: () => never() },
          },
        };
        try {
          await hegel.stateful.runAsync(tc, wrapped, m, { stepCount: 30 });
        } catch (error) {
          throw new Error(`${String(error)}\nafter: ${m.log.join(" → ")}`);
        } finally {
          resetFakeGithub();
        }
      },
      { testCases: 400 }
    ),
  120_000
);
