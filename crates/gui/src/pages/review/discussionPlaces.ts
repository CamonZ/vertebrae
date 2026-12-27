import type { ReviewDiscussion, ReviewDiscussionAnchor } from "../../bindings";
import type {
  CodeSelection,
  SelectionThread,
} from "../../components/ChatWindow/selectionDiscussions";
import {
  stepAt,
  type WalkStep,
} from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import {
  worktreeHome,
  type WorktreeSnapshot,
} from "../../components/thread/toolChange/diffComments";
import {
  canonicalPath,
  spanRows,
  type FilePatch,
  type LineSpan,
} from "../../components/thread/toolChange/diffLineMapper";
import type { Revision } from "./revision";

/** A revision's patches, named by it: what a selection was made in. */
export const revisionSnapshot = ({
  id,
  parsed,
}: Pick<Revision, "id" | "parsed">): WorktreeSnapshot => ({
  wholeBranch: true,
  comparisonIdentity: id,
  files: parsed.flatMap(({ reviewFiles }) => reviewFiles),
});

/** The step a selection starts in. */
export function stepOf(
  steps: readonly WalkStep[],
  { path, side, startLine }: Pick<CodeSelection, "path" | "side" | "startLine">
): WalkStep | null {
  return steps.at(stepAt(steps, { path, side, line: startLine })) ?? null;
}

/**
 * What the daemon keeps of the lines asked about; null when no revision was
 * read. A change's reason and findings are filled in by what makes them:
 * there is nothing that does yet.
 */
export function anchorOf(
  selection: CodeSelection,
  steps: readonly WalkStep[]
): ReviewDiscussionAnchor | null {
  const { home, file, side, startLine, endLine, code } = selection;
  const revision = home.kind === "worktree" ? home.comparisonIdentity : null;
  const step = stepOf(steps, selection);
  if (!revision || !step) return null;

  return {
    revision_id: revision,
    path: (side === "old" ? file.oldPath : file.newPath) ?? selection.path,
    side: side === "old" ? "LEFT" : "RIGHT",
    range: { startLine, line: endLine },
    code,
    chunk: step.fingerprint,
    reason: null,
    finding: null,
  };
}

const notInDiff = (path: string): FilePatch => ({
  oldPath: path,
  newPath: path,
  hunks: [],
});

/**
 * A saved discussion as the diff draws it: at its lines while the diff
 * shows them. `detached` is code still there outside the diff, `outdated`
 * code that was changed or removed.
 */
export function threadOf(
  { discussion: { id, anchor, agent, question }, lines }: ReviewDiscussion,
  snapshot: WorktreeSnapshot
): SelectionThread {
  const { path, range } = lines ?? anchor;
  const span: LineSpan = {
    side: anchor.side === "LEFT" ? "old" : "new",
    startLine: range.startLine,
    endLine: range.line,
  };
  const file = snapshot.files.find(
    ({ oldPath, newPath }) => (span.side === "old" ? oldPath : newPath) === path
  );
  const selection: CodeSelection = {
    ...span,
    path: lines && file ? canonicalPath(file) : path,
    code: anchor.code,
    file: file ?? notInDiff(path),
    home: worktreeHome(snapshot),
  };
  const shown = file && spanRows(file, span) !== null;

  return {
    id,
    anchor: selection,
    git: {
      original: selection,
      capture: { originalCommitId: anchor.revision_id, originalBlobId: id },
    },
    status: { kind: !lines ? "outdated" : shown ? "inline" : "detached" },
    outdatedNoted: false,
    sessionId: agent ? id : null,
    links: [],
    question,
  };
}
