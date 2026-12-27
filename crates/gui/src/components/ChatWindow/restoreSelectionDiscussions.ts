import { phaseOf } from "../../chat/sessionPhase";
import { commands, type LocalChatDiscussionBinding, type ReviewThread } from "../../bindings";
import { errorMessage } from "../../query/commandResult";
import type { ChatSession } from "../../stores/chatStore";
import { canonicalPath, spanRows } from "../thread/toolChange/diffLineMapper";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";
import {
  wireLink,
  type DiscussionLink,
  type FullFileSource,
  type SelectionThread,
} from "./selectionDiscussions";
import { unwrapAnchor } from "./reviewAnchors";
import { entityFromOrigin } from "./codeEntity";

/** A saved discussion's links, as the catalog has them. */
export function savedLinks(
  payload: Pick<ReviewThread["payload"], "links">
): DiscussionLink[] {
  return (payload.links ?? []).map(wireLink);
}

interface SavedDiscussion {
  thread: ReviewThread;
  home: { kind: "worktree" } | { kind: "tool_call"; toolUseId: string };
  fullFile?: FullFileSource;
  sessionId: string | null;
  code: string | null;
  readError?: Error;
}

export interface DiscussionBindingScope {
  projectPath?: string | null;
  parentChatId: string;
  worktreePath: string;
}

export function matchesDiscussion(
  session: ChatSession,
  scope: DiscussionBindingScope,
  threadId?: string
): session is ChatSession & {
  discussion: LocalChatDiscussionBinding;
} {
  const { discussion } = session;
  return (
    !!discussion &&
    (scope.projectPath === undefined ||
      session.projectPath === scope.projectPath) &&
    discussion.parentChatId === scope.parentChatId &&
    discussion.worktreePath === scope.worktreePath &&
    (threadId === undefined || discussion.reviewThreadId === threadId)
  );
}

export function findDiscussionSession(
  sessions: Iterable<ChatSession>,
  scope: DiscussionBindingScope,
  threadId: string
) {
  return [...sessions].find(
    (session) =>
      matchesDiscussion(session, scope, threadId) &&
      (phaseOf(session).backend || session.providerResumeId)
  );
}

/** Where a saved discussion's captured lines are read from: its anchor. */
export function snippetKey({ threadId, payload }: ReviewThread) {
  const { originalBlobId, originalStartLine, originalLine } = payload;
  return [threadId, originalBlobId, originalStartLine, originalLine].join(":");
}

export function sameCapture(a: ReviewThread, b: ReviewThread) {
  return snippetKey(a) === snippetKey(b);
}

export async function readSavedDiscussion(
  thread: ReviewThread,
  scope: DiscussionBindingScope,
  sessions: readonly ChatSession[],
  snippets: Map<string, Promise<string>>
): Promise<SavedDiscussion | null> {
  const { threadId, payload } = thread;
  if (payload.parentChatId !== scope.parentChatId) return null;
  let fullFile: FullFileSource | undefined;
  const prefix = "full-file:";
  if (
    payload.homeKind === "worktree" &&
    payload.originRef?.startsWith(prefix)
  ) {
    if (!thread.checkoutPath) return null;
    const identity: unknown = JSON.parse(
      payload.originRef.slice(prefix.length)
    );
    if (identity === null) {
      fullFile = { checkout: thread.checkoutPath, turn: null };
    } else if (
      Array.isArray(identity) &&
      identity.length === 2 &&
      identity[0] === scope.parentChatId &&
      typeof identity[1] === "string"
    ) {
      fullFile = {
        checkout: thread.checkoutPath,
        turn: { sessionId: scope.parentChatId, turnId: identity[1] },
      };
    } else {
      return null;
    }
    scope = { ...scope, worktreePath: fullFile.checkout };
  }
  if (
    thread.checkoutPath === null
      ? !sessions.some((session) => matchesDiscussion(session, scope, threadId))
      : thread.checkoutPath !== scope.worktreePath
  )
    return null;

  let home: SavedDiscussion["home"] = { kind: "worktree" };
  if (payload.homeKind === "tool_call") {
    if (!payload.toolUseId)
      throw new Error(`Review thread ${threadId} has no tool call ID.`);
    home = { kind: "tool_call", toolUseId: payload.toolUseId };
  }
  const sessionId =
    findDiscussionSession(sessions, scope, threadId)?.id ?? null;
  const key = snippetKey(thread);
  let read = snippets.get(key);
  if (!read) {
    read = unwrapAnchor(
      commands.readReviewAnchor(scope.worktreePath, threadId, {
        startLine: payload.originalStartLine,
        line: payload.originalLine,
      })
    ).then((code) => code.replace(/\n$/, ""));
    snippets.set(key, read);
  }
  try {
    return { thread, home, fullFile, sessionId, code: await read };
  } catch (error) {
    if (snippets.get(key) === read) snippets.delete(key);
    return {
      thread,
      home,
      fullFile,
      sessionId,
      code: null,
      readError: new Error(
        `Could not read the original selection for ${payload.path}. ${errorMessage(error)}`
      ),
    };
  }
}

export function placeWorktreeDiscussions(
  records: readonly SavedDiscussion[],
  snapshot: WorktreeSnapshot | null
): SelectionThread[] {
  return records.map(
    ({
      thread: { threadId, payload },
      home: savedHome,
      fullFile,
      sessionId,
      code,
      readError,
    }) => {
      const side = payload.side === "LEFT" ? "old" : "new";
      const entity = entityFromOrigin(payload.originRef);
      const home =
        savedHome.kind === "worktree"
          ? { ...savedHome, wholeBranch: snapshot?.wholeBranch ?? false }
          : savedHome;
      const worktreeFile =
        !fullFile && home.kind === "worktree"
          ? snapshot?.files.find(
              (file) =>
                (side === "old" ? file.oldPath : file.newPath) === payload.path
            )
          : undefined;
      const file = worktreeFile ?? {
        oldPath: side === "old" ? payload.path : null,
        newPath: side === "new" ? payload.path : null,
        hunks: [],
      };
      const original = {
        path: canonicalPath(file),
        side,
        startLine: payload.originalStartLine,
        endLine: payload.originalLine,
        file,
        code: code ?? "",
        home,
        ...(fullFile ? { fullFile } : {}),
      } as const;
      const outdated = payload.status === "outdated";
      const anchor = {
        ...original,
        startLine: payload.startLine ?? original.startLine,
        endLine: payload.line ?? original.endLine,
      };
      return {
        id: threadId,
        anchor,
        git: {
          original,
          capture: {
            originalBlobId: payload.originalBlobId,
            originalCommitId: payload.originalCommitId,
          },
        },
        status: readError
          ? { kind: "unreadable", message: readError.message }
          : {
              kind: outdated
                ? "outdated"
                : !fullFile &&
                    home.kind === "worktree" &&
                    (!worktreeFile || !spanRows(worktreeFile, anchor))
                  ? "detached"
                  : "inline",
            },
        outdatedNoted: payload.outdatedNoted,
        sessionId,
        links: savedLinks(payload),
        ...(entity && { entity }),
      };
    }
  );
}
