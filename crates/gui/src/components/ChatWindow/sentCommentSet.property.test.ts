import { required } from "../../test/required";
import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";
import { formatTextCommentsForReply, replyHunk, type DiffCommentHome, type PendingComment, type PendingDiffComment, type PendingGithubThreadComment, type PendingTextComment } from "./assistantTextComments";
import { parseSentComments, type SentComment } from "./sentCommentSet";

const WORDS = ["alpha", "beta", "parser", "x1", "é", "(a)", "tests.", "f()"];
const BREAKS = [" ", " ", "  ", "\n"];
const BODIES = ["", "Why?", "Why this?\nAnd that?", "Fix\n\nit", "1. not an entry", "Follow-up:\nstill the body", "**bold** reply"];
const FOLLOW_UPS = ["", "  ", "Thanks", "Two\n\nparagraphs", "2. listy"];
const PATHS = ["src/a.ts", "dir with space/b.rs", "c"];
const strip = (s: string) => s.replace(/\s+/g, "").replace(/…/g, "");
const drawWords = (tc: TestCase, max: number) => tc.draw(gs.arrays(gs.sampledFrom(WORDS), { minSize: 1, maxSize: max })).map((w) => w + tc.draw(gs.sampledFrom(BREAKS))).join("");

function drawText(tc: TestCase, id: string): PendingTextComment {
  const text = drawWords(tc, 30), start = tc.draw(gs.integers({ minValue: 0, maxValue: text.length - 1 })), end = tc.draw(gs.integers({ minValue: start + 1, maxValue: text.length }));
  return { kind: "text", id, responseId: "r", itemId: null, quote: text.slice(start, end), contextBefore: text.slice(Math.max(0, start - 80), start), contextAfter: text.slice(end, end + 80), body: tc.draw(gs.sampledFrom(BODIES)) };
}

function drawDiff(tc: TestCase, id: string): PendingDiffComment {
  const start = tc.draw(gs.integers({ minValue: 1, maxValue: 400 })), span = tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));
  const rows = Array.from({ length: span + 1 }, (_, i) => `${tc.draw(gs.sampledFrom([" ", "+"]))}row ${String(i)} ${tc.draw(gs.sampledFrom(["", "`x`", "```", "**"]))}`);
  return {
    kind: "diff", id, body: tc.draw(gs.sampledFrom(BODIES)),
    home: tc.draw(gs.sampledFrom<DiffCommentHome>([{ kind: "worktree", wholeBranch: false }, { kind: "tool_call", toolUseId: "t", toolName: "Edit" }, { kind: "tool_call", toolUseId: "t" }])),
    path: tc.draw(gs.sampledFrom(PATHS)), side: "new", startLine: start, endLine: start + span,
    hunk: [`@@ -${String(start)},${String(span + 1)} +${String(start)},${String(span + 1)} @@`, ...rows].join("\n"), outdated: tc.draw(gs.booleans()),
  };
}

function drawGithub(tc: TestCase, id: string): PendingGithubThreadComment {
  const start = tc.draw(gs.integers({ minValue: 1, maxValue: 400 })), span = tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));
  const code = Array.from({ length: span + 1 }, (_, i) => `${tc.draw(gs.sampledFrom(["", "  ", "\t"]))}line ${String(i)}${tc.draw(gs.sampledFrom(["", "`x`", "```", "**", " // > quoted"]))}`).join("\n");
  const who = gs.sampledFrom(["alice", "bob-2", "carol_c"]), discussed = tc.draw(gs.booleans()), lines = discussed || tc.draw(gs.booleans());
  return {
    kind: "github_thread", id, body: tc.draw(gs.sampledFrom(BODIES)), githubThreadId: `PRRT_${id}`, discussionId: discussed ? `d-${id}` : null,
    path: tc.draw(gs.sampledFrom(PATHS)), side: tc.draw(gs.sampledFrom<"new" | "old">(["new", "old"])),
    startLine: lines ? start : null, endLine: lines ? start + span : null, code: discussed || tc.draw(gs.booleans()) ? code : "", author: tc.draw(gs.optional(who)) ?? null,
    comments: tc.draw(gs.arrays(gs.tuples(who, gs.sampledFrom(BODIES)).map(([author, body]) => ({ author, body })), { maxSize: 3 })),
    turns: discussed ? tc.draw(gs.arrays(gs.tuples(gs.sampledFrom<"user" | "assistant">(["user", "assistant"]), gs.sampledFrom(BODIES.filter(Boolean))).map(([role, text]) => ({ role, text })), { maxSize: 3 })) : [],
  };
}

const KINDS = ["text", "diff", "discussion", "github_thread"] as const;
const DRAW: Record<(typeof KINDS)[number], (tc: TestCase, id: string) => PendingComment> = {
  text: drawText, diff: drawDiff, github_thread: drawGithub,
  discussion: (tc, id) => ({ ...drawDiff(tc, id), selectionCode: "code", discussion: { id: `discussion-${id}`, responseId: `reply-${id}`, itemId: null, quote: drawWords(tc, 12).trim(), contextBefore: "", contextAfter: "" } }),
};

function assertGithub(sent: SentComment, c: PendingGithubThreadComment) {
  expect(sent).toMatchObject({ kind: "diff", home: c.author === null ? "GitHub thread" : `GitHub thread from ${c.author}`, path: c.path, startLine: c.startLine, endLine: c.endLine, side: c.side, outdated: false, hunk: c.code });
  let from = 0;
  for (const p of [...c.comments.map((x) => `**${x.author}:**`), ...c.turns.map((t) => (t.role === "user" ? "**You:**" : "**Assistant:**")), c.body.trim()]) {
    const at = sent.body.indexOf(p, from); expect(at).toBeGreaterThanOrEqual(0); from = at + p.length;
  }
  if (c.body.trim()) expect(sent.body.endsWith(c.body.trim())).toBe(true);
}

describe("sent comment set", () => {
  test("parses every formatted message back into its comments", () => {
    hegel.test((tc) => {
      const comments = Array.from({ length: tc.draw(gs.integers({ minValue: 1, maxValue: 4 })) }, (_, i) => DRAW[tc.draw(gs.sampledFrom(KINDS))](tc, `c${String(i)}`));
      for (const c of comments) if (c.kind === "text") tc.assume(c.quote.trim() !== "");
      const followUp = tc.draw(gs.sampledFrom(FOLLOW_UPS));
      const message = formatTextCommentsForReply(comments, followUp), set = required(parseSentComments(message));
      expect(message.startsWith(`${set.heading}:`)).toBe(true);
      expect(set.followUp).toBe(followUp.trim());
      expect(set.comments).toHaveLength(comments.length);
      set.comments.forEach((sent, i) => {
        const c = required(comments[i]);
        expect(sent.number).toBe(i + 1);
        if (c.kind === "github_thread") { assertGithub(sent, c); return; }
        expect(sent.kind).toBe(c.kind);
        const body = c.body.trim();
        expect(sent.body).toBe(c.kind === "diff" && c.discussion ? [`From discussion ${c.discussion.id}:`, ...c.discussion.quote.split("\n").map((l) => (l ? `> ${l}` : ">")), ...(body ? ["", body] : [])].join("\n") : body);
        if (c.kind === "diff" && sent.kind === "diff") {
          expect(sent).toMatchObject({ path: c.path, startLine: c.startLine, endLine: c.endLine, side: c.side, outdated: c.outdated, hunk: replyHunk(c) });
          if (c.discussion) expect(sent.home).toBe("Discussion");
        } else if (c.kind === "text" && sent.kind === "text") {
          expect(strip(sent.selection)).toBe(strip(c.quote));
          expect(strip(c.contextBefore).endsWith(strip(sent.contextBefore))).toBe(true);
          expect(strip(c.contextAfter).startsWith(strip(sent.contextAfter))).toBe(true);
        }
      });
    }, { testCases: 200 });
  });

  test("leaves non-comment-set text to plain rendering", () => {
    const message = formatTextCommentsForReply([{ kind: "text", id: "c", responseId: "r", itemId: null, quote: "beta", contextBefore: "alpha ", contextAfter: " gamma", body: "Why?" }], "Thanks");
    expect(parseSentComments(message)).not.toBeNull();
    for (const text of ["", "Hello there", "Comments on the previous response:\n\n", message.replace("1. ", "2. "), message.replace("   > ", "> "), `${message.split("\n\nFollow-up:")[0]}\n\nFollow-up:\n  `, `Quoted: ${message}`]) expect(parseSentComments(text)).toBeNull();
  });
});
