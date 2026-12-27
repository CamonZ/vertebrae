import { act } from "@testing-library/react";
import { vi } from "vitest";
import type { BranchReviewDetail, WorktreeChange } from "../bindings";
import { emitLocalServerEvent, localServerRpcResult } from "../localServerClient";
import { testProjectScope } from "./projectScope";
import { required } from "./required";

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

/** A daemon holding one review, whose branch moves as the test says. */
export class Daemon {
  marks = new Set<string>();
  worktree: BranchReviewDetail["worktree"] = { path: "/w/feature", main: false, rebasing: false };
  uncommitted = false;
  failing = new Map<string, string>();
  revisions: Files[] = [];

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
      chunks: [],
      reviewed: [...this.marks],
    };
  }

  answer(op: string, params: Record<string, unknown>): unknown {
    switch (op) {
      case "get_review":
        return this.detail();
      case "get_review_changes": {
        const files = required(this.revisions[Number(String(params.revision_id).slice(4)) - 1]);
        return {
          root: "/repo",
          changes: {
            base_branch: null,
            base_unavailable: null,
            files: Object.entries(files).map(([path, hunks]) => modified(path, hunks)),
            comparison: { base_commit: "a", selected_base_commit: "a", target_commit: "b", working_tree: false, merge_base: false },
            totals: { additions: 0, deletions: 0, binary_files: 0 },
          },
        };
      }
      case "set_chunk_reviewed": {
        const fingerprint = String(params.fingerprint);
        if (params.reviewed) this.marks.add(fingerprint);
        else this.marks.delete(fingerprint);
        return null;
      }
      case "open_review":
        this.worktree = { path: "/w/feature", main: false, rebasing: false };
        return this.detail();
      default:
        return null;
    }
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
