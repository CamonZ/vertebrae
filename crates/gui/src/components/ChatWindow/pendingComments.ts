import type { KeyboardEvent } from "react";
import {
  codeCommentHeading,
  lineRangeSuffix,
  type PendingCodeComment,
  type PendingComment,
} from "./assistantTextComments";

/** What Send to main chat attached; its own text is optional. */
export function isAttachment(comment: PendingComment): boolean {
  return (
    comment.kind === "github_thread" ||
    (comment.kind === "diff" && comment.selectionCode !== undefined)
  );
}

/** The in-diff bubble of a diff comment, when the diff is on screen. */
export function diffBubbleFor(
  chips: HTMLElement | null,
  comment: PendingComment
): HTMLElement | null {
  if (comment.kind !== "diff") return null;

  const workspace = chips?.closest(".chat-with-changes");
  return (
    Array.from(
      workspace?.querySelectorAll<HTMLElement>("[data-diff-comment-id]") ?? []
    ).find((element) => element.dataset.diffCommentId === comment.id) ?? null
  );
}

/** The transcript a main chat comment quotes: the chat's, or its discussion's. */
export function mainChatTranscriptOf(
  chips: HTMLElement,
  comment: PendingComment
): HTMLElement | null {
  const discussion = comment.kind === "diff" ? comment.discussion : undefined;
  const transcript = discussion
    ? `[data-discussion-transcript="${CSS.escape(discussion.id)}"]`
    : "[data-transcript-viewport]";

  return (
    chips
      .closest(".chat-with-changes")
      ?.querySelector<HTMLElement>(transcript) ?? null
  );
}

/** `file.ts:12-14` for a chip; the full path is in the popover. */
export function chipDiffLabel(comment: PendingCodeComment): string {
  const name = comment.path.split("/").pop() || comment.path;
  const label = `${name}${lineRangeSuffix(comment)}`;
  if (comment.kind === "diff" && comment.discussion)
    return `Discussion · ${label}`;
  if (comment.kind !== "github_thread") return label;

  return `${label} · ${comment.discussionId ? "thread + discussion" : "thread"}`;
}

export function chipQuote(comment: { quote: string }): string {
  return `“${comment.quote.replace(/\s+/g, " ").trim()}”`;
}

/** The chip's tooltip: what it is about, then its comment. */
export function chipTitle(comment: PendingComment): string {
  const body = comment.body.trim();
  const subject =
    comment.kind === "text"
      ? chipQuote(comment)
      : comment.kind === "github_thread" && comment.discussionId
        ? `${codeCommentHeading(comment)} · thread + private discussion`
        : codeCommentHeading(comment);

  return body ? `${subject}: ${body}` : subject;
}

export type ChipKeyAction =
  | "previous"
  | "next"
  | "first"
  | "last"
  | "edit"
  | "remove"
  | "close"
  | "down"
  | "up";

const PLAIN_KEYS: Readonly<Partial<Record<string, ChipKeyAction>>> = {
  ArrowLeft: "previous",
  ArrowRight: "next",
  Enter: "edit",
  e: "edit",
  E: "edit",
};

const ANY_KEYS: Readonly<Partial<Record<string, ChipKeyAction>>> = {
  Home: "first",
  End: "last",
  Backspace: "remove",
  Delete: "remove",
  Escape: "close",
};

const AREA_KEYS: Readonly<Partial<Record<string, ChipKeyAction>>> = {
  ArrowDown: "down",
  ArrowUp: "up",
};

/** What a key does on a pending comment chip, if anything. */
export function chipKeyAction(
  event: KeyboardEvent<HTMLElement>
): ChipKeyAction | null {
  const plain = !event.metaKey && !event.ctrlKey && !event.altKey;
  const area = event.metaKey && event.altKey;

  return (
    ANY_KEYS[event.key] ??
    (plain ? PLAIN_KEYS[event.key] : undefined) ??
    (area ? AREA_KEYS[event.key] : undefined) ??
    null
  );
}

const ROVING_CHIP_SELECTOR = '.chat-comment-chip[tabindex="0"]';

/** Focus the pending comment chip a keyboard user last left in `scope`. */
export function focusPendingComments(scope: ParentNode | null): boolean {
  const chip = scope?.querySelector<HTMLElement>(
    `.chat-comment-chips ${ROVING_CHIP_SELECTOR}`
  );
  if (!chip) return false;

  chip.focus({ preventScroll: true });
  return document.activeElement === chip;
}
