import type { SavedProject } from "../../bindings";
import { normalizeProjectPath } from "../../utils/localChatPersistence";
import { ALL_PROJECTS_LABEL } from "../../stores/conversationScope";
import { textMatchesQuery } from "../CommandPalette/paletteModel";

export type SwitcherProject = Pick<SavedProject, "slug" | "path">;

export type PickerEntry =
  | { kind: "all" }
  | { kind: "project"; project: SavedProject };

export type ProjectUses = ReadonlyMap<string, number>;

export const PROJECT_SWITCHER_SHORTCUT = {
  label: "⌘O",
  aria: "Meta+O",
} as const;

const LOCATION_MAX_LENGTH = 34;

export function isProjectSwitcherShortcut(
  event: Pick<
    KeyboardEvent,
    "key" | "metaKey" | "ctrlKey" | "shiftKey" | "altKey"
  >
): boolean {
  return (
    (event.metaKey || event.ctrlKey) &&
    !event.shiftKey &&
    !event.altKey &&
    event.key.toLowerCase() === "o"
  );
}

function byName(a: SwitcherProject, b: SwitcherProject): number {
  return a.slug.localeCompare(b.slug) || a.path.localeCompare(b.path);
}

export function orderProjects<P extends SwitcherProject>(
  projects: readonly P[],
  uses: ProjectUses
): P[] {
  const used = projects
    .filter((project) => uses.has(project.slug))
    .sort(
      (a, b) =>
        (uses.get(b.slug) ?? 0) - (uses.get(a.slug) ?? 0) || byName(a, b)
    );

  const unused = projects
    .filter((project) => !uses.has(project.slug))
    .sort(byName);

  return [...used, ...unused];
}

export function isCurrentProject(
  project: SwitcherProject,
  currentPath: string | null
): boolean {
  const current = normalizeProjectPath(currentPath);
  return current !== null && normalizeProjectPath(project.path) === current;
}

export function pickerEntries(
  projects: readonly SavedProject[],
  query: string,
  offersAllProjects: boolean
): PickerEntry[] {
  const entries = projects.map(
    (project): PickerEntry => ({ kind: "project", project })
  );
  const showsAll =
    offersAllProjects && textMatchesQuery(ALL_PROJECTS_LABEL, query);

  return showsAll ? [{ kind: "all" }, ...entries] : entries;
}

export function isCurrentEntry(
  entry: PickerEntry,
  currentPath: string | null,
  allProjects: boolean
): boolean {
  if (entry.kind === "all") return allProjects;
  return !allProjects && isCurrentProject(entry.project, currentPath);
}

export function defaultSwitchIndex(
  entries: readonly PickerEntry[],
  query: string,
  isCurrent: (entry: PickerEntry) => boolean
): number {
  const searching = query.trim() !== "";
  const target = entries.findIndex(
    (entry) => !isCurrent(entry) && (searching || entry.kind === "project")
  );

  return Math.max(target, 0);
}

export function defaultChatProjectIndex(
  entries: readonly PickerEntry[],
  uses: ProjectUses,
  currentPath: string | null
): number {
  const first = entries.at(0);
  if (first?.kind === "project" && uses.has(first.project.slug)) return 0;

  return Math.max(
    entries.findIndex((entry) => isCurrentEntry(entry, currentPath, false)),
    0
  );
}

export function homeRelativePath(path: string, home: string | null): string {
  const root = home?.replace(/\/+$/, "");
  if (!root) return path;

  if (path === root) return "~";
  if (path.startsWith(`${root}/`)) return `~${path.slice(root.length)}`;
  return path;
}

export function middleTruncate(text: string, maxLength: number): string {
  const characters = Array.from(text);
  if (characters.length <= maxLength) return text;

  const kept = Math.max(maxLength - 1, 0);
  const head = Math.floor(kept / 3);
  const tail = kept - head;

  return `${characters.slice(0, head).join("")}…${characters.slice(characters.length - tail).join("")}`;
}

export function projectLocation(path: string, home: string | null): string {
  return middleTruncate(homeRelativePath(path, home), LOCATION_MAX_LENGTH);
}

export function filterProjects<P extends SwitcherProject>(
  projects: readonly P[],
  query: string,
  home: string | null
): P[] {
  return projects.filter((project) =>
    textMatchesQuery(
      `${project.slug} ${project.path} ${homeRelativePath(project.path, home)}`,
      query
    )
  );
}

export function parseProjectUses(raw: string | null): Map<string, number> {
  if (raw === null) return new Map();

  try {
    const value: unknown = JSON.parse(raw);
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      return new Map();
    }

    return new Map(
      Object.entries(value).filter(
        (entry): entry is [string, number] =>
          typeof entry[1] === "number" && Number.isFinite(entry[1])
      )
    );
  } catch {
    return new Map();
  }
}

export function serializeProjectUses(uses: ProjectUses): string {
  return JSON.stringify(Object.fromEntries(uses));
}
