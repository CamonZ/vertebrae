import type { BranchStanding, BranchSync, UpdateRefusal } from "../../bindings";
import { plural } from "./reviewRows";

const ahead = (count: number) => `${String(count)} ahead`;
const behind = (count: number) => `${String(count)} behind`;

/** Commits are published that the branch does not have. */
export const isBehind = (sync: BranchSync) =>
  sync.state === "behind" || sync.state === "diverged";

/** Where a branch stands, short enough for a row. */
export function syncLabel(sync: BranchSync): string {
  switch (sync.state) {
    case "no_branch":
      return "No local branch";
    case "not_pushed":
      return "Not pushed";
    case "not_fetched":
      return "Not fetched";
    case "in_sync":
      return "In sync";
    case "ahead":
      return ahead(sync.ahead);
    case "behind":
      return behind(sync.behind);
    case "diverged":
      return `${ahead(sync.ahead)}, ${behind(sync.behind)}`;
    default: {
      const unreachable: never = sync;
      return unreachable;
    }
  }
}

/** Where a branch stands, in a sentence. */
export function syncSentence({ sync, remote }: BranchStanding): string {
  const from = remote ?? "GitHub";
  switch (sync.state) {
    case "no_branch":
      return "The branch is no longer in this repository";
    case "not_pushed":
      return remote ? "Not pushed" : "Not pushed: this repository has no remote";
    case "not_fetched":
      return `The commits on ${from} are not fetched yet`;
    case "in_sync":
      return `In sync with ${from}`;
    case "ahead":
      return `${plural(sync.ahead, "commit")} ahead of ${from}`;
    case "behind":
      return `${plural(sync.behind, "commit")} behind ${from}`;
    case "diverged":
      return `Diverged from ${from}: ${ahead(sync.ahead)}, ${behind(sync.behind)}`;
    default: {
      const unreachable: never = sync;
      return unreachable;
    }
  }
}

/** Files named before the rest are only counted. */
const NAMED = 2;

/** Why the branch was not updated; null when its own state says it. */
export function refusalSentence(reason: UpdateRefusal): string | null {
  switch (reason.kind) {
    case "uncommitted_work": {
      const named = reason.paths.slice(0, NAMED);
      const more = reason.total - named.length;
      const files = [...named, ...(more > 0 ? [`${String(more)} more`] : [])];
      const which = files.length > 0 ? ` (${files.join(", ")})` : "";
      return `Not updated: uncommitted changes touch the same files${which}. Commit or undo them first.`;
    }
    case "rebasing":
      return "Not updated: the branch is being rebased.";
    case "git":
      return `Not updated: ${reason.message}`;
    case "not_behind":
      return null;
    default: {
      const unreachable: never = reason;
      return unreachable;
    }
  }
}
