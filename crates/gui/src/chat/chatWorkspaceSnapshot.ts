/**
 * Pure serialization and restore helpers for `ChatWorkspaceLayout` and
 * per-conversation composer drafts / durable attachment references.
 */

import type {
  ChatWorkspaceScope,
  JsonValue,
  PersistedChatDraft,
  PersistedChatWorkspaceSnapshot,
  PersistedWorkspacePane,
  ProjectScope,
  SaveChatWorkspaceInput,
} from "../bindings";
import type { PendingComment } from "../components/ChatWindow/assistantTextComments";
import {
  EMPTY_WORKSPACE,
  isLocalPane,
  isOpeningPane,
  isRunPane,
  normalizeWorkspace,
  type ChatPane,
  type ChatWorkspaceLayout,
  type OpeningChatPane,
} from "./chatWorkspace";

export interface DurableAttachmentEnvelope {
  kind: "pending_comment";
  scopeId: string;
  comment: PendingComment;
}

export interface RestoreLayoutResult {
  layout: ChatWorkspaceLayout;
  panelOpen: boolean;
  staleSessionIds: string[];
  hadSavedLayout: boolean;
}

export interface RestoreDraftsResult {
  drafts: Record<string, string>;
  byScope: Record<string, PendingComment[]>;
  droppedAttachmentCount: number;
}

export interface DraftSnapshot {
  text: string;
  attachments: JsonValue[];
}

export function workspaceScopeFromProjectScope(
  scope: ProjectScope | null | undefined,
): ChatWorkspaceScope | null {
  if (!scope) return null;
  const accountId = scope.connection_id.trim();
  const workspaceId = scope.project_id.trim();
  if (!accountId || !workspaceId) return null;
  return { account_id: accountId, workspace_id: workspaceId };
}

export function workspaceScopeKey(scope: ChatWorkspaceScope | null): string | null {
  if (!scope) return null;
  return `${scope.account_id}\0${scope.workspace_id}`;
}

/** The layout without chats still being opened, which are never saved. */
function savedLayout(layout: ChatWorkspaceLayout) {
  const { order, activeId } = normalizeWorkspace(layout, (pane) => !isOpeningPane(pane));
  return { order: order.filter((pane) => !isOpeningPane(pane)).map(toPersistedPane), activeId };
}

export function toPersistedPane(pane: Exclude<ChatPane, OpeningChatPane>): PersistedWorkspacePane {
  if (isRunPane(pane)) {
    return {
      kind: "run",
      id: pane.id,
      task_id: pane.taskId,
      run_id: pane.runId,
      focus_thread_id: pane.focusThreadId ?? null,
      scope: pane.scope
        ? {
            connection_id: pane.scope.connection_id,
            project_id: pane.scope.project_id,
          }
        : null,
    };
  }
  return {
    kind: "local",
    id: pane.id,
    session_id: pane.sessionId,
  };
}

export function fromPersistedPane(pane: PersistedWorkspacePane): ChatPane {
  if (pane.kind === "run") {
    return {
      id: pane.id,
      kind: "run",
      taskId: pane.task_id,
      runId: pane.run_id,
      focusThreadId: pane.focus_thread_id ?? null,
      scrollRequest: null,
      ...(pane.scope
        ? {
            scope: {
              connection_id: pane.scope.connection_id,
              project_id: pane.scope.project_id,
            },
          }
        : {}),
    };
  }
  return {
    id: pane.id,
    sessionId: pane.session_id,
  };
}

export function toPersistedWorkspaceInput(
  scope: ChatWorkspaceScope,
  layout: ChatWorkspaceLayout,
  panelOpen: boolean,
  revision: number,
  updatedAt: string = new Date().toISOString(),
): SaveChatWorkspaceInput {
  const { order, activeId } = savedLayout(layout);
  return {
    account_id: scope.account_id,
    workspace_id: scope.workspace_id,
    order,
    active_id: activeId,
    panel_open: panelOpen,
    revision,
    updated_at: updatedAt,
  };
}

export function layoutSignature(layout: ChatWorkspaceLayout, panelOpen: boolean): string {
  return JSON.stringify({ panelOpen, ...savedLayout(layout) });
}

/**
 * Restore a saved workspace layout safely against the current catalog.
 *
 * - Fresh launch (`snapshot === null`): returns `EMPTY_WORKSPACE` with `hadSavedLayout: false`.
 * - Intentionally empty layout (`snapshot.order.length === 0`): returns `EMPTY_WORKSPACE`
 *   with `hadSavedLayout: true` and preserves `panelOpen`.
 * - Unavailable catalog (`catalogAvailable === false`): keeps local chat panes
 *   unchanged rather than discarding saved tabs.
 * - Available catalog: prunes stale local chat panes, keeps run panes, and
 *   repairs `activeId` via `normalizeWorkspace` (nearest left neighbor, else right).
 */
export function restoreChatWorkspaceLayout(
  snapshot: PersistedChatWorkspaceSnapshot | null,
  isSessionAvailable: (sessionId: string) => boolean,
  catalogAvailable: boolean,
): RestoreLayoutResult {
  if (!snapshot) {
    return {
      layout: EMPTY_WORKSPACE,
      panelOpen: false,
      staleSessionIds: [],
      hadSavedLayout: false,
    };
  }

  const panes = snapshot.order.map(fromPersistedPane);
  const rawLayout: ChatWorkspaceLayout = {
    order: panes,
    activeId: snapshot.active_id,
  };

  if (panes.length === 0) {
    return {
      layout: EMPTY_WORKSPACE,
      panelOpen: snapshot.panel_open,
      staleSessionIds: [],
      hadSavedLayout: true,
    };
  }

  if (!catalogAvailable) {
    return {
      layout: normalizeWorkspace(rawLayout, () => true),
      panelOpen: snapshot.panel_open,
      staleSessionIds: [],
      hadSavedLayout: true,
    };
  }

  const staleSessionIds: string[] = [];
  const normalized = normalizeWorkspace(rawLayout, (pane) => {
    if (!isLocalPane(pane)) return true;
    const available = isSessionAvailable(pane.sessionId);
    if (!available) staleSessionIds.push(pane.sessionId);
    return available;
  });

  return {
    layout: normalized,
    panelOpen: snapshot.panel_open,
    staleSessionIds,
    hadSavedLayout: true,
  };
}

function isValidPendingComment(value: unknown): value is PendingComment {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const record = value as Record<string, unknown>;
  if (typeof record.id !== "string" || !record.id.trim()) return false;
  if (typeof record.body !== "string") return false;
  return (
    record.kind === "text" ||
    record.kind === "diff" ||
    record.kind === "github_thread"
  );
}

export function extractConversationIdFromScopeKey(scopeId: string): string {
  const index = scopeId.indexOf(":");
  return index >= 0 ? scopeId.slice(0, index) : scopeId;
}

export function serializeDraftAttachments(
  conversationId: string,
  byScope: Readonly<Record<string, readonly PendingComment[]>>,
): JsonValue[] {
  const prefix = `${conversationId}:`;
  const entries: JsonValue[] = [];
  for (const [scopeId, comments] of Object.entries(byScope)) {
    if (scopeId !== conversationId && !scopeId.startsWith(prefix)) continue;
    for (const comment of comments) {
      if (!isValidPendingComment(comment)) continue;
      const envelope: DurableAttachmentEnvelope = {
        kind: "pending_comment",
        scopeId,
        comment,
      };
      entries.push(envelope as unknown as JsonValue);
    }
  }
  return entries;
}

function decodeAttachmentEntry(
  raw: JsonValue,
  conversationId: string,
): { scopeId: string; comment: PendingComment } | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const record = raw as Record<string, unknown>;
  if (record.kind === "pending_comment" && isValidPendingComment(record.comment)) {
    const scopeId =
      typeof record.scopeId === "string" && record.scopeId.trim()
        ? record.scopeId
        : `${conversationId}:`;
    return { scopeId, comment: record.comment };
  }
  if (isValidPendingComment(record)) {
    return { scopeId: `${conversationId}:`, comment: record };
  }
  return null;
}

/**
 * Reconstruct draft text and durable attachment references from SQLite rows.
 * Missing or malformed attachment entries are safely skipped so draft text is
 * never lost.
 */
export function restoreChatDrafts(rows: readonly PersistedChatDraft[]): RestoreDraftsResult {
  const drafts: Record<string, string> = {};
  const byScope: Record<string, PendingComment[]> = {};
  let droppedAttachmentCount = 0;

  for (const row of rows) {
    if (row.text) drafts[row.conversation_id] = row.text;
    for (const raw of row.attachments) {
      const decoded = decodeAttachmentEntry(raw, row.conversation_id);
      if (!decoded) {
        droppedAttachmentCount += 1;
        continue;
      }
      const list = byScope[decoded.scopeId] ?? [];
      list.push(decoded.comment);
      byScope[decoded.scopeId] = list;
    }
  }

  return { drafts, byScope, droppedAttachmentCount };
}

export function collectConversationDraftSnapshots(
  drafts: Readonly<Record<string, string>>,
  byScope: Readonly<Record<string, readonly PendingComment[]>>,
): Map<string, DraftSnapshot> {
  const ids = new Set<string>(Object.keys(drafts));
  for (const scopeId of Object.keys(byScope)) {
    const conversationId = extractConversationIdFromScopeKey(scopeId);
    if (conversationId) ids.add(conversationId);
  }

  const map = new Map<string, DraftSnapshot>();
  for (const id of ids) {
    const text = drafts[id] ?? "";
    const attachments = serializeDraftAttachments(id, byScope);
    if (text.length > 0 || attachments.length > 0) {
      map.set(id, { text, attachments });
    }
  }
  return map;
}
