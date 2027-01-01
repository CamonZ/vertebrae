import type {
  ProjectRevisions,
  RevisionRelation,
  TargetObservation,
  TargetUnknown,
} from "../bindings";
import type { ProjectHere } from "./projectLocations";

const UNKNOWN: Record<TargetUnknown, string> = {
  no_checkout: "this machine has no checkout of the project to compare with.",
  no_target:
    "the checkout on this machine does not tell its integration branch.",
  fetch_failed: "this machine could not fetch the integration branch.",
  pending: "the integration branch is still being fetched.",
  daemon_unavailable: "the daemon on this machine did not answer.",
};

const commits = (count: number): string =>
  `${String(count)} ${count === 1 ? "commit" : "commits"}`;

function describeRelation(relation: RevisionRelation, branch: string): string {
  switch (relation.kind) {
    case "equal":
      return `Up to date with ${branch}`;
    case "ahead":
      return `${commits(relation.ahead)} ahead of ${branch}`;
    case "behind":
      return `${commits(relation.behind)} behind ${branch}`;
    case "diverged":
      return `Diverged from ${branch}: ${commits(relation.ahead)} ahead, ${String(relation.behind)} behind`;
    case "not_found":
      return "Freshness unknown: this machine does not have the reported commit.";
    case "unknown":
      return `Freshness unknown: the commit could not be compared with ${branch}.`;
  }
}

/** In one line, how a reported commit stands against the observed target. */
export function describeFreshness(
  target: TargetObservation | null,
  revision: string
): string {
  if (target?.state === "unknown") {
    return `Freshness unknown: ${UNKNOWN[target.reason]}`;
  }
  // The answer on hand may be from before this commit was reported.
  const compared = target?.compared.find((each) => each.revision === revision);
  return target && compared
    ? describeRelation(compared.relation, target.branch)
    : "Comparing with the integration branch…";
}

export function reportedRevisions(projects: ProjectHere[]): ProjectRevisions[] {
  return projects.flatMap(({ id, reported }) =>
    reported ? [{ project_id: id, revisions: [reported.revision] }] : []
  );
}

export const shortRevision = (revision: string): string =>
  revision.slice(0, 10);
