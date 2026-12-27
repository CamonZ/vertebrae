import { required } from "../../../../test/required";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { commands as commandBindings, type PublishedPr } from "../../../../bindings";
import { SelectionDiscussionModelContext } from "../../selectionDiscussionState";
import type { DiscussionModel } from "../../../../utils/inlineDiscussionModel";
import type { WalkStep } from "../hunkWalk/walkSteps";
import { parseReviewStory } from "./reviewStory";
import { useReviewStory } from "./useReviewStory";

const local = vi.hoisted(() => new Map<string, string>());
const progress = vi.hoisted(() => ({ handlers: new Set<(e: { payload: unknown }) => void>(), unlistened: 0 }));
const commands = vi.mocked(commandBindings);
const key = (pr: { owner: string; repo: string; number: number }) => `${pr.owner}/${pr.repo}#${String(pr.number)}`;

vi.mock("../../../../bindings", () => ({
  events: {
    reviewStoryProgress: {
      listen: vi.fn(async (h: (e: { payload: unknown }) => void) => {
        progress.handlers.add(h);
        return () => { progress.handlers.delete(h); progress.unlistened++; };
      }),
    },
  },
  commands: {
    loadReviewStory: vi.fn(), saveReviewStory: vi.fn(), generateReviewStory: vi.fn(), amendReviewStory: vi.fn(),
    stopReviewStory: vi.fn(async () => true), resolveChatAssociationEntity: vi.fn(),
    loadLocalReviewStory: vi.fn(), saveLocalReviewStory: vi.fn(), forgetLocalReviewStories: vi.fn(),
  },
}));

const PR: PublishedPr = { repo: "acme/widgets", number: 42, headOid: "h1", baseOid: "b1" };
const STORY_PR = { owner: "acme", repo: "widgets", number: 42 };
const keptHere = () => { const b = local.get(key(STORY_PR)); return b === undefined ? null : parseReviewStory(b); };
const steps = ["a", "b", "c"].map((n, i) => ({
  id: `${n}.rs#1:1`, path: `${n}.rs`, fingerprint: `fp-${n}`,
  rows: [{ kind: "add", text: n, oldLine: null, newLine: i + 1, noNewline: false }],
}) as unknown as WalkStep);
const model: DiscussionModel = {
  label: "Sonnet", error: null, harness: "claude", providerId: "anthropic", modelId: "claude-sonnet-5-5",
  reasoningEffort: null, speedTier: null, personality: null, want: () => undefined, ready: () => Promise.resolve(model),
};
const wrapper = ({ children }: { children: ReactNode }) => <SelectionDiscussionModelContext.Provider value={model}>{children}</SelectionDiscussionModelContext.Provider>;
const open = (ticketId: string | null, pr: PublishedPr = PR) => renderHook(
  ({ pr }) => useReviewStory({ pr, title: "Widgets", ticketId, projectPath: "/project", worktreePath: "/worktree", steps, symbols: undefined }),
  { wrapper, initialProps: { pr } }
);
const draft = {
  title: "Widgets",
  explanation: "Widgets spin.",
  chapters: [
    { title: "Spin", summary: "How.", refs: [{ hunk: "h2", why: "b" }, { hunk: "h2", why: "again" }] },
    { title: "Rest", summary: "Else.", refs: [{ hunk: "h9", why: "?" }, { hunk: "h1", why: "a" }] },
  ],
};

beforeEach(() => {
  local.clear();
  commands.loadLocalReviewStory.mockImplementation(async (pr) => ({ status: "ok", data: local.get(key(pr)) ?? null }));
  commands.saveLocalReviewStory.mockImplementation(async (pr, _h, body) => { local.set(key(pr), body); return { status: "ok", data: null }; });
  commands.forgetLocalReviewStories.mockImplementation(async (pr) => { local.delete(key(pr)); return { status: "ok", data: null }; });
  commands.loadReviewStory.mockResolvedValue({ status: "ok", data: null });
  commands.saveReviewStory.mockImplementation(async () => ({ status: "ok", data: {} as never }));
  commands.generateReviewStory.mockResolvedValue({ status: "ok", data: draft });
});
afterEach(() => { vi.clearAllMocks(); progress.handlers.clear(); progress.unlistened = 0; });

test("ticket story lifecycle: generates, deduplicates walk, saves, and reloads", async () => {
  const first = open("ticket-1");
  await waitFor(() => { expect(first.result.current.busy).toBeNull(); });
  act(() => { first.result.current.generate(); });
  await waitFor(() => { expect(first.result.current.story).not.toBeNull(); });
  const [ticket, pr, meta, body] = required(commands.saveReviewStory.mock.calls[0]);
  expect([ticket, pr, meta]).toEqual(["ticket-1", STORY_PR, { base: "b1", head: "h1", model: "claude-sonnet-5-5" }]);
  expect(first.result.current.home).toEqual({ kind: "ticket", ticketId: "ticket-1" });
  expect(first.result.current.dropped).toBe(2);
  expect(required(first.result.current.walk).order.steps.map((s) => s.id)).toEqual(["b.rs#1:1", "a.rs#1:1", "c.rs#1:1"]);
  first.unmount();

  commands.loadReviewStory.mockResolvedValue({ status: "ok", data: body });
  const reopened = open("ticket-1");
  await waitFor(() => { expect(reopened.result.current.story).toEqual(parseReviewStory(body)); });
  expect(reopened.result.current.orderKey).toBe("story");
  expect(commands.generateReviewStory).toHaveBeenCalledTimes(1);
});

test("local story saves to named ticket and falls back to local on ticket write error", async () => {
  const { result } = open(null);
  await waitFor(() => { expect(result.current.busy).toBeNull(); });
  act(() => { result.current.generate(); });
  await waitFor(() => { expect(result.current.home).toEqual({ kind: "local" }); });
  expect(keptHere()).toEqual(result.current.story);

  commands.resolveChatAssociationEntity.mockResolvedValueOnce({ status: "ok", data: { id: "e1", title: "E", level: "epic" } });
  let saved = true;
  await act(async () => { saved = await result.current.saveToTicket("e1"); });
  expect([saved, result.current.error]).toEqual([false, expect.stringMatching(/not a ticket/)]);

  commands.resolveChatAssociationEntity.mockResolvedValueOnce({ status: "ok", data: { id: "t-full", title: "T", level: "ticket" } });
  await act(async () => { saved = await result.current.saveToTicket(" 78533f39 "); });
  expect([saved, result.current.home, keptHere()]).toEqual([true, { kind: "ticket", ticketId: "t-full" }, null]);

  commands.saveReviewStory.mockResolvedValueOnce({ status: "error", error: { message: "offline" } });
  const fb = open("ticket-1");
  await waitFor(() => { expect(fb.result.current.busy).toBeNull(); });
  act(() => { fb.result.current.generate(); });
  await waitFor(() => { expect(fb.result.current.home).toEqual({ kind: "local" }); });
  expect(fb.result.current.error).toMatch(/Kept in this app.*offline/);
});

test("tracks own request progress, stops on PR switch, and amends unplaced hunks", async () => {
  let answer: (v: { status: "ok"; data: typeof draft }) => void = () => {};
  commands.generateReviewStory.mockImplementationOnce(() => new Promise((r) => { answer = r; }));
  const { result, rerender } = open(null);
  await waitFor(() => { expect(result.current.busy).toBeNull(); });
  act(() => { result.current.generate(); });
  await waitFor(() => { expect(progress.handlers.size).toBe(1); });
  const { requestId } = required(commands.generateReviewStory.mock.calls[0])[0];
  const emit = (id: string, tools: number) => {
    act(() => { progress.handlers.forEach((h) => { h({ payload: { requestId: id, phase: { kind: "reading", done: 1, parts: 4 }, progress: { tools, activity: { kind: "tool", summary: `R${String(tools)}` } } } }); }); });
  };
  emit("other", 9);
  expect(result.current.progress?.run).toBeNull();
  emit(requestId, 2);
  expect(result.current.progress?.run).toEqual({ tools: 2, activity: { kind: "tool", summary: "R2" } });
  rerender({ pr: { ...PR, number: 43 } });
  expect(commands.stopReviewStory).toHaveBeenCalledWith(requestId);
  await act(async () => { answer({ status: "ok", data: draft }); });
  expect([result.current.story, progress.handlers.size]).toEqual([null, 0]);

  const told = { version: 1 as const, pr: STORY_PR, base: "b1", head: "h1", model: "m", explanation: "W.", chapters: [{ title: "A", summary: "", refs: [{ path: "a.rs", scope: "", hash: "fp-a", lines: null, why: "a" }] }] };
  commands.loadReviewStory.mockResolvedValue({ status: "ok", data: JSON.stringify(told) });
  commands.amendReviewStory.mockResolvedValue({ status: "ok", data: { chapters: [{ title: "New", summary: "" }], refs: [{ hunk: "h1", chapter: 0, why: "b" }, { hunk: "h2", chapter: 1, why: "c" }] } });
  const am = open("ticket-1");
  await waitFor(() => { expect(am.result.current.walk?.unplaced).toHaveLength(2); });
  act(() => { am.result.current.amend(); });
  await waitFor(() => { expect(am.result.current.walk?.unplaced).toHaveLength(0); });
  expect(required(am.result.current.story).chapters.map((c) => c.refs.map((r) => r.hash))).toEqual([["fp-a", "fp-b"], ["fp-c"]]);
});
