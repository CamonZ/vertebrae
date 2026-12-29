import type { LocalChatSessionIndexEntry, ProjectScope } from "../bindings";

export interface DaemonProject {
  slug: string;
  project_id: string;
  path: string;
}

type Reply =
  | { status: "ok"; data: unknown }
  | { status: "error"; error: { message: string } };

let served: Partial<Record<string, unknown>> = {};

export function serveCommands(commands: Partial<Record<string, unknown>>) {
  served = commands;
}

/** For a mocked `commands`: the served one where there is one, else the original. */
export function overrideCommands<T extends object>(actual: T): T {
  return new Proxy(actual, {
    get: (target, name): unknown =>
      (typeof name === "string" && served[name]) || Reflect.get(target, name),
  });
}

export interface PendingCall {
  command: string;
  answer: () => void;
}

const OFFLINE: Reply = { status: "error", error: { message: "offline" } };
const ok = (data: unknown): Reply => ({ status: "ok", data });

export function indexEntry(
  id: string,
  projectPath: string,
  minute = 0
): LocalChatSessionIndexEntry {
  const at = new Date(Date.UTC(2026, 0, 1, 0, minute)).toISOString();
  return {
    id,
    projectPath,
    label: id,
    title: id,
    titleStatus: null,
    titleConfidence: null,
    titleUserMessageCount: 1,
    harness: "claude",
    model: null,
    selectedModelId: null,
    selectedReasoningEffort: null,
    selectedPersonality: null,
    permissionMode: null,
    createdAt: at,
    updatedAt: at,
    providerResumeId: null,
    threadTotalTokens: null,
    messageCount: 1,
    lifecycle: "idle",
    status: "open",
  };
}

/**
 * The commands behind the chat sidebar, for one machine. A held command waits
 * for `answer`, with what it read when it was asked.
 */
export class HistoryDaemon {
  account = "account";
  selected: DaemonProject | null = null;
  projects: DaemonProject[] = [];
  /** What the server knows, by account. */
  remote = new Map<string, LocalChatSessionIndexEntry[]>();
  /** What this machine has stored, by account. */
  local = new Map<string, LocalChatSessionIndexEntry[]>();
  completed = new Set<string>();
  online = true;
  indexReadable = true;
  held: (command: string) => boolean = () => false;
  pending: PendingCall[] = [];
  private exclusions = new Map<string, string[]>();

  scope(): ProjectScope | null {
    return (
      this.selected && {
        connection_id: this.account,
        project_id: this.selected.project_id,
      }
    );
  }

  release(command: string) {
    const released = this.pending.filter((call) => call.command === command);
    this.pending = this.pending.filter((call) => call.command !== command);
    for (const call of released) call.answer();
  }

  readonly commands = {
    getProjects: () =>
      this.reply("getProjects", this.online ? ok(this.projects) : OFFLINE),
    getCurrentProjectPath: () =>
      this.reply("getCurrentProjectPath", ok(this.selected?.path ?? null)),
    getCurrentProjectScope: () =>
      this.reply("getCurrentProjectScope", ok(this.scope())),
    setCurrentProject: (slug: string) => {
      this.selected =
        this.projects.find((project) => project.slug === slug) ?? null;
      return this.reply("setCurrentProject", () =>
        ok({ scope: this.scope(), same_connection: true })
      );
    },
    loadLocalChatSessionIndex: () =>
      this.reply(
        "loadLocalChatSessionIndex",
        this.indexReadable ? ok(this.stored()) : OFFLINE
      ),
    loadLocalChatQueues: () => this.reply("loadLocalChatQueues", ok([])),
    saveLocalChatSessionIndex: () =>
      this.reply("saveLocalChatSessionIndex", ok(null)),
    loadCachedLocalChatProjectExclusions: (projectId: string) =>
      this.reply(
        "loadCachedLocalChatProjectExclusions",
        ok(this.exclusions.get(`${this.account}:${projectId}`) ?? [])
      ),
    loadLocalChatProjectHistory: (
      projectId: string,
      includeCompleted: boolean
    ) =>
      this.reply(
        "loadLocalChatProjectHistory",
        this.online ? ok(this.history(projectId, includeCompleted)) : OFFLINE
      ),
  };

  private stored() {
    return this.local.get(this.account) ?? [];
  }

  private history(projectId: string, includeCompleted: boolean) {
    const path = this.projects.find(
      (project) => project.project_id === projectId
    )?.path;
    const rows = (this.remote.get(this.account) ?? []).filter(
      (row) => row.projectPath === path
    );
    const excluded = includeCompleted
      ? []
      : rows.filter((row) => this.completed.has(row.id));
    const excludedIds = excluded.map((row) => row.id);
    const ids = new Set(rows.map((row) => row.id));
    this.local.set(this.account, [
      ...this.stored().filter((row) => !ids.has(row.id)),
      ...rows,
    ]);
    if (!includeCompleted)
      this.exclusions.set(`${this.account}:${projectId}`, excludedIds);
    return {
      sessions: rows.filter((row) => !excludedIds.includes(row.id)),
      excludedIds,
    };
  }

  private reply(command: string, reply: Reply | (() => Reply)): Promise<Reply> {
    const read = typeof reply === "function" ? reply : () => reply;
    if (!this.held(command)) return Promise.resolve(read());
    return new Promise((resolve) => {
      this.pending.push({
        command,
        answer: () => {
          resolve(read());
        },
      });
    });
  }
}
