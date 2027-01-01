import { required } from "../../test/required";
import { expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { commands, type ReviewThread } from "../../bindings";
import type { ChatSession } from "../../stores/chatStore";
import { placeDiscussions, readSavedDiscussion, savedLinks } from "./restoreSelectionDiscussions";
import { SelectionDiscussions } from "./selectionDiscussions";

const thread = (threadId: string, side: "LEFT" | "RIGHT", parentChatId = "main"): ReviewThread => ({
  threadId, revision: 1, checkoutPath: null,
  payload: { parentChatId, path: side === "LEFT" ? "old" : "new", side, homeKind: "worktree", toolUseId: null, originalCommitId: "commit", originalBlobId: "blob", originalStartLine: 1, originalLine: 1, startLine: 1, line: 1, status: "open", outdatedNoted: false, originKind: "local", originRef: null },
});
const session = (reviewThreadId: string, worktreePath = "/checkout"): ChatSession => ({
  id: reviewThreadId, label: "Discussion", harness: "claude", status: "open", messages: [],
  backendSessionId: null, providerResumeId: "resume", projectPath: "/project",
  discussion: { reviewThreadId, worktreePath, parentChatId: "main" },
});

it("loads only readable anchors from the saved checkout and attaches their sessions", async () => {
  const rows: ReviewThread[] = [
    thread("left", "LEFT"), thread("right", "RIGHT"),
    { ...thread("missing-session", "RIGHT"), checkoutPath: "/checkout" },
    { ...thread("tool", "RIGHT"), checkoutPath: "/checkout", payload: { ...thread("tool", "RIGHT").payload, homeKind: "tool_call", toolUseId: "tool-id" } },
    thread("wrong-parent", "RIGHT", "other"), thread("wrong-checkout", "RIGHT"), thread("unreadable", "RIGHT"),
  ];
  const read = vi.spyOn(commands, "readReviewAnchor").mockImplementation(async (_, id) =>
    id === "unreadable" ? { status: "error", error: "content_unavailable" } : { status: "ok", data: `${id}\n` });
  const sessions = [session("left"), session("right"), { ...session("missing-session"), providerResumeId: null }, session("wrong-parent"), session("wrong-checkout", "/another-worktree"), session("unreadable")];
  const snippets = new Map<string, Promise<string>>();
  const saved = (await Promise.all(rows.map((r) => readSavedDiscussion(r, { worktreePath: "/checkout", parentChatId: "main" }, sessions, snippets)))).filter((r) => r !== null);
  expect(read.mock.calls.map(([p, id]) => [p, id])).toEqual([["/checkout", "left"], ["/checkout", "right"], ["/checkout", "missing-session"], ["/checkout", "tool"], ["/checkout", "unreadable"]]);

  const restored = placeDiscussions(saved);
  expect(restored.map(({ sessionId, anchor }) => [sessionId, anchor.side, anchor.code])).toEqual([
    ["left", "old", "left"], ["right", "new", "right"], [null, "new", "missing-session"], [null, "new", "tool"], ["unreadable", "new", ""],
  ]);
  expect(required(restored[3]).anchor.home).toEqual({ kind: "tool_call", toolUseId: "tool-id" });
  expect(restored[2]).toMatchObject({ status: { kind: "detached" }, anchor: { code: "missing-session" } });

  const controller = new SelectionDiscussions();
  controller.restore([...restored, ...restored]);
  controller.restore(restored);
  expect(controller.getSnapshot().threads).toEqual(restored);
  expect(controller.getSnapshot().activeId).toBeNull();
  const first = required(restored[0]);
  controller.ask(first.anchor, first.id, first.git.capture);
  expect(controller.getSnapshot().activeId).toBe(first.id);
  expect(controller.getSnapshot().threads).toEqual(restored);
});

it("restores a linked discussion at its own lines, with its links", () => {
  hegel.test((tc) => {
    const originRef = tc.draw(gs.sampledFrom([null, "full-file:null"]));
    const links = tc.draw(gs.sampledFrom([
      undefined, [],
      [{ kind: "context" as const, threadId: "PRRT_kwDOsynthetic1" }],
      [{ kind: "context" as const, threadId: "PRRT_kwDOsynthetic1" }, { kind: "posted" as const, threadId: "PRRT_kwDOsynthetic1", commentId: "PRRC_kwDOsynthetic2" }],
    ]));
    const status = tc.draw(gs.sampledFrom(["open", "outdated"] as const));
    const row = thread("saved", "RIGHT");
    const [restored] = placeDiscussions(
      [{ thread: { ...row, checkoutPath: "/checkout", payload: { ...row.payload, originRef, status, links } }, home: { kind: "worktree" } as const, ...(originRef && { fullFile: { checkout: "/checkout" } }), sessionId: null, code: "after" }]
    );
    expect(required(restored).links).toEqual((links ?? []).map((l) => ({ commentId: null, ...l })));
    expect(savedLinks({ links })).toEqual(required(restored).links);
    expect(required(restored).status.kind).toBe(status === "outdated" ? "outdated" : originRef ? "inline" : "detached");
  }, { testCases: 100 });
});

it("restores a discussion on a current file, and none on a turn's recorded text", async () => {
  const read = vi.spyOn(commands, "readReviewAnchor").mockReset().mockResolvedValue({ status: "ok", data: "code\n" });
  const saved = (originRef: string) => {
    const row = thread("saved", "RIGHT");
    const scope = { worktreePath: "/checkout", parentChatId: "main" };
    return readSavedDiscussion({ ...row, checkoutPath: "/main", payload: { ...row.payload, originRef } }, scope, [], new Map());
  };

  for (const retired of ['full-file:["main","turn-1"]', 'full-file:["other","turn-1"]', "full-file:{broken"]) {
    expect(await saved(retired)).toBeNull();
  }
  expect(read).not.toHaveBeenCalled();
  expect(await saved("full-file:null")).toMatchObject({ fullFile: { checkout: "/main" }, code: "code" });
  read.mockRestore();
});
