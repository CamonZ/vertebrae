import type { BackendProject, ProjectNameCheck, TicketNumbering } from "../../bindings";
import { homeRelativePath } from "../ProjectSwitcher/projectSwitcherModel";
import { normalizePrefix, prefixProblem, suggestPrefix } from "./ticketPrefix";

export interface ProjectDraft {
  path: string | null;
  typedName: string | null;
  typedPrefix: string | null;
}

export const EMPTY_PROJECT_DRAFT: ProjectDraft = { path: null, typedName: null, typedPrefix: null };

export function folderName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? "";
}

export function projectName({ path, typedName }: ProjectDraft): string {
  return typedName ?? (path === null ? "" : folderName(path));
}

export function withFolder(draft: ProjectDraft, path: string): ProjectDraft {
  const keepsName = draft.typedName !== null && draft.typedName.trim() !== "";

  return { ...draft, path, typedName: keepsName ? draft.typedName : null };
}

export function withName(draft: ProjectDraft, typedName: string): ProjectDraft {
  return { ...draft, typedName };
}

export function withPrefix(draft: ProjectDraft, typed: string): ProjectDraft {
  return { ...draft, typedPrefix: normalizePrefix(typed) };
}

export function projectPrefix(draft: ProjectDraft, existing: BackendProject | undefined): string {
  if (existing) return existing.key_prefix ?? draft.typedPrefix ?? "";

  return draft.typedPrefix ?? suggestPrefix(projectName(draft));
}

export function ticketNumbering(draft: ProjectDraft, existing: BackendProject | undefined): TicketNumbering {
  return { key_prefix: projectPrefix(draft, existing) || null, number_existing: existing !== undefined };
}

export function backendProject(
  projects: readonly BackendProject[] | undefined,
  check: ProjectNameCheck | undefined
): BackendProject | undefined {
  if (check?.status !== "available" && check?.status !== "already_added") return undefined;

  return projects?.find((project) => project.slug === check.slug);
}

export function isProjectDraftTouched({ path, typedName }: ProjectDraft): boolean {
  return path !== null || Boolean(typedName?.trim());
}

export function nameProblem(
  draft: ProjectDraft,
  check: ProjectNameCheck | undefined,
  home: string | null = null
): string | undefined {
  if (draft.path === null) return undefined;
  if (projectName(draft).trim() === "") return "Give the project a name.";

  switch (check?.status) {
    case "taken":
      return `“${check.slug}” is already used by ${homeRelativePath(check.path, home)}. Choose another name.`;
    case "unusable":
      return "Use at least one letter or number.";
    case "available":
    case "already_added":
    case undefined:
      return undefined;
  }
}

export function nameHelp(
  check: ProjectNameCheck | undefined,
  name: string,
  existing: BackendProject | undefined
): string | undefined {
  switch (check?.status) {
    case "already_added":
      return `This folder is already added as “${check.slug}”.`;
    case "available":
      if (existing) return `Your backend already has “${check.slug}”. This folder will be linked to it.`;
      return check.slug === name ? undefined : `Shown as “${check.slug}” in Vertebrae.`;
    case "taken":
    case "unusable":
    case undefined:
      return undefined;
  }
}

export function canAddProject(
  draft: ProjectDraft,
  check: ProjectNameCheck | undefined,
  existing: BackendProject | undefined
): boolean {
  const problem = nameProblem(draft, check) ?? prefixProblem(projectPrefix(draft, existing));

  return draft.path !== null && problem === undefined;
}

export function addErrorMessage(message: string): string {
  const tokenRejected = /\b(unauthori[sz]ed|forbidden|401|403)\b/i.test(message);

  return tokenRejected
    ? "The backend rejected the API token. Update it in Settings › This machine, then try again."
    : message;
}
