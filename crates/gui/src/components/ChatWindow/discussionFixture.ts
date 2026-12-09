import type { DiffCommentHome } from "./assistantTextComments";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";
import { parsePatch } from "../thread/toolChange/diffLineMapper";
import {
  captureCodeSelection,
  type DiscussionLink,
  type SelectionThread,
} from "./selectionDiscussions";

/** Lines 1–3 of each side are changed rows of `a` and `b`; 4–5 are outside. */
const patch = (path: string) =>
  `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1,3 +1,3 @@\n-o1\n-o2\n-o3\n+n1\n+n2\n+n3\n`;
const FILES = parsePatch(patch("a") + patch("b"));
export const PATHS = ["a", "b"];
export const ROWS = 3;
export const snapshot: WorktreeSnapshot = { wholeBranch: true, files: FILES };
export type Side = "old" | "new";

export type Kind = "worktree" | "tool" | "file";
export const KINDS: Kind[] = ["worktree", "tool", "file"];
export const TOOL_USE = "tu-1";

export function thread(
  id: string,
  kind: Kind,
  links: DiscussionLink[],
  path: string,
  side: Side
): SelectionThread {
  const home: DiffCommentHome =
    kind === "tool"
      ? { kind: "tool_call", toolUseId: TOOL_USE }
      : { kind: "worktree", wholeBranch: true };
  const file = FILES.find((_, index) => PATHS[index] === path);
  const captured =
    file &&
    captureCodeSelection(
      file,
      { start: 1, end: 1, side: side === "old" ? "deletions" : "additions" },
      home
    );
  if (!captured) throw new Error(`No first row in ${path}`);

  const anchor =
    kind === "file"
      ? { ...captured, fullFile: { checkout: "/w", turn: null } }
      : captured;
  return {
    id,
    anchor,
    status: { kind: "inline" },
    git: {
      original: anchor,
      capture: { originalBlobId: "blob", originalCommitId: "commit" },
    },
    outdatedNoted: false,
    sessionId: null,
    links,
  };
}
