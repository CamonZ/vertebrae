import type { PaletteScope } from "../components/CommandPalette/paletteModel";
import type { PaletteContextScope } from "../components/CommandPalette/paletteScopes";
import type { SwitcherProject } from "../components/ProjectSwitcher/projectSwitcherModel";
import type { Overlay } from "./overlay";
import type { FactoryFilterValue, FactoryWorkflow } from "../utils/workflowFactory";
import type { SavedProject } from "../bindings";
import type { ReactNode } from "react";
import { create } from "zustand";
import { combine } from "zustand/middleware";
import { PROJECT_ARTIFACT_SOURCE } from "../query/artifactSource";
import { SELECTED_PROJECT_TARGET, type ProjectTarget } from "../query/projectTarget";
import {
  columnActions,
  type SideColumnState,
  raise,
  artifactReplaced,
  artifactShown, type ArtifactVersionSelection,
  keepsArtifact,
  CLOSED_SELECTION,
  EMPTY_CHAT_LAYOUT,
  EMPTY_DETAIL_LAYOUT,
  type EntityPanelState,
  type PanelLayoutState,
  type PanelFocusState,
  type EntityPanelSelection,
} from "./panels";
import { EMPTY_FACTORY_SCOPE, factoryOpened, factoryShown, type FactoryScopeState } from "./factoryScope";
import type { ChatAttentionRecord, TurnDecision } from "../utils/chatAttention";
import type { PendingComment } from "../components/ChatWindow/assistantTextComments";

/**
 * Turn-end decisions and viewed markers per chat. Decisions are runtime
 * state (the durable answer lives in the chat catalog); the viewed marker is
 * saved locally so a turn the user already read stays quiet after restart.
 */
// Unscoped v1 markers have no recoverable owner. Start each account fresh.
const storageKey = (connectionId: string) => `vertebrae-chat-attention-viewed-v2:${connectionId}`;
/** Bounded: the oldest viewed markers are dropped first. */
const MAX_VIEWED = 512;

type ViewedMarkers = Record<string, string>;

function loadViewed(connectionId: string): ViewedMarkers {
  try {
    const raw = localStorage.getItem(storageKey(connectionId));
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    return Object.fromEntries(
      Object.entries(parsed).filter((entry): entry is [string, string] => typeof entry[1] === "string")
    );
  } catch {
    return {};
  }
}

function saveViewed(connectionId: string, viewed: ViewedMarkers) {
  try {
    const entries = Object.entries(viewed);
    localStorage.setItem(
      storageKey(connectionId),
      JSON.stringify(Object.fromEntries(entries.slice(-MAX_VIEWED)))
    );
  } catch (error) {
    console.warn("[chat_attention] could not save viewed markers", error);
  }
}

const EMPTY_DECISIONS: Readonly<Record<string, TurnDecision>> = {};

export interface ChatAttentionStore {
  connectionId: string | null;
  decisions: Readonly<Record<string, Readonly<Record<string, TurnDecision>>>>;
  viewed: Readonly<ViewedMarkers>;
}

/** The attention record of one chat, as `deriveChatAttention` reads it. */
export function chatAttentionRecord(
  state: Pick<ChatAttentionStore, "decisions" | "viewed">,
  sessionId: string
): ChatAttentionRecord {
  return {
    decisions: state.decisions[sessionId] ?? EMPTY_DECISIONS,
    viewedTurnKey: state.viewed[sessionId] ?? null,
  };
}
/** The backend session id a standby was asked for under, and for what. */
export interface StandbyReservation {
  backendSessionId: string;
  /** The launch it was asked for; another launch gets another id. */
  launch: string;
}

export type ChatPanelPresentation = "compact" | "expanded" | "suspended";
type Project = EntityPanelState & FactoryScopeState;
type Connection = ChatAttentionStore & {
  reserved: Partial<Record<string, StandbyReservation>>;
};
type ChatViews = SideColumnState & {
  drafts: Record<string, string>;
  byScope: Record<string, PendingComment[]>;
};
type Chrome = PanelLayoutState &
  PanelFocusState & {
    revision: number;
    headerActions: ReactNode;
    chatPanelPresentation: ChatPanelPresentation;
    sideColumnExpandedFor: string | null;
  };
const emptyPanel = { selection: null, artifact: null, artifactDirty: false, artifactLeave: null, hoveredEdgeId: null };
const emptyLayout = {
  chat: EMPTY_CHAT_LAYOUT,
  taskDetail: EMPTY_DETAIL_LAYOUT,
  panelReach: {},
};
const initial: {
  project: Project;
  connection: Connection;
  chatViews: ChatViews;
  chrome: Chrome;
  overlay: Overlay;
} = {
  project: {
    ...emptyPanel,
    ...EMPTY_FACTORY_SCOPE,
    selectionRevision: 0,
    artifactRevision: 0,
  },
  connection: { connectionId: null, viewed: {}, decisions: {}, reserved: {} },
  chatViews: { drafts: {}, byScope: {}, bySession: {} },
  chrome: {
    ...emptyLayout,
    stack: [],
    revision: 0,
    headerActions: null,
    chatPanelPresentation: "compact",
    sideColumnExpandedFor: null,
  },
  overlay: { kind: "none" },
};
function without<T>(values: Record<string, T>, key: string) {
  const rest = { ...values };
  Reflect.deleteProperty(rest, key);
  return rest;
}
export const useUIStore = create(
  combine(initial, (set, get) => {
    const project = (patch: Partial<Project>) => { set({ project: { ...get().project, ...patch } }); };
    const connection = (patch: Partial<Connection>) => { set({ connection: { ...get().connection, ...patch } }); };
    const chrome = (patch: Partial<Chrome>) => { set({ chrome: { ...get().chrome, ...patch } }); };
    const views = (patch: Partial<ChatViews>) => { set({ chatViews: { ...get().chatViews, ...patch } }); };
    const openPalette = (scope: PaletteScope = "all", contexts: readonly PaletteContextScope[] = []) =>
      { set({ overlay: { kind: "command_palette", scope, contexts } }); };
    const dismiss = (kind: Overlay["kind"]) => {
      if (get().overlay.kind === kind) set({ overlay: initial.overlay });
    };
    const focus = (id: string) => {
      const { stack } = get().chrome;
      if (stack.at(-1) !== id) chrome({ stack: raise(stack, id) });
    };
    function select(selection: EntityPanelSelection) {
      const state = get().project;
      const keep = keepsArtifact(state, selection);
      project({
        selection,
        selectionRevision: state.selectionRevision + 1,
        artifact: keep ? state.artifact : null,
        hoveredEdgeId: null,
      });
    }
    return {
      resetProjectScope: (sameConnection: boolean) => {
        const { selectionRevision, artifactRevision } = get().project;
        set({
          project: { ...initial.project, selectionRevision, artifactRevision },
          connection: sameConnection ? get().connection : initial.connection,
        });
      },
      openPalette,
      closePalette: () => { dismiss("command_palette"); },
      togglePalette: (scope?: PaletteScope, contexts?: readonly PaletteContextScope[]) => {
        if (get().overlay.kind === "command_palette") dismiss("command_palette");
        else openPalette(scope, contexts);
      },
      openSwitcher: () => { set({ overlay: { kind: "project_switcher" } }); },
      openChatProjectPicker: (choose: (project: SwitcherProject) => void) => {
        const overlay: Overlay = { kind: "chat_project", choose };
        set({ overlay });
        return overlay;
      },
      closeChatProjectPicker: () => { dismiss("chat_project"); },
      closeSwitcher: () => { dismiss("project_switcher"); },
      toggleSwitcher: () => { set({ overlay: get().overlay.kind === "project_switcher" ? initial.overlay : { kind: "project_switcher" } }); },
      setFactoryName: (factoryName: FactoryFilterValue) => { project(factoryShown(get().project, factoryName)); },
      openFactory: (factoryName: FactoryFilterValue, workflows: readonly FactoryWorkflow[]) =>
        { project(factoryOpened(get().project, factoryName, workflows)); },
      resetFactoryFilter: () => { project(EMPTY_FACTORY_SCOPE); },
      changed: () => { chrome({ revision: get().chrome.revision + 1 }); },
      setHeaderActions: (headerActions: ReactNode) => { chrome({ headerActions }); },
      setChatPanelPresentation: (chatPanelPresentation: ChatPanelPresentation) =>
        { chrome({
          chatPanelPresentation,
          ...(chatPanelPresentation === "compact" && {
            sideColumnExpandedFor: null,
          }),
        }); },
      expandForSideColumn: (sideColumnExpandedFor: string) =>
        { chrome({ chatPanelPresentation: "expanded", sideColumnExpandedFor }); },
      openArtifact: (id: string, target: ProjectTarget = SELECTED_PROJECT_TARGET) =>
        { project(artifactReplaced(get().project, { kind: "file", id, source: PROJECT_ARTIFACT_SOURCE, target })); },
      openRunArtifact: (runId: string, id: string, target: ProjectTarget) =>
        { project(artifactReplaced(get().project, { kind: "file", id, source: { kind: "run", runId }, target })); },
      openArtifactVersion: (version: ArtifactVersionSelection) => { project(artifactReplaced(get().project, version)); },
      openArtifactDraft: (taskId: string | null, target: ProjectTarget = SELECTED_PROJECT_TARGET) =>
        { project(artifactReplaced(get().project, { kind: "draft", taskId, target })); },
      closeArtifact: () => { project(artifactReplaced(get().project, null)); },
      setArtifactDirty: (artifactDirty: boolean) =>
        { if (get().project.artifactDirty !== artifactDirty) project({ artifactDirty }); },
      confirmArtifactLeave: () => {
        const state = get().project;
        if (state.artifactLeave) project(artifactShown(state, state.artifactLeave.next));
      },
      cancelArtifactLeave: () => { project({ artifactLeave: null }); },
      openTask: (taskId: string, target: ProjectTarget = SELECTED_PROJECT_TARGET) =>
        { select({ type: "task", taskId, target }); },
      openDraft: (parentId: string | null, target: ProjectTarget = SELECTED_PROJECT_TARGET) => { select({ type: "draft", parentId, target }); },
      openWorkflow: (workflowId: string, target: ProjectTarget = SELECTED_PROJECT_TARGET) => { select({ type: "workflow", workflowId, target }); },
      openWorkflowDraft: (factoryName: string | null = null, target: ProjectTarget = SELECTED_PROJECT_TARGET) =>
        { select({ type: "workflow_draft", factoryName, target }); },
      openStepDraft: (workflowId: string, target: ProjectTarget = SELECTED_PROJECT_TARGET) => { select({ type: "step_draft", workflowId, target }); },
      openProjectDraft: () => {
        if (get().project.selection?.type !== "project_draft") select({ type: "project_draft", target: SELECTED_PROJECT_TARGET });
      },
      openProject: (saved: SavedProject) => { select({ type: "project", project: saved, target: SELECTED_PROJECT_TARGET }); },
      openStep: (stepId: string, workflowId: string | null = null, target: ProjectTarget = SELECTED_PROJECT_TARGET) =>
        { select({ type: "step", stepId, workflowId, target }); },
      setHoveredEdge: (hoveredEdgeId: string | null) => { project({ hoveredEdgeId }); },
      close: () => { project(CLOSED_SELECTION); },
      resetEntityPanel: () => { project(emptyPanel); },
      openPanel: focus,
      focus,
      closePanel: (id: string) => { chrome({ stack: get().chrome.stack.filter((p) => p !== id) }); },
      resetPanelFocus: () => { chrome({ stack: [] }); },
      setChatLayout: (chat: Chrome["chat"]) => { chrome({ chat }); },
      clearChatLayout: () => { chrome({ chat: EMPTY_CHAT_LAYOUT }); },
      setTaskDetailLayout: (taskDetail: Chrome["taskDetail"]) => { chrome({ taskDetail }); },
      clearTaskDetailLayout: () => { chrome({ taskDetail: EMPTY_DETAIL_LAYOUT }); },
      setPanelReach: (id: string, reach: number) => {
        const { panelReach } = get().chrome;
        if (panelReach[id] !== reach) chrome({ panelReach: { ...panelReach, [id]: reach } });
      },
      clearPanelReach: (id: string) => {
        const { panelReach } = get().chrome;
        if (id in panelReach) chrome({ panelReach: without(panelReach, id) });
      },
      resetPanelLayout: () => { chrome(emptyLayout); },
      selectConnection: (connectionId: string | null) => {
        if (get().connection.connectionId !== connectionId)
          connection({
            connectionId,
            decisions: {},
            viewed: connectionId ? loadViewed(connectionId) : {},
          });
      },
      setTurnDecision: (id: string, key: string, decision: TurnDecision) => {
        const { decisions } = get().connection;
        const current = decisions[id] ?? EMPTY_DECISIONS;
        if (current[key] !== decision)
          connection({
            decisions: { ...decisions, [id]: { ...current, [key]: decision } },
          });
      },
      markTurnViewed: (id: string, key: string) => {
        const { connectionId, viewed } = get().connection;
        if (viewed[id] === key) return;
        const next = { ...without(viewed, id), [id]: key };
        if (connectionId) saveViewed(connectionId, next);
        connection({ viewed: next });
      },
      forgetSession: (id: string) => {
        const { decisions } = get().connection;
        if (id in decisions) connection({ decisions: without(decisions, id) });
      },
      reserve: (id: string, value: StandbyReservation) =>
        { connection({ reserved: { ...get().connection.reserved, [id]: value } }); },
      take: (id: string) => {
        const { reserved } = get().connection;
        const taken = reserved[id];
        if (taken) connection({ reserved: without(reserved, id) });
        return taken?.backendSessionId;
      },
      resetChatStandby: () => { connection({ reserved: {} }); },
      ...columnActions(() => get().chatViews, views),
      setDraft: (id: string, text: string) => {
        const { drafts } = get().chatViews;
        if ((drafts[id] ?? "") !== text)
          views({
            drafts: text ? { ...drafts, [id]: text } : without(drafts, id),
          });
      },
      update: (scope: string, update: (value: PendingComment[]) => PendingComment[]) => {
        const { byScope } = get().chatViews;
        const current = byScope[scope] ?? [];
        const next = update(current);
        if (next !== current && (next.length || current.length))
          views({
            byScope: next.length ? { ...byScope, [scope]: next } : without(byScope, scope),
          });
      },
      clearSession: (id: string) => {
        const { byScope } = get().chatViews;
        const kept = Object.entries(byScope).filter(([scope]) => !scope.startsWith(id + ":"));
        if (kept.length !== Object.keys(byScope).length) views({ byScope: Object.fromEntries(kept) });
      },
    };
  })
);
export type UIStore = ReturnType<typeof useUIStore.getState>;
