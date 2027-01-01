import type { SelectedLineRange } from "@pierre/diffs";
import type { SavedProject } from "../bindings";
import {
  artifactSourceKey,
  type ExecutionArtifactSource,
  type LatestArtifactSource,
} from "../query/artifactSource";
import { projectTargetKey, sameProjectTarget, type KnownProjectTarget, type ProjectTarget } from "../query/projectTarget";

export const TASK_DETAIL_PANEL_ID = "task-detail";
export const GLOBAL_ENTITY_PANEL_ID = "global-entity-panel";
export const ARTIFACT_INSPECTOR_PANEL_ID = "artifact-inspector";


export type EntityPanelSelection =
  | { type: "task"; taskId: string; target: ProjectTarget }
  | { type: "draft"; parentId: string | null; target: ProjectTarget }
  | { type: "workflow"; workflowId: string; target: ProjectTarget }
  | { type: "workflow_draft"; factoryName: string | null; target: ProjectTarget }
  | { type: "step_draft"; workflowId: string; target: ProjectTarget }
  | { type: "project_draft"; target: ProjectTarget }
  | { type: "project"; project: SavedProject; target: ProjectTarget }
  | {
      type: "step";
      stepId: string;
      workflowId?: string | null;
      target: ProjectTarget;
    };

export type WorkflowEntitySelection = Extract<EntityPanelSelection, { type: "workflow" | "step" }>;

export function isWorkflowEntity(selection: EntityPanelSelection | null): selection is WorkflowEntitySelection {
  return selection?.type === "workflow" || selection?.type === "step";
}

export type EntityArtifactSelection =
  | { kind: "file"; id: string; source: LatestArtifactSource; target: ProjectTarget }
  | { kind: "version"; id: string; source: ExecutionArtifactSource; target: KnownProjectTarget }
  | { kind: "draft"; taskId: string | null; target: ProjectTarget };

export type ArtifactFileSelection = Extract<EntityArtifactSelection, { kind: "file" }>;
export type ArtifactVersionSelection = Extract<EntityArtifactSelection, { kind: "version" }>;

export interface ArtifactLeave {
  next: EntityArtifactSelection | null;
}

export interface EntityPanelState {
  selection: EntityPanelSelection | null;
  selectionRevision: number;
  artifact: EntityArtifactSelection | null;
  artifactRevision: number;
  artifactDirty: boolean;
  artifactLeave: ArtifactLeave | null;
  hoveredEdgeId: string | null;
}

export const CLOSED_SELECTION = { selection: null, hoveredEdgeId: null };

function artifactSubjectKey(selection: EntityArtifactSelection): string {
  switch (selection.kind) {
    case "file":
    case "version":
      return JSON.stringify([selection.kind, selection.id, ...artifactSourceKey(selection.source)]);
    case "draft":
      return JSON.stringify([selection.kind, selection.taskId]);
  }
}

export function artifactSelectionKey(selection: EntityArtifactSelection): string {
  return JSON.stringify([projectTargetKey(selection.target), artifactSubjectKey(selection)]);
}

export function sameArtifactSelection(
  left: EntityArtifactSelection | null,
  right: EntityArtifactSelection | null
): boolean {
  if (left === null || right === null) return left === right;

  return (
    sameProjectTarget(left.target, right.target) &&
    artifactSubjectKey(left) === artifactSubjectKey(right)
  );
}

export function artifactShown(
  state: EntityPanelState,
  artifact: EntityArtifactSelection | null
): Partial<EntityPanelState> {
  const { selection, artifactRevision } = state;
  const keepsSelection =
    artifact === null ||
    (selection?.type === "task" && sameProjectTarget(selection.target, artifact.target));

  return {
    artifact,
    artifactRevision: artifact ? artifactRevision + 1 : artifactRevision,
    artifactDirty: false,
    artifactLeave: null,
    selection: keepsSelection ? selection : null,
    ...(artifact && { hoveredEdgeId: null }),
  };
}

export function artifactReplaced(
  state: EntityPanelState,
  next: EntityArtifactSelection | null
): Partial<EntityPanelState> {
  if (sameArtifactSelection(state.artifact, next)) {
    return next ? { artifactRevision: state.artifactRevision + 1 } : {};
  }

  if (state.artifactDirty) return { artifactLeave: { next } };

  return artifactShown(state, next);
}

export function keepsTaskArtifact(
  state: Pick<EntityPanelState, "selection" | "artifact">,
  taskId: string,
  target: ProjectTarget
): boolean {
  return (
    state.selection?.type === "task" &&
    state.selection.taskId === taskId &&
    sameProjectTarget(state.selection.target, target) &&
    state.artifact !== null &&
    sameProjectTarget(state.artifact.target, target)
  );
}

export function keepsArtifact(state: EntityPanelState, selection: EntityPanelSelection): boolean {
  if (state.artifactDirty) return true;

  return selection.type === "task" && keepsTaskArtifact(state, selection.taskId, selection.target);
}

/** Panel focus order is independent of geometry and close behavior. */
export type GlassPanelId = string;

export interface PanelFocusState {
  /** Open panels, oldest → newest. `at(-1)` is focused/topmost. */
  stack: GlassPanelId[];
}

export const raise = (stack: GlassPanelId[], id: GlassPanelId): GlassPanelId[] => [
  ...stack.filter((p) => p !== id),
  id,
];

/** The focused (topmost) panel id, or null if none are open. */
export const selectFocusedPanel = ({ chrome: s }: { chrome: PanelFocusState }): GlassPanelId | null =>
  s.stack[s.stack.length - 1] ?? null;
/** Mirrors `--frame-inset`, the window frame inset shared by the page and side panels. */
export const SIDE_PANEL_INSET_PX = 6;
/** Mirrors `--frame-inset`; the chrome strip that separates adjacent sheets. */
export const SIDE_PANEL_GAP_PX = 6;
export const CHAT_PANEL_ID = "chat";
/** Mirrors `--page-min-width`, the narrowest the page gets while side panels push it. */
export const PAGE_MIN_WIDTH_PX = 360;

export interface ChatPanelLayout {
  /** True while the chat surface is visible, including its exit animation. */
  isPresent: boolean;
  /** Width currently painted by the chat surface. */
  renderedWidth: number;
  /** Wide chat overlays detail panels instead of reserving adjacent space. */
  isMaximized: boolean;
}
export interface DetailPanelLayout {
  isPresent: boolean;
  renderedWidth: number;
}

export interface PanelLayoutState {
  chat: ChatPanelLayout;
  taskDetail: DetailPanelLayout;
  panelReach: Readonly<Record<string, number>>;
}

export const EMPTY_CHAT_LAYOUT: ChatPanelLayout = {
  isPresent: false,
  renderedWidth: 0,
  isMaximized: false,
};
export const EMPTY_DETAIL_LAYOUT: DetailPanelLayout = {
  isPresent: false,
  renderedWidth: 0,
};

export function sidePanelReach({ chrome: { panelReach } }: { chrome: PanelLayoutState }): number {
  return Math.max(0, ...Object.values(panelReach));
}

export function sidePanelCount({ chrome: { panelReach } }: { chrome: PanelLayoutState }): number {
  return Object.values(panelReach).filter((reach) => reach > 0).length;
}

export function reachBeside(panelId: string) {
  return ({ chrome: { panelReach } }: { chrome: PanelLayoutState }): number =>
    Math.max(
      0,
      ...Object.entries(panelReach)
        .filter(([id]) => id !== panelId)
        .map(([, reach]) => reach)
    );
}

/**
 * Per-chat side column (decision 49d12c2c §1, §8): one column per chat with
 * a Files · Discussions · Background tasks switcher. Hidden chats unmount,
 * so the column's view state lives here, keyed by session, rather than in
 * the chat's component state. Runtime only; forgotten with the chat's other
 * view memory (`forgetChatView`).
 */
export type SideSection = "files" | "discussions" | "background";

export const SIDE_SECTIONS: readonly SideSection[] = ["files", "discussions", "background"];

export const SIDE_SECTION_LABEL: Record<SideSection, string> = {
  files: "Files",
  discussions: "Discussions",
  background: "Background tasks",
};

export type DiffCursor = { path: string; range: SelectedLineRange } | null;

/**
 * Where a diff was left: owned here, not by the view, so it is there when
 * the view mounts again.
 */
interface ChangesViewMemory {
  /** The keyboard line cursor (and its selection). */
  cursor: DiffCursor;
}

export interface SideColumnView {
  open: boolean;
  /** The section last shown; the column reopens on it. */
  section: SideSection | null;
  /** Memory per diff shown. */
  changes: Readonly<Record<string, ChangesViewMemory>>;
}

export const CLOSED_SIDE_COLUMN: SideColumnView = {
  open: false,
  section: null,
  changes: {},
};

/**
 * The available section `offset` steps from `from`, wrapping and skipping
 * unavailable ones; from no section, the first (or last) available one.
 */
export function cycleSection(
  from: SideSection | null,
  offset: -1 | 1,
  available: (section: SideSection) => boolean = () => true
): SideSection | null {
  const count = SIDE_SECTIONS.length;
  let at = from ? SIDE_SECTIONS.indexOf(from) : offset === 1 ? -1 : count;
  for (let step = 0; step < count; step++) {
    at = (at + offset + count) % count;
    const section = SIDE_SECTIONS.at(at);
    if (section && available(section)) return section;
  }
  return null;
}

export type SideCounts = Readonly<Record<SideSection, number | null>>;

/**
 * Where the column opens: its last section when that is still available,
 * else Files for a chat with a checkout, else the first section with
 * content, else the first available one. An unknown count holds no content.
 */
export function openingSection(
  last: SideSection | null,
  counts: SideCounts,
  available: (section: SideSection) => boolean = () => true
): SideSection | null {
  if (last && available(last)) return last;
  if (available("files")) return "files";

  return (
    SIDE_SECTIONS.find((section) => available(section) && (counts[section] ?? 0) > 0) ??
    SIDE_SECTIONS.find(available) ??
    null
  );
}

export interface SideColumnState {
  bySession: Readonly<Record<string, SideColumnView>>;
}

export const NO_CHANGES_MEMORY: ChangesViewMemory = { cursor: null };

export function viewOf(state: Pick<SideColumnState, "bySession">, sessionId: string): SideColumnView {
  return state.bySession[sessionId] ?? CLOSED_SIDE_COLUMN;
}

export function columnActions(read: () => SideColumnState, write: (value: SideColumnState) => void) {
  function change(id: string, update: (view: SideColumnView) => SideColumnView) {
    const state = read();
    const view = viewOf(state, id);
    const next = update(view);
    if (next !== view) write({ bySession: { ...state.bySession, [id]: next } });
  }
  return {
    show: (id: string, section: SideSection) => {
      change(id, (view) => (view.open && view.section === section ? view : { ...view, open: true, section }));
    },
    closeColumn: (id: string) => {
      change(id, (view) => (view.open ? { ...view, open: false } : view));
    },
    saveChanges: (
      id: string,
      path: string,
      patch: Partial<ChangesViewMemory> | ((current: ChangesViewMemory) => Partial<ChangesViewMemory>)
    ) => {
      change(id, (view) => {
        const current = view.changes[path] ?? NO_CHANGES_MEMORY;
        const changes = typeof patch === "function" ? patch(current) : patch;
        if (
          (Object.keys(changes) as (keyof ChangesViewMemory)[]).every((key) => current[key] === changes[key])
        )
          return view;
        return {
          ...view,
          changes: { ...view.changes, [path]: { ...current, ...changes } },
        };
      });
    },
    forget(id?: string) {
      const { bySession } = read();
      if (id === undefined) write({ bySession: {} });
      else if (id in bySession) {
        const next = { ...bySession };
        Reflect.deleteProperty(next, id);
        write({ bySession: next });
      }
    },
  };
}
