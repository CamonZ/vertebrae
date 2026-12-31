import type { ProjectScope, SavedProject, Task, TaskRun } from "../bindings";
import type { RunLocation } from "../hooks/useRunLocations";
import type { LocalChatSessionSummary } from "./localChatPersistence";
import { compareLocalChatSessionRecency, normalizeProjectPath } from "./localChatPersistence";

export const FALLBACK_CHAT_PROJECT_LABEL = "Unknown project";
export const LOCAL_CHAT_SESSION_ROW_LIMIT = 7;
type TaskNode = Pick<Task, "id" | "key" | "title" | "level" | "parent_id">;

export interface LocalChatSessionGroup {
  id: string;
  label: string;
  projectId: string | null;
  projectPath: string | null;
  isCurrentProject: boolean;
  isFallback: boolean;
  sessions: LocalChatSessionSummary[];
  allSessions?: LocalChatSessionSummary[];
}

export interface LocalChatRunRow {
  scope?: ProjectScope | null;
  id: string;
  taskId: string;
  run: TaskRun;
  /** Where the run executes; null until it is placed. */
  location?: RunLocation | null;
  label: string;
  updatedAt: string;
  completed: boolean;
}

export interface LocalChatTicketGroup {
  id: string;
  ticketId: string | null;
  ticketKey?: string | null | undefined;
  entityLevel?: "epic" | "task";
  label: string;
  sessions: LocalChatSessionSummary[];
  runs?: LocalChatRunRow[];
  children?: LocalChatTicketGroup[];
}

function pathLeaf(path: string | null | undefined): string | null {
  const normalized = normalizeProjectPath(path);
  if (!normalized || !/^(?:[/\\]|[A-Za-z]:[/\\])/.test(normalized)) return null;
  const name = normalized.split(/[\\/]/).filter(Boolean).at(-1);
  return name && !/^[A-Za-z]:$/.test(name) ? name : null;
}

export const localChatSessionProjectDisplayName = (path: string | null | undefined): string =>
  pathLeaf(path) ?? FALLBACK_CHAT_PROJECT_LABEL;

export function localChatWorktreeSlug(worktreePath: string | null | undefined, projectPath: string | null | undefined): string | null {
  const worktree = normalizeProjectPath(worktreePath);
  return worktree && worktree !== normalizeProjectPath(projectPath) ? pathLeaf(worktree) : null;
}

export const normalizeLocalChatSessionQuery = (query: unknown): string =>
  typeof query === "string" ? query.trim().toLowerCase() : "";

export function localChatSessionDisplayTitle(session: Pick<LocalChatSessionSummary, "title" | "label">): string {
  const title = typeof session.title === "string" ? session.title.trim() : "";
  return title || (typeof session.label === "string" ? session.label.trim() : "") || "New Chat";
}

function parentSessionOf(
  row: LocalChatSessionSummary,
  byId: Map<string, LocalChatSessionSummary>,
  byThread: Map<string, LocalChatSessionSummary>
): LocalChatSessionSummary | undefined {
  const parentId: unknown = row.parentChatId;
  return (
    (typeof parentId === "string" && parentId ? byId.get(parentId) : undefined) ??
    (row.providerParentResumeId ? byThread.get(`${row.harness}:${row.providerParentResumeId}`) : undefined)
  );
}

function filterGroupSessions(
  source: LocalChatSessionSummary[],
  query: string,
  excludedThreads?: ReadonlySet<string>,
  nestedIds?: ReadonlySet<string>
): LocalChatSessionSummary[] {
  const byId = new Map(source.map((s) => [s.id, s]));
  const byThread = new Map<string, LocalChatSessionSummary>();
  for (const s of source) if (s.providerResumeId) byThread.set(`${s.harness}:${s.providerResumeId}`, s);
  const matches = new Set<string>();
  for (const session of source) {
    if (!localChatSessionDisplayTitle(session).toLowerCase().includes(query)) continue;
    for (let row: LocalChatSessionSummary | undefined = session; row && !matches.has(row.id); row = parentSessionOf(row, byId, byThread))
      matches.add(row.id);
  }
  return source.filter((s) => matches.has(s.id) && !nestedIds?.has(s.id) && (!s.providerResumeId || !excludedThreads?.has(s.providerResumeId)));
}

export function filterLocalChatSessionGroups(
  groups: LocalChatSessionGroup[],
  query: unknown,
  excludedProviderThreadIds?: ReadonlySet<string>,
  nestedSessionIds?: ReadonlySet<string>
): LocalChatSessionGroup[] {
  const normalized = normalizeLocalChatSessionQuery(query);
  if (!normalized && !excludedProviderThreadIds && !nestedSessionIds) return groups;
  return groups
    .map((group) => {
      const sessions = filterGroupSessions(group.allSessions ?? group.sessions, normalized, excludedProviderThreadIds, nestedSessionIds);
      return { ...group, sessions, ...(group.allSessions ? { allSessions: sessions } : {}) };
    })
    .filter((group) => group.sessions.length > 0);
}

export function projectLocalChatSessionGroups(groups: LocalChatSessionGroup[]): LocalChatSessionGroup[] {
  return groups
    .map((group) => {
      const allSessions = [...(group.allSessions ?? group.sessions)];
      return { ...group, sessions: allSessions.slice(0, LOCAL_CHAT_SESSION_ROW_LIMIT), allSessions };
    })
    .filter((group) => group.sessions.length > 0);
}

export function savedProjectDisplayName(project: SavedProject): string {
  const slug = project.slug.trim();
  if (slug) return slug;
  const label = localChatSessionProjectDisplayName(project.path);
  return label === FALLBACK_CHAT_PROJECT_LABEL ? "Project" : label;
}

function resolveProjectGroup(
  projectPath: string | null | undefined,
  byPath: Map<string, SavedProject>,
  currentPath: string | null
): Omit<LocalChatSessionGroup, "sessions" | "allSessions"> {
  const normalized = normalizeProjectPath(projectPath);
  const project = normalized ? byPath.get(normalized) : undefined;
  if (!project || !normalized) {
    return { id: "fallback", label: FALLBACK_CHAT_PROJECT_LABEL, projectId: null, projectPath: null, isCurrentProject: false, isFallback: true };
  }
  return {
    id: `project:${project.slug.trim() || normalized}`,
    label: savedProjectDisplayName(project),
    projectId: project.project_id,
    projectPath: normalized,
    isCurrentProject: normalized === currentPath,
    isFallback: false,
  };
}

function compareProjectGroups(a: LocalChatSessionGroup, b: LocalChatSessionGroup): number {
  if (a.isCurrentProject !== b.isCurrentProject) return a.isCurrentProject ? -1 : 1;
  if (a.isFallback !== b.isFallback) return a.isFallback ? 1 : -1;
  const [aNewest, bNewest] = [a.sessions.at(0), b.sessions.at(0)];
  if (!aNewest || !bNewest) return b.sessions.length - a.sessions.length;
  return compareLocalChatSessionRecency(aNewest, bNewest) || a.label.localeCompare(b.label);
}

export function groupLocalChatSessionsByProject(
  sessions: LocalChatSessionSummary[],
  projects: SavedProject[],
  currentProjectPath: string | null,
  includeEmptyProjects = false
): LocalChatSessionGroup[] {
  const byPath = new Map<string, SavedProject>();
  for (const p of projects) {
    const normalized = normalizeProjectPath(p.path);
    if (normalized) byPath.set(normalized, p);
  }
  const current = normalizeProjectPath(currentProjectPath);
  const groups = new Map<string, LocalChatSessionGroup>();
  const ensure = (path: string | null | undefined) => {
    const base = resolveProjectGroup(path, byPath, current);
    const existing = groups.get(base.id) ?? { ...base, sessions: [] };
    groups.set(base.id, existing);
    return existing;
  };
  if (includeEmptyProjects) for (const p of projects) ensure(p.path);
  for (const session of sessions) ensure(session.projectPath).sessions.push(session);
  return [...groups.values()]
    .map((g) => ({ ...g, sessions: [...g.sessions].sort(compareLocalChatSessionRecency) }))
    .filter((g) => includeEmptyProjects || g.sessions.length > 0)
    .sort(compareProjectGroups);
}

function associationRecord(session: LocalChatSessionSummary): Record<string, unknown> | null {
  const assoc: unknown = session.association;
  return assoc && typeof assoc === "object" && !Array.isArray(assoc) ? (assoc as Record<string, unknown>) : null;
}

export function localChatSessionTaskId(session: LocalChatSessionSummary): string | null {
  const ticketId = associationRecord(session)?.ticketId;
  return typeof ticketId === "string" && ticketId.trim() ? ticketId : null;
}

const timestampMs = (value: string | null | undefined): number => {
  const parsed = Date.parse(value ?? "");
  return Number.isNaN(parsed) ? 0 : parsed;
};

const newestGroupActivity = (group: LocalChatTicketGroup): number =>
  Math.max(0, ...group.sessions.map((s) => timestampMs(s.updatedAt)), ...(group.runs ?? []).map((r) => timestampMs(r.updatedAt)));

export function localChatGroupRows(
  group: Pick<LocalChatTicketGroup, "sessions" | "runs">
): ({ kind: "session"; session: LocalChatSessionSummary } | { kind: "run"; run: LocalChatRunRow })[] {
  return [
    ...group.sessions.map((session) => ({ kind: "session" as const, session, at: timestampMs(session.updatedAt) })),
    ...(group.runs ?? []).map((run) => ({ kind: "run" as const, run, at: timestampMs(run.updatedAt) })),
  ]
    .sort((a, b) => b.at - a.at)
    .map((r) => (r.kind === "session" ? { kind: r.kind, session: r.session } : { kind: r.kind, run: r.run }));
}

function makeTicketGroup(session: LocalChatSessionSummary): { id: string; title: string; group: LocalChatTicketGroup } {
  const record = associationRecord(session);
  const ticketId = localChatSessionTaskId(session);
  const id = ticketId ? `ticket:${ticketId}` : "ungrouped";
  const title = typeof record?.ticketTitle === "string" ? record.ticketTitle.trim() : "";
  const level = record?.entityLevel;
  const entityLevel: Pick<LocalChatTicketGroup, "entityLevel"> =
    level === "epic" || level === "task" ? { entityLevel: level } : {};
  return { id, title, group: { id, label: ticketId ? title || ticketId : "Other chats", ticketId, ...entityLevel, sessions: [] } };
}

export function groupLocalChatSessionsByTicket(sessions: LocalChatSessionSummary[]): LocalChatTicketGroup[] {
  const groups = new Map<string, LocalChatTicketGroup>();
  for (const session of sessions) {
    const { id, title, group: fallback } = makeTicketGroup(session);
    const group = groups.get(id) ?? fallback;
    if (group.ticketId && title && group.label === group.ticketId) group.label = title;
    group.sessions.push(session);
    groups.set(id, group);
  }
  const ungrouped = groups.get("ungrouped");
  groups.delete("ungrouped");
  return [...groups.values(), ...(ungrouped ? [ungrouped] : [])];
}

function createsCycle(id: string, parentId: string, parentById: Map<string, string>): boolean {
  let ancestor: string | undefined = parentId;
  const seen = new Set([id]);
  while (ancestor && !seen.has(ancestor)) {
    seen.add(ancestor);
    ancestor = parentById.get(ancestor);
  }
  return Boolean(ancestor);
}

function applyTaskMeta(node: LocalChatTicketGroup | undefined, meta: TaskNode | undefined): void {
  if (!node || !meta) return;
  node.label = meta.title.trim() || node.label;
  node.ticketKey = meta.key ?? null;
  if (meta.level === "epic" || meta.level === "task") node.entityLevel = meta.level;
  else delete node.entityLevel;
}

function linkAncestors(
  startId: string | null,
  tasks: ReadonlyMap<string, TaskNode>,
  groups: Map<string, LocalChatTicketGroup>,
  parentById: Map<string, string>
): void {
  const visited = new Set<string>();
  for (let id = startId; id; ) {
    visited.add(id);
    const meta = tasks.get(id);
    applyTaskMeta(groups.get(`ticket:${id}`), meta);
    const parentId = meta?.parent_id;
    if (!parentId || visited.has(parentId) || createsCycle(id, parentId, parentById)) break;
    const parentKey = `ticket:${parentId}`;
    if (!groups.has(parentKey))
      groups.set(parentKey, { id: parentKey, ticketId: parentId, label: parentId, sessions: [], children: [] });
    parentById.set(id, parentId);
    id = parentId;
  }
}

function mergeDirectWithRuns(sessions: LocalChatSessionSummary[], runs: readonly LocalChatRunRow[]): LocalChatTicketGroup[] {
  const direct = groupLocalChatSessionsByTicket(sessions).map((g) => ({ ...g }));
  const ungroupedIdx = direct.findIndex((g) => !g.ticketId);
  const ungrouped = ungroupedIdx >= 0 ? direct.splice(ungroupedIdx, 1) : [];
  for (const run of runs) {
    const id = `ticket:${run.taskId}`;
    let group = direct.find((c) => c.id === id);
    if (!group) direct.push((group = { id, ticketId: run.taskId, label: run.taskId, sessions: [] }));
    group.runs = [...(group.runs ?? []), run];
  }
  if (runs.length) direct.sort((a, b) => newestGroupActivity(b) - newestGroupActivity(a));
  return [...direct, ...ungrouped];
}

function sortHierarchyByActivity(groups: Map<string, LocalChatTicketGroup>, roots: LocalChatTicketGroup[]): void {
  const cache = new Map<LocalChatTicketGroup, number>();
  const activity = (group: LocalChatTicketGroup): number => {
    const known = cache.get(group);
    if (known !== undefined) return known;
    const value = Math.max(newestGroupActivity(group), ...(group.children ?? []).map(activity));
    cache.set(group, value);
    return value;
  };
  const byActivity = (a: LocalChatTicketGroup, b: LocalChatTicketGroup) => activity(b) - activity(a);
  for (const group of groups.values()) group.children?.sort(byActivity);
  roots.sort(byActivity);
}

function collectRoots(groups: Map<string, LocalChatTicketGroup>, parentById: Map<string, string>): LocalChatTicketGroup[] {
  const roots: LocalChatTicketGroup[] = [];
  for (const group of groups.values()) {
    const parentId = group.ticketId ? parentById.get(group.ticketId) : undefined;
    const parent = parentId ? groups.get(`ticket:${parentId}`) : undefined;
    if (parent?.children) parent.children.push(group);
    else if (group.ticketId) roots.push(group);
  }
  return roots;
}

export function groupLocalChatSessionsByHierarchy(
  sessions: LocalChatSessionSummary[],
  tasks: ReadonlyMap<string, TaskNode>,
  runs: readonly LocalChatRunRow[] = []
): LocalChatTicketGroup[] {
  const direct = mergeDirectWithRuns(sessions, runs);
  const groups = new Map(direct.map((g) => [g.id, { ...g, children: [] as LocalChatTicketGroup[] }]));
  const parentById = new Map<string, string>();
  for (const group of direct) linkAncestors(group.ticketId, tasks, groups, parentById);
  const roots = collectRoots(groups, parentById);
  if (runs.length) sortHierarchyByActivity(groups, roots);
  const other = groups.get("ungrouped");
  return other ? [...roots, other] : roots;
}

export const flattenLocalChatTicketGroups = (groups: LocalChatTicketGroup[]): LocalChatTicketGroup[] =>
  groups.flatMap((group) => [group, ...flattenLocalChatTicketGroups(group.children ?? [])]);
