import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ComparisonSnapshot, GithubThreadPlacement } from "../../../../bindings";
import type { ChatMessage } from "../../../../stores/chatStore";
import { required } from "../../../../test/required";
import { reviewLocation, reviewRange } from "../../reviewAnchors";
import type { CodeSelection } from "../../selectionDiscussions";
import { at, reviewThread } from "./fixture";
import { canDiscussGithub, discussionTurns, githubDiscussionAnchor, githubDiscussionTarget, githubThreadAttachment, githubThreadPlace } from "./githubDiscussion";
import { buildReviewModel } from "./model";

const COMMIT = (d: string) => d.repeat(40);
const line = gs.integers({ minValue: 1, maxValue: 400 });
const span = gs.integers({ minValue: 0, maxValue: 3 });

const placements = gs.oneOf<GithubThreadPlacement>(
  gs.tuples(line, span, line).map(([end, w, pub]) => ({ kind: "anchored", startLine: Math.max(1, end - w), line: end, publishedLine: pub })),
  gs.tuples(line, span).map(([end, w]): GithubThreadPlacement => {
    const startLine = Math.max(1, end - w);
    const published = Array.from({ length: end - startLine + 3 }, (_, i) => startLine - 1 + i)
      .filter((n) => n >= 1)
      .map((n) => ({ number: n, text: `published ${String(n)}`, focus: startLine <= n && n <= end }));
    return { kind: "edited", startLine, line: end, published, editedLines: [end], publishedCommit: COMMIT("4") };
  }),
  gs.tuples(line, span).map(([end, w]) => ({ kind: "unverified", startLine: Math.max(1, end - w), line: end })),
  gs.tuples(gs.optional(line), span, gs.booleans()).map(([end, w, local]): GithubThreadPlacement => {
    const read = end != null && local;
    return { kind: "outdated", originalStartLine: end == null ? null : Math.max(1, end - w), originalLine: end ?? null, original: read ? [{ number: end, text: "let x = 0;", focus: true }] : [], originalCommit: read ? COMMIT("3") : null };
  }),
  gs.sampledFrom<GithubThreadPlacement>([{ kind: "file_level" }, { kind: "not_shown" }, { kind: "unplaceable", reason: "invalid_anchor" }])
);
const comparisons = gs.tuples(gs.booleans(), gs.booleans()).map(([working_tree, merge_base]): ComparisonSnapshot => ({
  base_commit: COMMIT("a"), selected_base_commit: COMMIT("a"), target_commit: COMMIT("b"), working_tree, merge_base,
}));

describe("GitHub thread discussion target", () => {
  test("matches selection target, fallback place, and attachment invariants", () => {
    hegel.test((tc) => {
      const side = tc.draw(gs.sampledFrom(["LEFT", "RIGHT"] as const));
      const path = tc.draw(gs.sampledFrom(["src/lib.rs", "a b/c.ts"]));
      const fileLevel = tc.draw(gs.booleans());
      const anchorLine = tc.draw(gs.optional(line)) ?? null;
      const thread = reviewThread("PRRT_1", { path, side, fileLevel, line: fileLevel ? null : anchorLine, startLine: null, originalLine: fileLevel ? null : 9 });
      const placed = required(buildReviewModel(7, [thread], [at(thread.id, tc.draw(placements))], false).byThread.get(thread.id));
      const comparison = tc.draw(comparisons);
      const target = githubDiscussionTarget(placed, comparison);
      expect(canDiscussGithub(placed)).toBe(target !== null);

      if (placed.kind === "line" && placed.drift.kind === "edited") {
        expect(target).toEqual({ githubThreadId: thread.id, location: { path, side, source: { kind: "worktree", commit: placed.drift.commit } }, range: { startLine: placed.startLine, line: placed.line } });
      } else if (placed.kind === "line" && placed.drift.kind !== "unverified") {
        const sel: CodeSelection = { path, side: side === "LEFT" ? "old" : "new", startLine: placed.startLine, endLine: placed.line, code: "", file: { oldPath: path, newPath: path, hunks: [] }, home: { kind: "worktree", wholeBranch: false } };
        expect(target).toEqual({ githubThreadId: thread.id, location: reviewLocation(sel, "chat", comparison), range: reviewRange(sel) });
        const anchor = githubDiscussionAnchor(required(target), "code", null);
        expect(reviewRange(anchor)).toEqual(required(target).range);
        expect(anchor.side).toBe(sel.side);
      } else if (placed.kind === "outdated" && placed.originalCommit && placed.originalLine !== null) {
        expect(target).toEqual({ githubThreadId: thread.id, location: { path, side, source: { kind: "worktree", commit: placed.originalCommit } }, range: { startLine: placed.originalStartLine ?? placed.originalLine, line: placed.originalLine } });
      } else {
        expect(target).toBeNull();
      }

      const place = githubThreadPlace(placed, comparison, null);
      const snippet = placed.kind === "outdated" ? placed.original : placed.kind === "line" && placed.drift.kind === "edited" ? placed.published : null;
      const code = target && snippet ? snippet.filter(({ number }) => target.range.startLine <= number && number <= target.range.line).map(({ text }) => text).join("\n") : "";
      const end = fileLevel ? null : (anchorLine ?? 9);
      expect(place).toEqual({ path, side: side === "LEFT" ? "old" : "new", startLine: target ? target.range.startLine : end, endLine: target ? target.range.line : end, code });
      expect(githubThreadAttachment(thread.id, thread, place, null, "a")).toMatchObject({ githubThreadId: thread.id, discussionId: null, turns: [], author: "alice", ...place });
    }, { testCases: 200 });
  });

  test("attaches non-blank user and top-level assistant turns in order", () => {
    const msgs: ChatMessage[] = [
      { kind: "user", text: "why?", timestamp: "t" }, { kind: "user", text: "  ", timestamp: "t" },
      { kind: "tool_call", toolName: "Read", toolId: "r", input: "{}", timestamp: "t" },
      { kind: "assistant", text: "child", timestamp: "t", parentToolUseId: "task" },
      { kind: "assistant", text: "", timestamp: "t" }, { kind: "assistant", text: "because", timestamp: "t" },
    ];
    expect(discussionTurns(msgs)).toEqual([{ role: "user", text: "why?" }, { role: "assistant", text: "because" }]);
  });
});
