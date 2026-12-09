import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { commands, type PublishedPr } from "../../../../bindings";
import { SelectionDiscussionModelContext } from "../../selectionDiscussionState";
import type { DiscussionModel } from "../../../../utils/inlineDiscussionModel";
import type { WalkStep } from "../hunkWalk/walkSteps";
import { parseReviewStory } from "./reviewStory";
import { useReviewStory } from "./useReviewStory";

/*
 * Where stories are kept, through the hook Changes uses:
 * - a story written for a PR with a ticket is saved on that ticket alone
 *   under the PR's name (owner, repo, number) with its base, head and
 *   model, and a reopened PR reads it back without asking the model again;
 *   once the ticket's story is deleted, the PR has none;
 * - a story written without a ticket is kept in this app, and Save to
 *   ticket keeps it on the ticket an ID names, never on anything else,
 *   and this app forgets it;
 * - writing a new story replaces the one the PR has, where it is kept;
 * - a story kept in this app for a conversation with a ticket is saved,
 *   by default, on that ticket, without naming one;
 * - whatever the model returns, the story's walk takes every hunk once;
 * - while the model writes, the hook shows the hunks it was given and the
 *   progress reported for its own request only, and stops listening once
 *   the model answers;
 * - Stop, leaving the PR or unmounting stops the model's request and stops
 *   listening; what it answers afterwards changes nothing, the story stays
 *   as it was and no error is shown;
 * - nothing of one PR (story, order, progress, errors) shows for another;
 * - amending places the hunks the story left out in the chapters the model
 *   names, keeping the story's own;
 * - a model's failure is shown, a story this app cannot keep says so.
 */

/** Stories kept in this app, by PR and head, as the backend keeps them. */
const local = vi.hoisted(() => new Map<string, string>());
const localKey = (pr: { owner: string; repo: string; number: number }) =>
  `${pr.owner}/${pr.repo}#${pr.number}`;

const progress = vi.hoisted(() => ({
  handlers: new Set<(event: { payload: unknown }) => void>(),
  unlistened: 0,
}));

vi.mock("../../../../bindings", () => ({
  events: {
    reviewStoryProgress: {
      listen: vi.fn(async (handler: (event: { payload: unknown }) => void) => {
        progress.handlers.add(handler);
        return () => {
          progress.handlers.delete(handler);
          progress.unlistened++;
        };
      }),
    },
  },
  commands: {
    loadReviewStory: vi.fn(),
    saveReviewStory: vi.fn(),
    generateReviewStory: vi.fn(),
    amendReviewStory: vi.fn(),
    stopReviewStory: vi.fn(async () => true),
    resolveChatAssociationEntity: vi.fn(),
    loadLocalReviewStory: vi.fn(),
    saveLocalReviewStory: vi.fn(),
    forgetLocalReviewStories: vi.fn(),
  },
}));

const load = vi.mocked(commands.loadReviewStory);
const save = vi.mocked(commands.saveReviewStory);
const generate = vi.mocked(commands.generateReviewStory);
const resolve = vi.mocked(commands.resolveChatAssociationEntity);
const keptHere = () => {
  const body = local.get(localKey(STORY_PR));
  return body === undefined ? null : parseReviewStory(body);
};

const PR: PublishedPr = {
  repo: "acme/widgets",
  number: 42,
  headOid: "h1",
  baseOid: "b1",
};
const STORY_PR = { owner: "acme", repo: "widgets", number: 42 };

const steps = ["a", "b", "c"].map(
  (name, i) =>
    ({
      id: `${name}.rs#1:1`,
      path: `${name}.rs`,
      fingerprint: `fp-${name}`,
      rows: [
        {
          kind: "add",
          text: name,
          oldLine: null,
          newLine: i + 1,
          noNewline: false,
        },
      ],
    }) as unknown as WalkStep
);

const model: DiscussionModel = {
  label: "Sonnet",
  error: null,
  harness: "claude",
  providerId: "anthropic",
  modelId: "claude-sonnet-5-5",
  reasoningEffort: null,
  speedTier: null,
  personality: null,
  want: () => undefined,
  ready: () => Promise.resolve(model),
};

const wrapper = ({ children }: { children: ReactNode }) => (
  <SelectionDiscussionModelContext.Provider value={model}>
    {children}
  </SelectionDiscussionModelContext.Provider>
);

const open = (ticketId: string | null, pr: PublishedPr = PR) =>
  renderHook(
    ({ pr }) =>
      useReviewStory({
        pr,
        title: "Widgets",
        ticketId,
        projectPath: "/project",
        worktreePath: "/worktree",
        steps,
        symbols: undefined,
      }),
    { wrapper, initialProps: { pr } }
  );

const stop = vi.mocked(commands.stopReviewStory);
const amend = vi.mocked(commands.amendReviewStory);

/** The model's next answer, given when the test says. */
function held() {
  let answer!: (value: { status: "ok"; data: typeof draft }) => void;
  generate.mockImplementationOnce(
    () => new Promise((resolve) => (answer = resolve))
  );
  return (value = draft) =>
    act(async () => answer({ status: "ok", data: value }));
}

// The model names one hunk twice, one that does not exist, and leaves one out.
const draft = {
  explanation: "Widgets spin.",
  chapters: [
    {
      title: "Spin",
      summary: "How.",
      refs: [
        { hunk: "h2", why: "b" },
        { hunk: "h2", why: "again" },
      ],
    },
    {
      title: "Rest",
      summary: "Else.",
      refs: [
        { hunk: "h9", why: "?" },
        { hunk: "h1", why: "a" },
      ],
    },
  ],
};

beforeEach(() => {
  local.clear();
  vi.mocked(commands.loadLocalReviewStory).mockImplementation(async (pr) => ({
    status: "ok",
    data: local.get(localKey(pr)) ?? null,
  }));
  vi.mocked(commands.saveLocalReviewStory).mockImplementation(
    async (pr, _head, body) => {
      local.set(localKey(pr), body);
      return { status: "ok", data: null };
    }
  );
  vi.mocked(commands.forgetLocalReviewStories).mockImplementation(
    async (pr) => {
      local.delete(localKey(pr));
      return { status: "ok", data: null };
    }
  );
  load.mockResolvedValue({ status: "ok", data: null });
  save.mockImplementation(async () => ({ status: "ok", data: {} as never }));
  generate.mockResolvedValue({ status: "ok", data: draft });
});

afterEach(() => {
  vi.clearAllMocks();
  progress.handlers.clear();
  progress.unlistened = 0;
});

test("a ticket keeps the PR's story, and reopening reads it without asking again", async () => {
  const first = open("ticket-1");
  await waitFor(() => expect(first.result.current.busy).toBeNull());
  expect(first.result.current.story).toBeNull();
  act(() => first.result.current.generate());
  await waitFor(() => expect(first.result.current.story).not.toBeNull());

  expect(generate).toHaveBeenCalledTimes(1);
  expect(generate.mock.calls[0][0]).toMatchObject({
    worktreePath: "/worktree",
    pr: STORY_PR,
    ticketId: "ticket-1",
    model: {
      harness: "claude",
      providerId: "anthropic",
      modelId: "claude-sonnet-5-5",
    },
    hunks: [{ id: "h1" }, { id: "h2" }, { id: "h3" }],
  });
  expect(save).toHaveBeenCalledTimes(1);
  const [ticket, pr, meta, body] = save.mock.calls[0];
  expect([ticket, pr, meta]).toEqual([
    "ticket-1",
    STORY_PR,
    { base: "b1", head: "h1", model: "claude-sonnet-5-5" },
  ]);
  expect(first.result.current.home).toEqual({
    kind: "ticket",
    ticketId: "ticket-1",
  });
  expect(keptHere()).toBeNull();
  expect(first.result.current.dropped).toBe(2);
  const walked = first.result.current.walk!.order.steps.map((s) => s.id);
  expect([...walked].sort()).toEqual(steps.map((s) => s.id).sort());
  expect(walked.at(-1)).toBe("c.rs#1:1");
  first.unmount();

  load.mockResolvedValue({ status: "ok", data: body });
  const reopened = open("ticket-1");
  await waitFor(() => expect(reopened.result.current.story).not.toBeNull());
  expect(load).toHaveBeenLastCalledWith("ticket-1", STORY_PR);
  expect(reopened.result.current.story).toEqual(parseReviewStory(body));
  expect(reopened.result.current.orderKey).toBe("story");
  expect(generate).toHaveBeenCalledTimes(1);
  reopened.unmount();

  // The ticket's story deleted: nothing else brings it back.
  load.mockResolvedValue({ status: "ok", data: null });
  const deleted = open("ticket-1");
  await waitFor(() => expect(deleted.result.current.busy).toBeNull());
  expect(deleted.result.current.story).toBeNull();
});

test("without a ticket the story is kept here until saved to a named ticket", async () => {
  const { result } = open(null);
  await waitFor(() => expect(result.current.busy).toBeNull());
  act(() => result.current.generate());
  await waitFor(() => expect(result.current.story).not.toBeNull());
  expect(load).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
  expect(result.current.home).toEqual({ kind: "local" });
  expect(keptHere()).toEqual(result.current.story);

  resolve.mockResolvedValueOnce({
    status: "ok",
    data: { id: "epic-1", title: "An epic", level: "epic" },
  });
  let saved = true;
  await act(async () => {
    saved = await result.current.saveToTicket("epic1");
  });
  expect(saved).toBe(false);
  expect(save).not.toHaveBeenCalled();
  expect(result.current.error).toMatch(/not a ticket/);

  resolve.mockResolvedValueOnce({
    status: "ok",
    data: { id: "ticket-full", title: "T", level: "ticket" },
  });
  await act(async () => {
    saved = await result.current.saveToTicket(" 78533f39 ");
  });
  expect(saved).toBe(true);
  expect(resolve).toHaveBeenLastCalledWith("/project", "78533f39");
  expect(save).toHaveBeenCalledWith(
    "ticket-full",
    STORY_PR,
    { base: "b1", head: "h1", model: "claude-sonnet-5-5" },
    JSON.stringify(result.current.story)
  );
  expect(result.current.home).toEqual({
    kind: "ticket",
    ticketId: "ticket-full",
  });
  expect(keptHere()).toBeNull();
});

test("a ticket that cannot be written keeps the story here and says so", async () => {
  save.mockResolvedValueOnce({
    status: "error",
    error: { message: "offline" },
  });
  const { result } = open("ticket-1");
  await waitFor(() => expect(result.current.busy).toBeNull());
  act(() => result.current.generate());
  await waitFor(() => expect(result.current.story).not.toBeNull());
  expect(result.current.home).toEqual({ kind: "local" });
  expect(result.current.error).toMatch(/Kept in this app.*offline/);
  expect(keptHere()).toEqual(result.current.story);
});

test("while the model writes, its own request's progress is shown until it answers", async () => {
  let answer!: (value: { status: "ok"; data: typeof draft }) => void;
  generate.mockImplementationOnce(
    () => new Promise((resolve) => (answer = resolve))
  );
  const { result } = open(null);
  await waitFor(() => expect(result.current.busy).toBeNull());
  expect(result.current.progress).toBeNull();
  act(() => result.current.generate());
  await waitFor(() => expect(generate).toHaveBeenCalledTimes(1));
  const { requestId } = generate.mock.calls[0][0];
  expect(result.current.busy).toBe("generating");
  expect(result.current.progress).toMatchObject({
    hunks: 3,
    run: null,
    phase: null,
  });

  const tell = (id: string, tools: number) =>
    act(() =>
      progress.handlers.forEach((handler) =>
        handler({
          payload: {
            requestId: id,
            phase: { kind: "reading", done: 1, parts: 4 },
            progress: {
              tools,
              activity: { kind: "tool", summary: `Read ${tools}` },
            },
          },
        })
      )
    );
  tell("another-request", 9);
  expect(result.current.progress?.run).toBeNull();
  tell(requestId, 2);
  expect(result.current.progress?.run).toEqual({
    tools: 2,
    activity: { kind: "tool", summary: "Read 2" },
  });
  expect(result.current.progress?.phase).toEqual({
    kind: "reading",
    done: 1,
    parts: 4,
  });

  await act(async () => answer({ status: "ok", data: draft }));
  await waitFor(() => expect(result.current.story).not.toBeNull());
  expect(result.current.busy).toBeNull();
  expect(result.current.progress).toBeNull();
  expect(progress.handlers.size).toBe(0);
  expect(progress.unlistened).toBe(1);
});

test("a story kept here is saved, by default, on the conversation's ticket", async () => {
  const kept = {
    version: 1 as const,
    pr: STORY_PR,
    base: "b1",
    head: "h1",
    model: "m",
    explanation: "Kept here.",
    chapters: [],
  };
  local.set(localKey(STORY_PR), JSON.stringify(kept));
  const { result } = open("ticket-1");
  await waitFor(() => expect(result.current.story).toEqual(kept));
  expect(result.current.home).toEqual({ kind: "local" });
  expect(result.current.ticket).toBe("ticket-1");

  let saved = false;
  await act(async () => {
    saved = await result.current.saveToTicket();
  });
  expect(saved).toBe(true);
  expect(resolve).not.toHaveBeenCalled();
  expect(save).toHaveBeenCalledWith(
    "ticket-1",
    STORY_PR,
    { base: "b1", head: "h1", model: "m" },
    JSON.stringify(kept)
  );
  expect(result.current.home).toEqual({ kind: "ticket", ticketId: "ticket-1" });
  expect(keptHere()).toBeNull();
});

test("writing a new story replaces the PR's story where it is kept", async () => {
  const old = {
    version: 1 as const,
    pr: STORY_PR,
    base: "b0",
    head: "h0",
    model: "old",
    explanation: "The old story.",
    chapters: [],
  };
  load.mockResolvedValue({ status: "ok", data: JSON.stringify(old) });
  const { result } = open("ticket-1");
  await waitFor(() => expect(result.current.story).toEqual(old));
  act(() => result.current.generate());
  await waitFor(() =>
    expect(result.current.story?.explanation).toBe(draft.explanation)
  );
  expect(generate).toHaveBeenCalledTimes(1);
  expect(save).toHaveBeenCalledTimes(1);
  expect(save.mock.calls[0].slice(0, 3)).toEqual([
    "ticket-1",
    STORY_PR,
    { base: "b1", head: "h1", model: "claude-sonnet-5-5" },
  ]);
  expect(result.current.home).toEqual({ kind: "ticket", ticketId: "ticket-1" });
  expect(keptHere()).toBeNull();
});

test("Stop stops the model's request; its later answer changes nothing", async () => {
  const answer = held();
  const { result } = open("ticket-1");
  await waitFor(() => expect(result.current.busy).toBeNull());
  act(() => result.current.generate());
  await waitFor(() => expect(progress.handlers.size).toBe(1));
  const { requestId } = generate.mock.calls[0][0];

  act(() => result.current.stop());
  expect(stop).toHaveBeenCalledWith(requestId);
  expect(result.current.busy).toBeNull();
  expect(result.current.progress).toBeNull();
  expect(progress.handlers.size).toBe(0);

  await answer();
  expect(result.current.story).toBeNull();
  expect(result.current.error).toBeNull();
  expect(save).not.toHaveBeenCalled();
  expect(keptHere()).toBeNull();
});

test("unmounting while the model writes stops its request", async () => {
  const answer = held();
  const { result, unmount } = open(null);
  await waitFor(() => expect(result.current.busy).toBeNull());
  act(() => result.current.generate());
  await waitFor(() => expect(progress.handlers.size).toBe(1));
  const { requestId } = generate.mock.calls[0][0];
  unmount();
  expect(stop).toHaveBeenCalledWith(requestId);
  expect(progress.handlers.size).toBe(0);
  await answer();
  expect(keptHere()).toBeNull();
});

test("leaving a PR mid-run stops its request; nothing of it shows for the next", async () => {
  const answer = held();
  const { result, rerender } = open(null);
  await waitFor(() => expect(result.current.busy).toBeNull());
  act(() => result.current.setOrder("source"));
  act(() => result.current.generate());
  await waitFor(() => expect(progress.handlers.size).toBe(1));
  const { requestId } = generate.mock.calls[0][0];

  rerender({ pr: { ...PR, number: 43 } });
  expect(stop).toHaveBeenCalledWith(requestId);
  await waitFor(() => expect(result.current.busy).toBeNull());
  await answer();
  expect(result.current.story).toBeNull();
  expect(result.current.progress).toBeNull();
  expect(result.current.dropped).toBe(0);
  expect(result.current.error).toBeNull();
  expect(result.current.orderKey).toBe("source");
  expect(result.current.scopeKey).toContain("#43");
  expect(keptHere()).toBeNull();
});

test("a PR's slow story read does not show for the PR opened after it", async () => {
  let reply!: (value: { status: "ok"; data: string }) => void;
  load.mockImplementationOnce(() => new Promise((r) => (reply = r)));
  const { result, rerender } = open("ticket-1");
  rerender({ pr: { ...PR, number: 43 } });
  await waitFor(() => expect(result.current.busy).toBeNull());
  await act(async () =>
    reply({
      status: "ok",
      data: JSON.stringify({
        version: 1,
        pr: STORY_PR,
        base: "b1",
        head: "h1",
        model: "m",
        explanation: "Of 42.",
        chapters: [],
      }),
    })
  );
  expect(result.current.story).toBeNull();
});

test("amending places the left-out hunks where the model says, keeping the story's chapters", async () => {
  const told = {
    version: 1 as const,
    pr: STORY_PR,
    base: "b1",
    head: "h1",
    model: "m",
    explanation: "Widgets.",
    chapters: [
      {
        title: "A",
        summary: "",
        refs: [
          { path: "a.rs", scope: "", hash: "fp-a", lines: null, why: "a" },
        ],
      },
    ],
  };
  load.mockResolvedValue({ status: "ok", data: JSON.stringify(told) });
  amend.mockResolvedValue({
    status: "ok",
    data: {
      chapters: [{ title: "New", summary: "Then." }],
      refs: [
        { hunk: "h1", chapter: 0, why: "b too" },
        { hunk: "h2", chapter: 1, why: "c" },
      ],
    },
  });
  const { result } = open("ticket-1");
  await waitFor(() => expect(result.current.walk?.unplaced).toHaveLength(2));
  act(() => result.current.amend());
  await waitFor(() => expect(result.current.walk?.unplaced).toHaveLength(0));

  expect(amend.mock.calls[0][0].hunks.map((h) => h.id)).toEqual(["h1", "h2"]);
  expect(amend.mock.calls[0][1]).toEqual({
    explanation: "Widgets.",
    chapters: [{ title: "A", summary: "" }],
  });
  const chapters = result.current.story!.chapters;
  expect(chapters.map((c) => c.title)).toEqual(["A", "New"]);
  expect(chapters.map((c) => c.refs.map((r) => r.hash))).toEqual([
    ["fp-a", "fp-b"],
    ["fp-c"],
  ]);
  expect(result.current.home).toEqual({ kind: "ticket", ticketId: "ticket-1" });
});

test("a model's failure is shown and leaves no story", async () => {
  generate.mockResolvedValueOnce({
    status: "error",
    error: { message: "The model's run failed: rate limited" },
  });
  const { result } = open(null);
  await waitFor(() => expect(result.current.busy).toBeNull());
  act(() => result.current.generate());
  await waitFor(() => expect(result.current.error).toMatch(/rate limited/));
  expect(result.current.busy).toBeNull();
  expect(result.current.story).toBeNull();
  expect(progress.handlers.size).toBe(0);
});

test("a story this app cannot keep is shown as not saved", async () => {
  vi.mocked(commands.saveLocalReviewStory).mockResolvedValueOnce({
    status: "error",
    error: { message: "disk full" },
  });
  const { result } = open(null);
  await waitFor(() => expect(result.current.busy).toBeNull());
  act(() => result.current.generate());
  await waitFor(() => expect(result.current.story).not.toBeNull());
  expect(result.current.home).toEqual({ kind: "unsaved" });
  expect(result.current.error).toMatch(/disk full/);
});
