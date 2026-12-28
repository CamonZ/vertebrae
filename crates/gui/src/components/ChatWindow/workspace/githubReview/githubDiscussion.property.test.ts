import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ChatMessage } from "../../../../stores/chatStore";
import type { SelectionThread } from "../../selectionDiscussions";
import { reviewThread } from "./fixture";
import { discussionPlace, discussionTurns, githubThreadAttachment } from "./githubDiscussion";

const MESSAGES: ChatMessage[] = [
  { kind: "user", text: "why?", timestamp: "t" }, { kind: "user", text: "  ", timestamp: "t" },
  { kind: "tool_call", toolName: "Read", toolId: "r", input: "{}", timestamp: "t" },
  { kind: "assistant", text: "child", timestamp: "t", parentToolUseId: "task" },
  { kind: "assistant", text: "", timestamp: "t" }, { kind: "assistant", text: "because", timestamp: "t" },
];
const TURNS = [{ role: "user", text: "why?" }, { role: "assistant", text: "because" }];

test("a discussion's turns are its non-blank questions and top-level answers, in order", () => {
  expect(discussionTurns(MESSAGES)).toEqual(TURNS);
});

test("a thread is attached at the lines its discussion captured, known to GitHub or not", () => {
  hegel.test((tc) => {
    const startLine = tc.draw(gs.integers({ minValue: 1, maxValue: 400 }));
    const place = {
      path: tc.draw(gs.sampledFrom(["src/lib.rs", "a b/c.ts"])),
      side: tc.draw(gs.sampledFrom(["old", "new"] as const)),
      startLine,
      endLine: startLine + tc.draw(gs.integers({ minValue: 0, maxValue: 3 })),
      code: "let x = 0;",
    };
    const anchor = { ...place, file: { oldPath: null, newPath: place.path, hunks: [] }, home: { kind: "worktree", wholeBranch: false } };
    const shown = discussionPlace({ anchor } as unknown as SelectionThread);
    expect(shown).toEqual(place);

    const known = tc.draw(gs.booleans());
    const thread = known ? reviewThread("PRRT_1", { author: "alice", body: "Why retry?" }) : undefined;
    expect(githubThreadAttachment("PRRT_1", thread, shown, { id: "d-1", messages: MESSAGES }, "a")).toEqual({
      kind: "github_thread", id: "a", body: "", githubThreadId: "PRRT_1", discussionId: "d-1", ...place,
      author: known ? "alice" : null,
      comments: known ? [{ author: "alice", body: "Why retry?" }] : [],
      turns: TURNS,
    });
  });
});
