import { act } from "@testing-library/react";
import { vi } from "vitest";
import type {
  BranchReviewDetail,
  EditUndo,
  ReviewDiscussion,
  ReviewDiscussionAnchor,
  ReviewEdit,
  ReviewTicket,
  ReviewIntent,
  ReviewMerge,
  ChangeChunk,
  LocalChatHarnessCatalog,
  Outline,
  PlacedFinding,
  Placement,
  StoryState,
  WorktreeChange,
} from "../bindings";
import { emitLocalServerEvent, localServerRpcResult } from "../localServerClient";
import { isOpen } from "../pages/review/findings";
import { changed } from "./fakeFindings";
import { BRANCHES, Outside } from "./fakeOutside";
import { testProjectScope } from "./projectScope";
import { required } from "./required";
import { fnv1a64 } from "../utils/fnv1a64";

/** Each file's hunks, by their text. */
export type Files = Record<string, string[]>;

const modified = (path: string, hunks: string[]): WorktreeChange => ({
  path,
  old_path: null,
  status: "modified",
  marker: null,
  totals: { additions: hunks.length, deletions: hunks.length, binary_files: 0 },
  patch: `${[
    `diff --git a/${path} b/${path}`,
    `--- a/${path}`,
    `+++ b/${path}`,
    ...hunks.flatMap((text, i) => [
      `@@ -${String(i * 20 + 1)},1 +${String(i * 20 + 1)},1 @@`,
      "-old",
      `+${text}`,
    ]),
  ].join("\n")}\n`,
});

const binary = (path: string): WorktreeChange => ({
  path,
  old_path: null,
  status: "modified",
  marker: "binary",
  totals: { additions: 0, deletions: 0, binary_files: 1 },
  patch: "",
  content: "old..new",
});
const chunksOf = (files: Files): ChangeChunk[] =>
  Object.entries(files).flatMap(([path, hunks]) =>
    hunks.map((text) => ({ path, fingerprint: fnv1a64([path, "-old", `+${text}`].join("\n")), scope: "", lines: null })));

/** One provider with one model, which writes the stories. */
export const CATALOG: LocalChatHarnessCatalog = {
  default_harness: "claude",
  default_provider: "anthropic",
  providers: [{ id: "anthropic", label: "Anthropic", harness: "claude", custom: false, available: true, unavailable_reason: null, default_model_id: "sonnet", models: [{ id: "sonnet", label: "Sonnet", description: null }] }],
  harnesses: [{ harness: "claude", label: "Claude", available: true, unavailable_reason: null, default_model_id: "sonnet", reasoning_efforts: [], permission_modes: [], models: [{ id: "sonnet", label: "Sonnet", description: null }] }],
} as unknown as LocalChatHarnessCatalog;
export const STORY_MODEL = { harness: "claude", providerId: "anthropic", modelId: "sonnet", reasoningEffort: null };
export const NO_STORY: StoryState = { status: { kind: "none" }, title: null, stale: null };

export { check, comment, PR_HEAD, pullRequest } from "./fakeOutside";

/** A daemon holding one review, whose branch moves as the test says. */
export class Daemon {
  marks = new Set<string>();
  worktree: BranchReviewDetail["worktree"] = { path: "/w/feature", main: false, rebasing: false };
  uncommitted = false;
  merged: ReviewMerge | null = null;
  /** Paths whose contents are binary: listed without a patch. */
  binary = new Set<string>();
  failing = new Map<string, string>();
  revisions: Files[] = [];
  outside = new Outside();
  discussions: ReviewDiscussion[] = [];
  story: StoryState = NO_STORY;
  told: BranchReviewDetail["told"] = null;
  findings: PlacedFinding[] = [];
  ticket: ReviewTicket | null = null;
  intent: ReviewIntent = { kind: "commits" };
  commits: Outline["commits"] = [];

  constructor(files: Files) {
    this.revisions.push(files);
  }

  detail(): BranchReviewDetail {
    const number = this.revisions.length;
    const files = required(this.revisions.at(-1));
    return {
      review: {
        id: "r1",
        project_id: testProjectScope.project_id,
        branch: "feature/x",
        base: "refs/remotes/origin/main",
        ticket_id: null,
        pr: null,
        reviewed_count: this.marks.size,
        open_finding_count: this.findings.filter(isOpen).length,
        merged: this.merged,
        created_at: "",
        updated_at: "",
        revision: {
          id: `rev-${String(number)}`,
          review_id: "r1",
          number,
          capture: { merge_base: "aaaaaaaaaaaa", head: "bbbbbbbbbbbb", snapshot: this.uncommitted ? "cccc" : null, omitted: [] },
          chunk_count: Object.values(files).flat().length,
          created_at: "",
        },
      },
      worktree: this.worktree,
      story: this.story,
      told: this.told,
      chunks: chunksOf(files),
      reviewed: [...this.marks],
      discussions: this.discussions,
      findings: this.findings,
    };
  }

  answer(op: string, params: Record<string, unknown>): unknown {
    switch (op) {
      case "list_reviews":
        return [this.detail()];
      case "get_review_tickets":
        return (params.review_ids as string[]).map(() => this.ticket);
      case "list_review_branches":
        return BRANCHES;
      case "measure_review_branch":
        return { files: 1, chunks: 1, uncommitted: 0 };
      case "get_review":
        return this.detail();
      case "get_review_intent":
        return this.intent;
      case "get_review_changes":
        return this.changes(params);
      case "set_chunk_reviewed":
        return this.mark(String(params.fingerprint), Boolean(params.reviewed));
      case "open_review":
        this.worktree = { path: "/w/feature", main: false, rebasing: false };
        return this.detail();
      default:
        return this.answerDiscussion(op, params);
    }
  }

  private mark(fingerprint: string, reviewed: boolean) {
    if (reviewed) this.marks.add(fingerprint);
    else this.marks.delete(fingerprint);
    return null;
  }

  private answerDiscussion(op: string, params: Record<string, unknown>): unknown {
    switch (op) {
      case "start_review_discussion":
        return this.start(params.anchor as ReviewDiscussionAnchor, String(params.question));
      case "fix_review_finding":
        return this.fix(String(params.finding_id));
      case "get_review_edit_changes":
        return { ...required(this.changes({ revision_id: "rev-1" })).changes, files: [modified("a.rs", ["edited"])] };
      case "undo_review_edit":
        return this.undo(String(params.edit_id));
      case "delete_review_discussion":
        this.discussions = this.discussions.filter(({ discussion }) => discussion.id !== params.discussion_id);
        return undefined;
      case "dismiss_review_finding":
      case "reopen_review_finding":
        this.findings = this.findings.map((placed) => changed(placed, params));
        return undefined;
      default:
        return this.storyAnswer(op, params);
    }
  }

  private storyAnswer(op: string, params: Record<string, unknown>): unknown {
    switch (op) {
      case "get_supported_local_chat_harnesses":
        return CATALOG;
      case "update_branch_story":
        this.story = { ...this.story, status: { kind: "writing", mode: params.mode as "fit" | "rewrite" } };
        return null;
      case "stop_branch_story":
        this.story = { ...this.story, status: { kind: this.told ? "ready" : "none" } };
        return null;
      default:
        return this.outside.reply(op, params);
    }
  }

  /** What undoing an edit answers instead of doing it. */
  undoRefused: string | null = null;

  /** An edit asked for in a discussion, as far as `edit` says it is. */
  edit(discussionId: string, edit: Partial<ReviewEdit>) {
    const made: ReviewEdit = { id: "edit-1", request: "", status: { kind: "done" }, files: [], undone: false, uncommitted: false, created_at: "", ...edit };
    this.discussions = this.discussions.map((each) =>
      each.discussion.id === discussionId ? { ...each, edits: [...each.edits.filter(({ id }) => id !== made.id), made] } : each);
    this.push("updated");
  }

  private undo(editId: string): EditUndo {
    if (this.undoRefused) return { kind: "refused", reason: this.undoRefused };
    this.discussions = this.discussions.map((each) => ({ ...each, edits: each.edits.map((edit) => (edit.id === editId ? { ...edit, undone: true } : edit)) }));
    return { kind: "undone" };
  }

  private fix(findingId: string): ReviewDiscussion {
    const { finding } = required(this.findings.find((placed) => placed.finding.id === findingId));
    const at = required(finding.anchor);
    const anchor: ReviewDiscussionAnchor = {
      revision_id: "rev-1", path: at.path, side: "RIGHT", range: { startLine: at.line, line: at.line }, code: at.code, chunk: "0123456789abcdef", reason: null, finding: finding.reported.problem,
    };
    return this.start(anchor, `Fix this: ${finding.reported.title}`, findingId);
  }

  start(anchor: ReviewDiscussionAnchor, question: string, findingId: string | null = null): ReviewDiscussion {
    const { path, range } = anchor;
    const started: ReviewDiscussion = {
      discussion: {
        id: `review-discussion-${String(this.discussions.length + 1)}`,
        review_id: "r1",
        anchor,
        question,
        finding_id: findingId,
        agent: null,
        created_at: "",
      },
      lines: { path, range },
      edits: [],
    };
    this.discussions = [...this.discussions, started];
    return started;
  }

  private outline(files: Files): Outline {
    const chunks = Object.values(files).flat().length;
    return {
      commits: this.commits,
      commits_left_out: 0,
      size: { files: Object.keys(files).length, chunks, additions: chunks, deletions: chunks },
      areas: Object.entries(files).map(([path, { length }]) => ({
        path: `src/${path.replace(/\W/g, "")}`,
        size: { files: 1, chunks: length, additions: length, deletions: length },
      })),
    };
  }

  private changes(params: Record<string, unknown>) {
    const files = required(this.revisions[Number(String(params.revision_id).slice(4)) - 1]);
    return {
      root: "/repo",
      changes: {
        base_branch: null,
        base_unavailable: null,
        files: Object.entries(files).map(([path, hunks]) => (this.binary.has(path) ? binary(path) : modified(path, hunks))),
        comparison: { base_commit: "a", selected_base_commit: "a", target_commit: "b", working_tree: false, merge_base: false },
        totals: { additions: 0, deletions: 0, binary_files: 0 },
      },
      outline: this.outline(files),
    };
  }

  /** The story is there, or placed anew: `chapters` name their chunks by position. */
  tell(chapters: Record<string, number[]>, rest: Partial<Placement> & Partial<StoryState> & { unverified?: string[] } = {}) {
    const { left_out = [], new: added = [], gone = 0, diagrams = [], unverified = [], stale = null, status = { kind: "ready" } } = rest;
    const placed = Object.entries(chapters).map(([title, at]) => ({
      title,
      summary: "",
      chunks: at.map((chunk) => ({ chunk, why: `why ${String(chunk)}`, changed: false })),
    }));
    this.story = { status, title: "Spin the widgets", stale };
    this.told = { explanation: "Widgets spin.", unverified, model: "sonnet", written_at: "", placement: { chapters: placed, left_out, new: added, gone, diagrams } };
  }

  move(files: Files) {
    this.revisions.push(files);
    this.push("updated");
  }

  push(change: string) {
    act(() => {
      emitLocalServerEvent("branch-review-changed", { projectId: testProjectScope.project_id, reviewId: "r1", change });
    });
  }

  calls = (op: string) => vi.mocked(localServerRpcResult).mock.calls.filter(([name]) => name === op);
}
