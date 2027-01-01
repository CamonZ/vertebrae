/**
 * SQLite-backed persistence coordinator, debounced autosave, and updater flush
 * entrypoint for `ChatWorkspaceLayout` and per-conversation composer drafts.
 */

import {
  commands,
  type ChatWorkspaceScope,
  type PersistedChatDraft,
  type PersistedChatWorkspaceSnapshot,
} from "../bindings";
import type { PendingComment } from "../components/ChatWindow/assistantTextComments";
import { errorMessage } from "../query/commandResult";
import type { ChatWorkspaceLayout } from "./chatWorkspace";
import {
  collectConversationDraftSnapshots,
  layoutSignature,
  toPersistedWorkspaceInput,
  workspaceScopeKey,
  type DraftSnapshot,
} from "./chatWorkspaceSnapshot";

export {
  restoreChatDrafts,
  restoreChatWorkspaceLayout,
  toPersistedPane,
  workspaceScopeFromProjectScope,
} from "./chatWorkspaceSnapshot";

export const WORKSPACE_AUTOSAVE_DEBOUNCE_MS = 200;

export interface ChatWorkspacePersistenceDiagnostics {
  activeScopeKey: string | null;
  hydratedScopeKey: string | null;
  workspaceRevision: number;
  dirtyWorkspace: boolean;
  dirtyDraftCount: number;
}

class ChatWorkspacePersistenceCoordinator {
  private activeScope: ChatWorkspaceScope | null = null;
  private activeKey: string | null = null;
  private hydratedKey: string | null = null;
  private generation = 0;

  private workspaceRevision = 0;
  private lastSavedWorkspaceSig: string | null = null;
  private pendingWorkspace: { layout: ChatWorkspaceLayout; panelOpen: boolean } | null = null;
  private workspaceTimer: ReturnType<typeof setTimeout> | null = null;

  private draftRevisions = new Map<string, number>();
  private lastSavedDraftSigs = new Map<string, string>();
  private pendingDrafts = new Map<string, DraftSnapshot | null>();
  private draftTimer: ReturnType<typeof setTimeout> | null = null;

  private writeChain: Promise<void> = Promise.resolve();
  private lastError: unknown = null;

  public getDiagnostics(): ChatWorkspacePersistenceDiagnostics {
    return {
      activeScopeKey: this.activeKey,
      hydratedScopeKey: this.hydratedKey,
      workspaceRevision: this.workspaceRevision,
      dirtyWorkspace: this.pendingWorkspace !== null,
      dirtyDraftCount: this.pendingDrafts.size,
    };
  }

  public getLastError(): unknown { return this.lastError; }
  public isHydratedFor(scope: ChatWorkspaceScope | null): boolean {
    const key = workspaceScopeKey(scope);
    return key !== null && this.hydratedKey === key;
  }

  private clearTimers(): void {
    if (this.workspaceTimer !== null) clearTimeout(this.workspaceTimer);
    if (this.draftTimer !== null) clearTimeout(this.draftTimer);
    this.workspaceTimer = null;
    this.draftTimer = null;
  }

  private enqueue(task: () => Promise<void>): Promise<void> {
    this.writeChain = this.writeChain.then(task, task).catch((error: unknown) => {
      this.lastError = error;
    });
    return this.writeChain;
  }

  public activateScope(scope: ChatWorkspaceScope | null): number {
    const nextKey = workspaceScopeKey(scope);
    if (nextKey === this.activeKey) return this.generation;
    if (this.activeScope && this.hydratedKey === this.activeKey) {
      void this.dispatchPendingWorkspace(this.activeScope);
      void this.dispatchPendingDrafts(this.activeScope);
    }
    this.clearTimers();
    this.generation += 1;
    this.activeScope = scope;
    this.activeKey = nextKey;
    this.hydratedKey = null;
    this.workspaceRevision = 0;
    this.lastSavedWorkspaceSig = null;
    this.pendingWorkspace = null;
    this.draftRevisions.clear();
    this.lastSavedDraftSigs.clear();
    this.pendingDrafts.clear();
    this.lastError = null;
    return this.generation;
  }

  private seedRevisions(
    snapshot: PersistedChatWorkspaceSnapshot | null,
    drafts: readonly PersistedChatDraft[],
    revisions: Partial<Record<string, number>>,
  ): void {
    this.workspaceRevision = Math.max(this.workspaceRevision, snapshot?.revision ?? 0);
    for (const [id, rev] of Object.entries(revisions)) {
      if (typeof rev === "number" && Number.isFinite(rev)) {
        this.draftRevisions.set(id, Math.max(this.draftRevisions.get(id) ?? 0, rev));
      }
    }
    for (const draft of drafts) {
      this.draftRevisions.set(draft.conversation_id, Math.max(this.draftRevisions.get(draft.conversation_id) ?? 0, draft.revision));
    }
  }

  public async loadForScope(scope: ChatWorkspaceScope, generation: number): Promise<{
    snapshot: PersistedChatWorkspaceSnapshot | null;
    drafts: PersistedChatDraft[];
    workspaceLoaded: boolean;
    draftsLoaded: boolean;
  }> {
    let snapshot: PersistedChatWorkspaceSnapshot | null = null;
    let workspaceLoaded = false;
    let drafts: PersistedChatDraft[] = [];
    let revisions: Partial<Record<string, number>> = {};
    let draftsLoaded = false;

    const wsPromise = commands.loadChatWorkspace(scope).then(
      (res) => { if (res.status === "ok") { snapshot = res.data; workspaceLoaded = true; } else this.lastError = res.error; },
      (err: unknown) => { this.lastError = err; },
    );
    const draftsPromise = Promise.all([commands.loadChatDrafts(scope), commands.loadChatDraftRevisions(scope)]).then(
      ([dRes, rRes]) => {
        if (rRes.status === "ok") revisions = rRes.data;
        if (dRes.status === "ok") { drafts = dRes.data; draftsLoaded = true; } else this.lastError = dRes.error;
      },
      (err: unknown) => { this.lastError = err; },
    );
    await Promise.all([wsPromise, draftsPromise]);

    if (generation === this.generation && workspaceScopeKey(scope) === this.activeKey) {
      this.seedRevisions(snapshot, drafts, revisions);
    }
    return { snapshot, drafts, workspaceLoaded, draftsLoaded };
  }

  public markHydrated(
    scope: ChatWorkspaceScope,
    generation: number,
    initialLayout: ChatWorkspaceLayout,
    initialPanelOpen: boolean,
    initialDrafts: Readonly<Record<string, string>>,
    initialByScope: Readonly<Record<string, readonly PendingComment[]>>,
  ): boolean {
    const key = workspaceScopeKey(scope);
    if (generation !== this.generation || key !== this.activeKey) return false;
    this.hydratedKey = key;
    this.lastSavedWorkspaceSig = layoutSignature(initialLayout, initialPanelOpen);
    this.lastSavedDraftSigs.clear();
    for (const [id, snap] of collectConversationDraftSnapshots(initialDrafts, initialByScope)) {
      this.lastSavedDraftSigs.set(id, JSON.stringify(snap));
    }
    return true;
  }

  public scheduleWorkspaceSave(layout: ChatWorkspaceLayout, panelOpen: boolean, debounceMs = WORKSPACE_AUTOSAVE_DEBOUNCE_MS): void {
    if (!this.activeScope || this.hydratedKey !== this.activeKey) return;
    const sig = layoutSignature(layout, panelOpen);
    if (sig === this.lastSavedWorkspaceSig && this.pendingWorkspace === null) return;
    if (this.pendingWorkspace && layoutSignature(this.pendingWorkspace.layout, this.pendingWorkspace.panelOpen) === sig) return;
    this.pendingWorkspace = { layout, panelOpen };
    if (this.workspaceTimer !== null) clearTimeout(this.workspaceTimer);
    const scope = this.activeScope;
    this.workspaceTimer = setTimeout(() => { this.workspaceTimer = null; void this.dispatchPendingWorkspace(scope); }, debounceMs);
  }

  public scheduleDraftSync(
    drafts: Readonly<Record<string, string>>,
    byScope: Readonly<Record<string, readonly PendingComment[]>>,
    debounceMs = WORKSPACE_AUTOSAVE_DEBOUNCE_MS,
  ): void {
    if (!this.activeScope || this.hydratedKey !== this.activeKey) return;
    const current = collectConversationDraftSnapshots(drafts, byScope);
    let changed = false;
    for (const [id, snap] of current) {
      if (this.lastSavedDraftSigs.get(id) !== JSON.stringify(snap)) { this.pendingDrafts.set(id, snap); changed = true; }
      else this.pendingDrafts.delete(id);
    }
    for (const id of this.lastSavedDraftSigs.keys()) {
      if (!current.has(id)) { this.pendingDrafts.set(id, null); changed = true; }
    }
    if (!changed) return;
    if (this.draftTimer !== null) clearTimeout(this.draftTimer);
    const scope = this.activeScope;
    this.draftTimer = setTimeout(() => { this.draftTimer = null; void this.dispatchPendingDrafts(scope); }, debounceMs);
  }

  public clearDraftNow(conversationId: string): Promise<void> {
    if (!this.activeScope || this.hydratedKey !== this.activeKey) return Promise.resolve();
    this.pendingDrafts.set(conversationId, null);
    if (this.draftTimer !== null) { clearTimeout(this.draftTimer); this.draftTimer = null; }
    return this.dispatchPendingDrafts(this.activeScope);
  }

  private dispatchPendingWorkspace(scope: ChatWorkspaceScope): Promise<void> {
    const pending = this.pendingWorkspace;
    if (!pending) return this.writeChain;
    this.pendingWorkspace = null;
    const sig = layoutSignature(pending.layout, pending.panelOpen);
    if (sig === this.lastSavedWorkspaceSig) return this.writeChain;
    this.workspaceRevision += 1;
    const input = toPersistedWorkspaceInput(scope, pending.layout, pending.panelOpen, this.workspaceRevision);
    const key = workspaceScopeKey(scope);
    return this.enqueue(async () => {
      const result = await commands.saveChatWorkspace(input);
      if (result.status !== "ok") {
        this.lastError = result.error;
        if (this.activeKey === key) this.pendingWorkspace ??= pending;
        return;
      }
      if (this.activeKey !== key) return;
      this.workspaceRevision = Math.max(this.workspaceRevision, result.data.revision);
      if (result.data.applied) this.lastSavedWorkspaceSig = sig;
    });
  }

  private async persistDraftEntry(
    scope: ChatWorkspaceScope,
    key: string | null,
    conversationId: string,
    snap: DraftSnapshot | null,
    nextRev: number,
    now: string,
  ): Promise<void> {
    const base = { account_id: scope.account_id, workspace_id: scope.workspace_id, conversation_id: conversationId, revision: nextRev, updated_at: now };
    const result = snap === null ? await commands.clearChatDraft(base) : await commands.saveChatDraft({ ...base, text: snap.text, attachments: snap.attachments });
    if (result.status !== "ok") {
      this.lastError = result.error;
      if (this.activeKey === key && !this.pendingDrafts.has(conversationId)) this.pendingDrafts.set(conversationId, snap);
      return;
    }
    if (this.activeKey !== key) return;
    this.draftRevisions.set(conversationId, Math.max(this.draftRevisions.get(conversationId) ?? 0, result.data.revision));
    if (!result.data.applied) return;
    if (snap === null) this.lastSavedDraftSigs.delete(conversationId);
    else this.lastSavedDraftSigs.set(conversationId, JSON.stringify(snap));
  }

  private dispatchPendingDrafts(scope: ChatWorkspaceScope): Promise<void> {
    if (this.pendingDrafts.size === 0) return this.writeChain;
    const batch = Array.from(this.pendingDrafts.entries()).map(([id, snap]) => {
      const nextRev = (this.draftRevisions.get(id) ?? 0) + 1;
      this.draftRevisions.set(id, nextRev);
      return [id, snap, nextRev] as const;
    });
    this.pendingDrafts.clear();
    const key = workspaceScopeKey(scope);
    const now = new Date().toISOString();
    return this.enqueue(async () => {
      for (const [id, snap, nextRev] of batch) {
        await this.persistDraftEntry(scope, key, id, snap, nextRev, now);
      }
    });
  }

  /** Save what is pending, including what an earlier save failed to store. */
  public async flush(): Promise<void> {
    this.clearTimers();
    this.lastError = null;
    if (this.activeScope && this.hydratedKey === this.activeKey) {
      void this.dispatchPendingWorkspace(this.activeScope);
      void this.dispatchPendingDrafts(this.activeScope);
    }
    await this.writeChain;
    try {
      const result = await commands.flushChatPersistence();
      if (result.status !== "ok") this.lastError = result.error;
    } catch (error) {
      this.lastError = error;
    }
  }

  public resetForTests(): void {
    this.clearTimers();
    this.activeScope = null;
    this.activeKey = null;
    this.hydratedKey = null;
    this.generation += 1;
    this.workspaceRevision = 0;
    this.lastSavedWorkspaceSig = null;
    this.pendingWorkspace = null;
    this.draftRevisions.clear();
    this.lastSavedDraftSigs.clear();
    this.pendingDrafts.clear();
    this.writeChain = Promise.resolve();
    this.lastError = null;
  }
}

export const chatWorkspacePersistence = new ChatWorkspacePersistenceCoordinator();

/** Save the open tabs and unsent drafts, or reject when some were not saved. */
export async function flushChatWorkspacePersistence(): Promise<void> {
  await chatWorkspacePersistence.flush();
  const error = chatWorkspacePersistence.getLastError();
  if (error !== null) throw new Error(errorMessage(error));
}
