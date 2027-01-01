import { expect, it } from "vitest";
import { withFileReferenceReplyIds } from "./fileReferenceReplyIds";
import type { ChatMessage } from "../stores/chatStore";

const assistant = (timestamp: string, text = "`src/a.ts`"): Extract<ChatMessage, { kind: "assistant" }> => ({
  kind: "assistant",
  timestamp,
  text,
});

it("isolates same-timestamp legacy replies and preserves provider identity", () => {
  const replies = withFileReferenceReplyIds([
    assistant("same"),
    assistant("same"),
    { ...assistant("same"), itemId: "provider-item" },
  ]);
  expect(new Set(replies.map((r) => r.kind === "assistant" && r.referenceReplyId)).size).toBe(3);
  expect(replies[2]).toMatchObject({ referenceReplyId: "provider-item" });
});

it("keeps legacy identity stable across edits, pagination and presentation segmentation", () => {
  const original = withFileReferenceReplyIds([assistant("time")]).at(0);
  const paginated = withFileReferenceReplyIds([assistant("older"), assistant("time", "Edited reply")]).at(1);
  expect(original?.kind === "assistant" && original.referenceReplyId).toBe(
    paginated?.kind === "assistant" && paginated.referenceReplyId
  );
  const enriched = withFileReferenceReplyIds([assistant("same"), assistant("same")]);
  expect(withFileReferenceReplyIds(enriched.slice(1))).toEqual(enriched.slice(1));
});
