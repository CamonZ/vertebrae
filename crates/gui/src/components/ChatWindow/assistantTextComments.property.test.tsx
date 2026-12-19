import { required } from "../../test/required";
import { cleanup, render } from "@testing-library/react";
import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";
import { MarkdownContent } from "../shared/MarkdownContent";
import { formatTextCommentsForReply, replyHunk, type PendingDiffComment, type PendingTextComment } from "./assistantTextComments";
import { createDiffComment } from "../thread/toolChange/diffComments";
import { findRow, parsePatch, resolveSelection, spanRows, type HunkRow } from "../thread/toolChange/diffLineMapper";
import { filePatch } from "../thread/toolChange/diffPatchBuilder.test.helpers";
import { drawSelectionPoint } from "../thread/toolChange/diffScenario.test.helpers";

const WORDS = ["alpha", "beta", "parser", "x1", "é", "(a)", "tests.", "f()"];
const BREAKS = [" ", " ", "  ", "\t", "\n", "\n\n", "\r\n"];
const strip = (s: string) => s.replace(/\s+/g, "");
const collapse = (s: string) => s.replace(/\s+/g, " ").trim();
const plain = (n: Node | null) => strip(n?.textContent ?? "").replace(/…/g, "");
const textOutside = (root: Element, edge: "before" | "after") => {
  const strongs = root.querySelectorAll("strong"), range = document.createRange();
  range.selectNodeContents(root);
  if (edge === "before") range.setEndBefore(required(strongs[0]));
  else range.setStartAfter(required(strongs[strongs.length - 1]));
  return strip(range.toString()).replace(/…/g, "");
};
const rowFacts = ({ kind, text, oldLine, newLine, noNewline }: HunkRow) => ({ kind, text, oldLine, newLine, noNewline });

function drawDiffComment(tc: TestCase) {
  const before = Array.from({ length: tc.draw(gs.integers({ minValue: 1, maxValue: 30 })) }, (_, i) => `line ${String(i)}`);
  let next = 1000;
  const after = [...before];
  for (let e = 0, n = tc.draw(gs.integers({ minValue: 1, maxValue: 4 })); e < n; e++) {
    if (after.length && tc.draw(gs.booleans())) after.splice(tc.draw(gs.integers({ minValue: 0, maxValue: after.length - 1 })), tc.draw(gs.integers({ minValue: 1, maxValue: 3 })));
    else after.splice(tc.draw(gs.integers({ minValue: 0, maxValue: after.length })), 0, ...Array.from({ length: tc.draw(gs.integers({ minValue: 1, maxValue: 3 })) }, () => `line ${String(next++)}`));
  }
  const file = parsePatch(filePatch({ path: "f.ts", before, after, context: tc.draw(gs.integers({ minValue: 0, maxValue: 8 })) }))[0] ?? null;
  tc.assume(file !== null && file.hunks.length > 0);
  const f = required(file), span = required(resolveSelection(f, required(drawSelectionPoint(tc, f)).point, required(drawSelectionPoint(tc, f)).point));
  const comment = required(createDiffComment({ id: "c", body: tc.draw(gs.sampledFrom(["", "Why?", "Why\nthis?"])), home: { kind: "worktree", wholeBranch: false }, file: f, span }));
  const code = required(spanRows(f, span)).map((r) => r.text).join("\n");
  return { file: f, comment: tc.draw(gs.booleans()) ? { ...comment, selectionCode: code } : comment };
}

describe("assistantTextComments reply properties", () => {
  test("text comments render one blockquote with bold selection lines and plain reply after", () => {
    hegel.test((tc) => {
      const text = tc.draw(gs.arrays(gs.sampledFrom(WORDS), { minSize: 1, maxSize: 40 })).map((w) => w + tc.draw(gs.sampledFrom(BREAKS))).join("");
      const start = tc.draw(gs.integers({ minValue: 0, maxValue: text.length - 1 })), end = tc.draw(gs.integers({ minValue: start + 1, maxValue: text.length })), quote = text.slice(start, end);
      tc.assume(quote.trim().length > 0);
      const comment: PendingTextComment = { kind: "text", id: "c", responseId: "r", itemId: null, quote, contextBefore: text.slice(Math.max(0, start - 80), start), contextAfter: text.slice(end, end + 80), body: tc.draw(gs.sampledFrom(["", "  ", "Why?", "Why this?\nAnd that?", "Fix\n\nit"])) };
      const message = formatTextCommentsForReply([comment], "");
      expect(message).not.toContain("Comment:");
      const { container } = render(<MarkdownContent text={message} />);
      try {
        const item = required(container.querySelectorAll("ol > li")[0]), bq = required(item.querySelectorAll(":scope > blockquote")[0]);
        expect(item.querySelectorAll(":scope > blockquote")).toHaveLength(1);
        expect(plain(bq)).toContain(strip(quote));
        expect([...bq.querySelectorAll("strong")].map((e) => collapse(e.textContent ?? ""))).toEqual(quote.split(/\r?\n/).map(collapse).filter(Boolean));
        const before = textOutside(bq, "before"), after = textOutside(bq, "after");
        expect(strip(comment.contextBefore).endsWith(before)).toBe(true);
        expect(strip(comment.contextAfter).startsWith(after)).toBe(true);
        if (comment.contextBefore.length < 80) expect(before).toBe(strip(comment.contextBefore));
        if (comment.contextAfter.length < 80) expect(after).toBe(strip(comment.contextAfter));
        const rest = [...item.children].filter((c) => c.compareDocumentPosition(bq) & Node.DOCUMENT_POSITION_PRECEDING);
        expect(strip(rest.map((n) => n.textContent).join(""))).toBe(strip(comment.body));
        expect(rest.every((n) => n.tagName !== "BLOCKQUOTE")).toBe(true);
      } finally { cleanup(); }
    }, { testCases: 150 });
  });

  test("diff comments send selection + up to 3 leading rows without duplication and trim idempotently", () => {
    hegel.test((tc) => {
      const { file, comment } = drawDiffComment(tc), stored = comment.hunk;
      const message = formatTextCommentsForReply([comment], "Follow");
      const end = required(findRow(file, comment.side, comment.endLine));
      const first = end.hunk.rows.findIndex((r) => comment.side === "old" ? r.kind !== "add" && r.oldLine === comment.startLine : r.kind !== "del" && r.newLine === comment.startLine);
      const expected = end.hunk.rows.slice(Math.max(0, first - 3), end.rowIndex + 1).map(rowFacts);
      const lines = message.split("\n"), open = lines.findIndex((l) => l.trim() === "```diff"), close = lines.findIndex((l, i) => i > open && l.trim() === "```");
      expect(required(parsePatch(["--- a/f.ts", "+++ b/f.ts", ...lines.slice(open + 1, close).map((l) => l.slice(3))].join("\n"))[0]).hunks.flatMap((h) => h.rows.map(rowFacts))).toEqual(expected);
      expect(comment.hunk).toBe(stored);
      for (const r of expected) expect(message.split(new RegExp(`${r.text}(?!\\d)`)).length - 1, r.text).toBe(1);
      expect(message).not.toContain("Selected code snapshot"); expect(message).not.toContain("Comment:");
      const once = replyHunk(comment);
      expect(replyHunk({ ...comment, hunk: once })).toBe(once);
      expect(replyHunk({ ...comment, hunk: "no header" } as PendingDiffComment)).toBe("no header");
    }, { testCases: 250 });
  });
});
