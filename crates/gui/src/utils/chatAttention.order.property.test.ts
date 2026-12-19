import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { byAttention, chatAttentionRank, type ChatAttentionState } from "./chatAttention";

const SETTLED_ORDER: ChatAttentionState[] = ["blocked", "error", "needs-you", "your-turn", "running", "closed", "idle"];

test("chats sort into the one attention order, keeping their order within a state", () => {
  expect([...SETTLED_ORDER].sort((a, b) => chatAttentionRank(a) - chatAttentionRank(b))).toEqual(SETTLED_ORDER);

  hegel.test((tc) => {
    const states = tc.draw(gs.arrays(gs.sampledFrom(SETTLED_ORDER), { maxSize: 10 }));
    const chats = states.map((state, index) => ({ index, attention: { state, reason: null, since: null } }));

    const sorted = byAttention(chats);
    const ranks = sorted.map((chat) => chatAttentionRank(chat.attention.state));

    expect(sorted.map((chat) => chat.index).sort((a, b) => a - b)).toEqual(chats.map((chat) => chat.index));
    expect(ranks).toEqual([...ranks].sort((a, b) => a - b));

    for (const state of SETTLED_ORDER) {
      const within = sorted.filter((chat) => chat.attention.state === state).map((chat) => chat.index);
      expect(within).toEqual([...within].sort((a, b) => a - b));
    }
  });
});
