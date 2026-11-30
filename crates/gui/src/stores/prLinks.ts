import type {
  GithubPrState,
  GithubPullRequest,
  JsonValue,
  WorktreeGithub,
} from "../bindings";
import { readRecord } from "../hooks/useChatAssociation";

/**
 * A chat's linked PR lives on its association record, saved with the chat
 * and projected to Sacrum (`pr_host`, `pr_owner`, `pr_repo`, `pr_number`).
 * PR sync projects the active checkout's link onto the association and keeps
 * other checkout links locally. A chat synced
 * from another machine has no worktree here; its link is pinned to none and
 * shown read-only (`savedPrOf`).
 */

/** The linked PR as last read from GitHub; Sacrum keeps only its identity. */
export type LinkedPr = {
  host: string;
  owner: string;
  repo: string;
  number: number;
  /** Empty until GitHub is read (a link that came from Sacrum). */
  title: string;
  /** `null` until GitHub is read. */
  state: GithubPrState | null;
  url: string;
};

export type ChatPrLink = {
  worktreePath: string;
  branch: string;
  /** GitHub head identity. Null means an explicit link to a different head. */
  head?: string | null;
  /** `null`: the user unlinked; the branch is never linked automatically again. */
  pr: LinkedPr | null;
  /** When the link was last set; the newest wins across a branch's chats. */
  changedAt: string | null;
};

/** Not linked and not unlinked: the branch may be linked automatically. */
export type BranchLink = ChatPrLink | undefined;

type SessionLike = {
  discussion?: unknown;
  association?: unknown;
};

/** The chat's worktree branch, or null for the creation default and no branch. */
export function chatBranchOf(
  session: SessionLike
): { worktreePath: string; branch: string } | null {
  if (session.discussion) return null;
  const record = readRecord(session.association);
  const branch = prBranchOf(session.association, record.branch);
  if (record.defaultWorktree || !record.worktreePath || !branch) return null;
  return { worktreePath: record.worktreePath, branch };
}

/** The last checkout seen by PR sync. Recording uses the original pinned branch. */
function prBranchOf(
  association: unknown,
  pinned: string | null
): string | null {
  const branch = (association as { prBranch?: unknown } | null)?.prBranch;
  return typeof branch === "string" ? branch : pinned;
}

function isLinkedPr(value: unknown): value is LinkedPr {
  const pr = value as LinkedPr | null;
  return (
    !!pr &&
    typeof pr === "object" &&
    typeof pr.host === "string" &&
    typeof pr.owner === "string" &&
    typeof pr.repo === "string" &&
    Number.isSafeInteger(pr.number) &&
    pr.number > 0 &&
    typeof pr.title === "string" &&
    (pr.state === null || typeof pr.state === "string") &&
    typeof pr.url === "string"
  );
}

/** The `pullRequest` saved on an association, as stored. */
type SavedLink = {
  worktreePath?: unknown;
  branch?: unknown;
  pr?: unknown;
  changedAt?: unknown;
  head?: unknown;
};

function savedLinkOf(association: unknown): SavedLink | null {
  if (!association || typeof association !== "object") return null;
  const link = (association as { pullRequest?: unknown }).pullRequest;
  return link && typeof link === "object" && !Array.isArray(link)
    ? (link as SavedLink)
    : null;
}

/** The chat's link for its current worktree branch, if it has one. */
export function chatPrLinkOf(session: SessionLike): BranchLink {
  const at = chatBranchOf(session);
  const link = readLocalLink(savedLinkOf(session.association));
  return at &&
    link?.worktreePath === at.worktreePath &&
    link.branch === at.branch
    ? link
    : undefined;
}

function linkFields(
  link: Pick<ChatPrLink, "pr" | "changedAt"> & { head?: unknown }
) {
  return {
    pr: link.pr,
    changedAt: link.changedAt,
    ...(link.head === null || typeof link.head === "string"
      ? { head: link.head }
      : {}),
  };
}

/** The head's repository is case-insensitive. Git ref names are case-sensitive. */
export function prHead(
  github: Extract<WorktreeGithub, { status: "github" }>
): string {
  return JSON.stringify([
    remoteKey(github.host, github.headRepo),
    github.headRef,
  ]);
}

type AssociationJson = Partial<{ [key in string]: JsonValue }>;

function readLocalLink(value: unknown): ChatPrLink | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value))
    return undefined;
  const { worktreePath, branch, pr, changedAt, head } = value as SavedLink;
  if (
    typeof worktreePath !== "string" ||
    typeof branch !== "string" ||
    (pr !== null && !isLinkedPr(pr)) ||
    (changedAt !== null && typeof changedAt !== "string")
  )
    return undefined;
  return {
    worktreePath,
    branch,
    ...linkFields({ pr, changedAt, head }),
  };
}

function rememberedLinks(association: AssociationJson): ChatPrLink[] {
  const history = association.prLinkHistory;
  return [association.pullRequest, ...(Array.isArray(history) ? history : [])]
    .map(readLocalLink)
    .filter((link) => link !== undefined);
}

function sameTarget(a: ChatPrLink, b: ChatPrLink): boolean {
  return (
    a.worktreePath === b.worktreePath &&
    (typeof a.head === "string" && typeof b.head === "string"
      ? a.head === b.head
      : a.branch === b.branch)
  );
}

/** Switches the active projection while retaining other branches' links and unlinks. */
export function withPrCheckout(
  association: AssociationJson,
  worktreePath: string,
  branch: string,
  github: WorktreeGithub
): AssociationJson {
  const head = github.status === "github" ? prHead(github) : undefined;
  const links = rememberedLinks(association);
  let link: BranchLink;
  if (github.status === "github") {
    for (const saved of links) {
      if (saved.worktreePath !== worktreePath) continue;
      // Older records lack a head identity. The ref and repository can
      // confirm a rename for PRs whose head and base are in the same repo.
      const legacyAlias =
        saved.head === undefined &&
        saved.branch === github.headRef &&
        (!saved.pr ||
          remoteKey(saved.pr.host, `${saved.pr.owner}/${saved.pr.repo}`) ===
            remoteKey(github.host, github.headRepo));
      const matches =
        typeof saved.head === "string"
          ? saved.head === head
          : saved.branch === branch || legacyAlias;
      if (matches) link = newerLink(link, saved);
    }
  }
  const prBranch = branch === association.branch ? null : branch;
  const next =
    association.prBranch === prBranch ||
    (prBranch === null && association.prBranch === undefined)
      ? association
      : { ...association, prBranch };
  if (link) {
    const active = { ...link, branch, head: link.head === null ? null : head };
    if (
      next === association &&
      sameLink(readLocalLink(association.pullRequest), active)
    )
      return association;
    return {
      ...next,
      pullRequest: active,
      prLinkHistory: links.filter(
        (saved) => !sameTarget(saved, active) && saved !== link
      ),
    };
  }
  if (!association.pullRequest) return next;
  return { ...next, pullRequest: null, prLinkHistory: links };
}

/**
 * The PR saved on the chat for where it is associated, worktree or not: a
 * chat synced from another machine keeps its PR with no worktree here.
 */
export function savedPrOf(session: SessionLike): LinkedPr | null {
  if (session.discussion) return null;
  const record = readRecord(session.association);
  const link = savedLinkOf(session.association);
  if (!link || record.defaultWorktree) return null;
  const same = (saved: unknown, current: string | null) =>
    (saved ?? null) === current;
  return same(link.worktreePath, record.worktreePath) &&
    same(link.branch, prBranchOf(session.association, record.branch)) &&
    isLinkedPr(link.pr)
    ? link.pr
    : null;
}

/** The association with the chat's link saved on it. */
export function withPrLink(
  association: Partial<{ [key in string]: JsonValue }>,
  link: ChatPrLink
): Partial<{ [key in string]: JsonValue }> {
  const history = rememberedLinks(association).filter(
    (saved) => !sameTarget(saved, link)
  );
  return {
    ...association,
    pullRequest: link,
    ...(history.length > 0 || association.prLinkHistory
      ? { prLinkHistory: history }
      : {}),
  };
}

/** Carries local PR state across changes to the chat's pinned association. */
export function keepPrLinks(previous: unknown, next: JsonValue): JsonValue {
  if (
    !previous ||
    typeof previous !== "object" ||
    Array.isArray(previous) ||
    !next ||
    typeof next !== "object" ||
    Array.isArray(next)
  )
    return next;
  const { pullRequest, prBranch, prLinkHistory } = previous as AssociationJson;
  const old = readRecord(previous);
  const result: AssociationJson = {
    ...next,
    ...(pullRequest === undefined ? {} : { pullRequest }),
    ...(prLinkHistory === undefined ? {} : { prLinkHistory }),
  };
  if (
    next.worktreePath === old.worktreePath &&
    next.branch === old.branch &&
    prBranch !== undefined
  )
    result.prBranch = prBranch;
  else delete result.prBranch;
  return result;
}

/** The newer of two links of one branch; an undated link is the oldest. */
export function newerLink(a: BranchLink, b: BranchLink): BranchLink {
  if (!a) return b;
  if (!b) return a;
  return (b.changedAt ?? "") > (a.changedAt ?? "") ? b : a;
}

export function linkedPrFrom(host: string, pr: GithubPullRequest): LinkedPr {
  return {
    host,
    owner: pr.owner,
    repo: pr.repo,
    number: pr.number,
    title: pr.title,
    state: pr.state,
    url: pr.url,
  };
}

/** GitHub host and repository names are case-insensitive. */
export function remoteKey(host: string, repo: string): string {
  return `${host}/${repo}`.toLowerCase();
}

export function isSamePr(
  pr: Pick<LinkedPr, "host" | "owner" | "repo" | "number">,
  host: string,
  repo: string,
  number: number
): boolean {
  return (
    pr.number === number &&
    remoteKey(pr.host, `${pr.owner}/${pr.repo}`) === remoteKey(host, repo)
  );
}

export function samePr(a: LinkedPr | null, b: LinkedPr | null): boolean {
  if (!a || !b) return a === b;
  return (
    a.host === b.host &&
    a.owner === b.owner &&
    a.repo === b.repo &&
    a.number === b.number &&
    a.title === b.title &&
    a.state === b.state &&
    a.url === b.url
  );
}

export function sameLink(a: BranchLink, b: BranchLink): boolean {
  if (!a || !b) return a === b;
  return (
    a.worktreePath === b.worktreePath &&
    a.branch === b.branch &&
    a.head === b.head &&
    a.changedAt === b.changedAt &&
    samePr(a.pr, b.pr)
  );
}

export const isSameLinkedPr = (
  a: LinkedPr | null | undefined,
  b: LinkedPr | null
) => !!a && !!b && isSamePr(a, b.host, `${b.owner}/${b.repo}`, b.number);
