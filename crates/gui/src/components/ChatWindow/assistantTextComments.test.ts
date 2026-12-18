import { required } from "../../test/required";
import { describe, expect, it } from "vitest";
import {
  formatTextCommentsForReply,
  replyHunk,
  textSelectionToAnchor,
  type PendingDiffComment,
  type PendingTextComment,
} from "./assistantTextComments";

function selectText(text: string, start: number, end: number) {
  const node = document.createTextNode(text);
  const p = document.createElement("p"); p.append(node);
  const resp = document.createElement("div");
  resp.dataset.localChatAssistantResponseId = "response-item-7";
  resp.dataset.localChatAssistantItemId = "item-7";
  resp.append(p);
  const main = document.createElement("main"); main.append(resp);
  document.body.append(main);
  const range = document.createRange(); range.setStart(node, start); range.setEnd(node, end);
  const sel = required(window.getSelection()); sel.removeAllRanges(); sel.addRange(range);
  return { sel, main };
}

describe("assistant text comments", () => {
  it("captures exact quote/context (including repeated occurrences) and rejects invalid selections", () => {
    const first = selectText("Read this carefully, then update the parser.", 10, 19);
    expect(textSelectionToAnchor(first.sel, first.main)).toEqual({
      responseId: "response-item-7", itemId: "item-7", quote: "carefully",
      contextBefore: "Read this ", contextAfter: ", then update the parser.",
    });
    first.main.remove(); first.sel.removeAllRanges();

    const repeat = selectText("same, then same.", 11, 15);
    expect(textSelectionToAnchor(repeat.sel, repeat.main)).toMatchObject({ quote: "same", contextBefore: "same, then ", contextAfter: "." });
    repeat.main.remove(); repeat.sel.removeAllRanges();

    const ws = selectText("   ", 0, 3);
    expect(textSelectionToAnchor(ws.sel, ws.main)).toBeNull();
    const outside = document.createTextNode("outside"); document.body.append(outside);
    const outRange = document.createRange(); outRange.selectNodeContents(outside);
    ws.sel.removeAllRanges(); ws.sel.addRange(outRange);
    expect(textSelectionToAnchor(ws.sel, ws.main)).toBeNull();

    const secondResp = document.createElement("div"); secondResp.dataset.localChatAssistantResponseId = "r8";
    const secondText = document.createTextNode("another"); secondResp.append(secondText); ws.main.append(secondResp);
    const cross = document.createRange();
    cross.setStart(required(required(ws.main.querySelector("p")).firstChild), 0);
    cross.setEnd(secondText, 7);
    ws.sel.removeAllRanges(); ws.sel.addRange(cross);
    expect(textSelectionToAnchor(ws.sel, ws.main)).toBeNull();
    ws.main.remove(); outside.remove(); ws.sel.removeAllRanges();
  });

  const baseText: PendingTextComment = { kind: "text", id: "t1", responseId: "r", itemId: null, quote: "x", contextBefore: "", contextAfter: "", body: "What is x?" };
  const worktreeComment: PendingDiffComment = {
    kind: "diff", id: "d1", body: "  Rename this.  ", home: { kind: "worktree", wholeBranch: false },
    path: "src/a.ts", side: "new", startLine: 12, endLine: 12, hunk: "@@ -10,3 +10,3 @@\n ctx\n-old\n+new", outdated: false,
  };
  const toolComment: PendingDiffComment = {
    kind: "diff", id: "d2", body: "Why removed?\nExplain.", home: { kind: "tool_call", toolUseId: "tool-1", toolName: "Edit" },
    path: "src/b.ts", side: "old", startLine: 4, endLine: 6, hunk: "@@ -3,4 +3,2 @@\n ctx\n-a\n-b\n-c", outdated: true,
  };

  it("formats text, diff, and mixed comments with follow-ups and fence widening", () => {
    expect(formatTextCommentsForReply([baseText], "")).toBe("Comments on the previous response:\n\n1. Selected text:\n   > **x**\n\n   What is x?");
    expect(formatTextCommentsForReply([worktreeComment], "")).toBe(
      "Review comments on the worktree changes:\n\n1. All Changes · src/a.ts:12 (new)\n   ```diff\n   @@ -10,3 +10,3 @@\n    ctx\n   -old\n   +new\n   ```\n\n   Rename this."
    );
    expect(formatTextCommentsForReply([toolComment], "")).toContain(
      "1. Tool call Edit src/b.ts · src/b.ts:4-6 (old) [outdated]\n   ```diff\n   @@ -3,4 +3,1 @@\n    ctx\n   -a\n   -b\n   -c\n   ```\n\n   Why removed?\n   Explain."
    );
    const mixed = formatTextCommentsForReply([baseText, worktreeComment], "Thanks.");
    expect(mixed).toContain("Comments on the previous response and on the worktree changes:");
    expect(mixed).toContain("2. All Changes · src/a.ts:12 (new)");
    expect(mixed).toContain("Follow-up:\nThanks.");

    const fenced = formatTextCommentsForReply([{ ...toolComment, outdated: false, home: { kind: "tool_call", toolUseId: "t1" }, hunk: "@@ -1 +1 @@\n-a\n+```ts" }], "");
    expect(fenced).toContain("1. Tool call src/b.ts · src/b.ts:4-6 (old)\n");
    expect(fenced).toContain("   ````diff\n   @@ -1 +1 @@\n   -a\n   +```ts\n   ````\n");
  });

  it("trims replyHunk to selection + 3 context rows, keeps new-file header valid, and leaves unmatched hunks intact", () => {
    const hunk = ["@@ -1,8 +1,9 @@ fn main", " one", " two", " three", " four", " five", "+six", "+seven"].join("\n");
    const msg = formatTextCommentsForReply([{ ...worktreeComment, body: "", selectionCode: "six\nseven", startLine: 6, endLine: 7, hunk }], "Why?");
    expect(msg).toContain("   @@ -3,3 +3,5 @@ fn main\n    three\n    four\n    five\n   +six\n   +seven\n");
    expect(msg).not.toContain("Selected code snapshot");
    expect(replyHunk({ ...worktreeComment, startLine: 5, endLine: 5, hunk: "@@ -0,0 +1,6 @@\n+a\n+b\n+c\n+d\n+e" })).toBe("@@ -0,0 +2,4 @@\n+b\n+c\n+d\n+e");
    expect(replyHunk({ ...worktreeComment, startLine: 99, endLine: 99 })).toBe(worktreeComment.hunk);
  });

  it("quotes multi-line selections, keeps punctuation bold parseable, and marks cut context with ellipsis", () => {
    const multi = formatTextCommentsForReply([{
      ...baseText, quote: "First point.\n\nSecond point.\n", contextBefore: "Intro line\n\n", contextAfter: "\nNext\nheading", body: "Pick one.",
    }], "");
    expect(multi).toContain("   > Intro line **First point.**\n   >\n   > **Second point.** Next heading");

    const quoted = (quote: string, contextBefore: string, contextAfter: string) =>
      formatTextCommentsForReply([{ ...baseText, quote, contextBefore, contextAfter, body: "?" }], "").split("\n")[3];
    expect(quoted("(", "call ", "a) now")).toBe("   > call **(** a) now");
    expect(quoted("x.", "fi", "y")).toBe("   > fi**x.** y");
    expect(quoted("ars", "p", "er")).toBe("   > p**ars**er");
    expect(quoted("(a)", "see ", " here")).toBe("   > see **(a)** here");

    const cut = formatTextCommentsForReply([{
      ...baseText, quote: "selected", contextBefore: `${"x".repeat(5)} ${"word ".repeat(15)}`.slice(-80), contextAfter: ` ${"next ".repeat(16)}`.slice(0, 80), body: "Hm",
    }], "").split("\n")[3];
    expect(required(cut).startsWith("   > …")).toBe(true);
    expect(required(cut).endsWith("…")).toBe(true);
    expect(cut).toContain("**selected**");
    expect(cut).not.toMatch(/\s\S{1,3}…$/);
  });
});
