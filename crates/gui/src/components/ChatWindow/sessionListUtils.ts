import type { ChatMessage } from "../../stores/chatStore";
import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";

/** Custom event name used to scroll a session's thread to a spawned-agent turn. */
export const LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT = "local-chat-scroll-to-spawn";

export type SpawnOutlineItem = {
  parentThreadId?: string;
  sessionId?: string;
  id: string;
  spawnId: string;
  threadId?: string;
  label: string;
  detail: string;
  isWorking?: boolean;
  depth?: number;
};

export function formatSessionTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? ""
    : date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

export function formatSessionModel(session: LocalChatSessionSummary): string {
  const model = session.model?.trim() || session.selectedModelId?.trim();
  return model ? model.replace(/^claude-/i, "") : "Chat";
}

export const isAgentSpawnTool = (toolName: string): boolean => /^(agent|task)$/i.test(toolName);

export function parseToolInput(input: string): Record<string, unknown> {
  try {
    const parsed = JSON.parse(input) as unknown;
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed))
      return parsed as Record<string, unknown>;
  } catch {
    // Fall through to empty input.
  }
  return {};
}

export const stringValue = (value: unknown): string =>
  typeof value === "string" ? value.trim() : "";

type AgentOutlineSource = { key: string; name: string; role: string; status: string };
type SpawnOutlineCandidate = SpawnOutlineItem & { agentKey: string; isSpawn: boolean };

const THREAD_ID_FIELDS = [
  "thread_id", "threadId", "receiver_thread_id", "receiverThreadId",
  "agent_id", "agentId", "agent_path", "agentPath", "path", "id",
] as const;
const SINGLE_NAME_FIELDS = [
  "agent_nickname", "agentNickname", "new_agent_nickname",
  "newAgentNickname", "receiver_agent_nickname", "receiverAgentNickname",
] as const;
const NAME_FIELDS = [...SINGLE_NAME_FIELDS, "nickname", "name"] as const;
const SINGLE_ROLE_FIELDS = [
  "agent_role", "agentRole", "new_agent_role",
  "newAgentRole", "receiver_agent_role", "receiverAgentRole",
] as const;
const ROLE_FIELDS = [...SINGLE_ROLE_FIELDS, "agent_type", "agentType", "role"] as const;
const AGENT_LIST_FIELDS = ["receiver_agents", "receiverAgents", "agent_statuses", "agentStatuses"] as const;

const recordValue = (value: unknown): Record<string, unknown> | null =>
  value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;

function stringField(source: Record<string, unknown>, fields: readonly string[]): string {
  for (const field of fields) {
    const value = stringValue(source[field]);
    if (value) return value;
  }
  return "";
}

function collectAgentRows(input: Record<string, unknown>): AgentOutlineSource[] {
  const rows = new Map<string, AgentOutlineSource>();
  const receiverThreadIds = input.receiver_thread_ids ?? input.receiverThreadIds ?? [];
  const receiverThreadIdAt = (index: number): string =>
    Array.isArray(receiverThreadIds) ? stringValue(receiverThreadIds[index]) : "";

  const addRow = (source: Record<string, unknown>, fallbackKey: string) => {
    const threadId = stringField(source, THREAD_ID_FIELDS);
    const name = stringField(source, NAME_FIELDS);
    const role = stringField(source, ROLE_FIELDS);
    const statusValue = source.status;
    const status =
      typeof statusValue === "string"
        ? statusValue
        : stringField(recordValue(statusValue) ?? {}, ["status", "message"]);
    const key = threadId || name || role || fallbackKey;
    const existingKey = findMergeKey(rows, { key, name, threadId });
    if (!existingKey) {
      rows.set(key, { key, name, role, status });
      return;
    }
    const previous = rows.get(existingKey);
    if (!previous) return;
    rows.delete(existingKey);
    const mergedKey = threadId || previous.key || key;
    rows.set(mergedKey, {
      key: mergedKey,
      name: previous.name || name,
      role: previous.role || role,
      status: status || previous.status,
    });
  };

  for (const field of AGENT_LIST_FIELDS) {
    const agents = input[field];
    if (!Array.isArray(agents)) continue;
    agents.forEach((agent, index) => {
      const record = recordValue(agent);
      if (record) {
        addRow(
          {
            thread_id: stringField(record, ["thread_id", "threadId"]) || receiverThreadIdAt(index),
            ...record,
          },
          `${field}-${String(index)}`
        );
      }
    });
  }

  const agentsStates = recordValue(input.agents_states) ?? recordValue(input.agentsStates);
  if (agentsStates) {
    for (const [threadId, state] of Object.entries(agentsStates)) {
      const stateRecord = recordValue(state);
      addRow(
        { ...(stateRecord ?? {}), thread_id: threadId, status: stringValue(state) || stateRecord?.status },
        threadId
      );
    }
  }

  if (Array.isArray(receiverThreadIds)) {
    receiverThreadIds.forEach((threadId, index) => {
      const value = stringValue(threadId);
      if (value) addRow({ thread_id: value }, `receiver-${String(index)}`);
    });
  }

  const singleAgentName = stringField(input, SINGLE_NAME_FIELDS);
  const singleAgentRole = stringField(input, SINGLE_ROLE_FIELDS);
  if (singleAgentName || singleAgentRole) {
    addRow(
      { thread_id: receiverThreadIdAt(0), agent_nickname: singleAgentName, agent_role: singleAgentRole },
      "agent"
    );
  }

  return Array.from(rows.values());
}

function findMergeKey(
  rows: Map<string, AgentOutlineSource>,
  incoming: { key: string; name: string; threadId: string }
): string | null {
  if (rows.has(incoming.key)) return incoming.key;
  for (const [key, row] of rows) {
    if (incoming.name && row.name === incoming.name) return key;
    if (incoming.threadId && row.key === incoming.threadId) return key;
  }
  if (rows.size !== 1) return null;
  const first = rows.entries().next().value;
  if (!first) return null;
  const [key, row] = first;
  if (incoming.name && !row.name) return key;
  if (incoming.threadId && row.name && !incoming.name) return key;
  return null;
}

const shortThreadLabel = (threadId: string): string =>
  threadId.length > 8 ? threadId.slice(-8) : threadId;

export function buildSpawnOutline(messages: readonly ChatMessage[]): SpawnOutlineItem[] {
  const byAgent = new Map<string, SpawnOutlineCandidate>();

  messages.forEach((message) => {
    if (message.kind !== "tool_call" || message.parentToolUseId || !isAgentSpawnTool(message.toolName))
      return;

    const input = parseToolInput(message.input);
    const isSpawn = isSpawnAgentCall(input);
    const description = stringValue(input.description);
    const subagent = stringValue(input.subagent_type);
    const agents = collectAgentRows(input);
    if (agents.length === 0) {
      if (isSpawn) {
        mergeSpawnCandidate(byAgent, {
          agentKey: message.toolId,
          isSpawn,
          id: message.toolId,
          spawnId: message.toolId,
          label: description || "Agent",
          detail: subagent || message.toolName,
        });
      }
      return;
    }

    agents.forEach((agent, index) => {
      mergeSpawnCandidate(byAgent, {
        agentKey: agent.key || `${message.toolId}:${String(index)}`,
        isSpawn,
        id: `${message.toolId}:${agent.key || index}`,
        spawnId: message.toolId,
        ...(agent.key ? { threadId: agent.key } : {}),
        label: agent.name || (agent.key ? `Agent ${shortThreadLabel(agent.key)}` : "Agent"),
        detail: agent.status || agent.role || subagent || message.toolName,
      });
    });
  });

  return Array.from(byAgent.values())
    .filter((c) => c.isSpawn)
    .map((c) => ({
      id: c.id,
      spawnId: c.spawnId,
      ...(c.threadId ? { threadId: c.threadId } : {}),
      label: c.label,
      detail: c.detail,
    }));
}

function isSpawnAgentCall(input: Record<string, unknown>): boolean {
  const collabTool = stringValue(input.collab_tool ?? input.collabTool);
  return !collabTool || collabTool === "spawnAgent";
}

function mergeSpawnCandidate(
  byAgent: Map<string, SpawnOutlineCandidate>,
  candidate: SpawnOutlineCandidate
): void {
  const mergeKey = findCandidateMergeKey(byAgent, candidate);
  const previous = mergeKey ? byAgent.get(mergeKey) : undefined;
  if (!previous) {
    byAgent.set(candidate.agentKey, candidate);
    return;
  }

  byAgent.delete(previous.agentKey);
  const nextKey = candidate.agentKey || previous.agentKey;
  const threadId = candidate.threadId ?? previous.threadId;
  byAgent.set(nextKey, {
    agentKey: nextKey,
    isSpawn: previous.isSpawn || candidate.isSpawn,
    id: previous.isSpawn ? previous.id : candidate.id,
    spawnId: previous.isSpawn ? previous.spawnId : candidate.spawnId,
    ...(threadId !== undefined ? { threadId } : {}),
    label: betterLabel(previous.label, candidate.label),
    detail: betterDetail(previous.detail, candidate.detail),
  });
}

function findCandidateMergeKey(
  byAgent: Map<string, SpawnOutlineCandidate>,
  candidate: SpawnOutlineCandidate
): string | null {
  if (byAgent.has(candidate.agentKey)) return candidate.agentKey;
  const candidateSuffix = shortThreadLabel(candidate.agentKey);
  for (const [key, previous] of byAgent) {
    const previousSuffix = shortThreadLabel(key);
    if (
      (candidateSuffix && previous.label === `Agent ${candidateSuffix}`) ||
      (previousSuffix && candidate.label === `Agent ${previousSuffix}`) ||
      (candidateSuffix && previousSuffix && candidateSuffix === previousSuffix)
    )
      return key;
  }
  return null;
}

function betterLabel(previous: string, next: string): string {
  if (!previous || /^Agent(?:\s|$)/.test(previous)) return next || previous;
  if (next && !/^Agent(?:\s|$)/.test(next)) return next;
  return previous;
}

const isLifecycleStatus = (value: string): boolean =>
  /^(pending_?init|running|completed|failed|cancelled|canceled|timed_?out|error)$/i.test(value.trim());

const formatLifecycleStatus = (value: string): string => value.trim().replace(/_/g, " ");

function betterDetail(previous: string, next: string): string {
  if (!next) return previous;
  if (isLifecycleStatus(next)) return formatLifecycleStatus(next);
  if (isLifecycleStatus(previous)) return formatLifecycleStatus(previous);
  return next || previous;
}

export function scrollToSpawn(sessionId: string, spawnId: string): void {
  window.dispatchEvent(
    new CustomEvent(LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT, { detail: { sessionId, spawnId } })
  );
}

/** Build history lineage without loading any conversation messages; cycles are ignored. */
export function buildHistoryChildOutlines(
  sessions: LocalChatSessionSummary[]
): Map<string, SpawnOutlineItem[]> {
  const byThread = new Map(
    sessions.filter((s) => s.providerResumeId).map((s) => [`${s.harness}:${s.providerResumeId}`, s])
  );
  const byId = new Map(sessions.map((s) => [s.id, s]));
  const parentOf = (s: LocalChatSessionSummary) =>
    (s.parentChatId ? byId.get(s.parentChatId) : undefined) ??
    byThread.get(`${s.harness}:${s.providerParentResumeId}`);
  const children = new Map<string, LocalChatSessionSummary[]>();

  for (const session of sessions) {
    const parent = parentOf(session);
    if (!parent) continue;
    const seen = new Set([session.id]);
    let ancestor: LocalChatSessionSummary | undefined = parent;
    while (ancestor && !seen.has(ancestor.id)) {
      seen.add(ancestor.id);
      ancestor = parentOf(ancestor);
    }
    if (ancestor) continue;
    const siblings = children.get(parent.id) ?? [];
    siblings.push(session);
    children.set(parent.id, siblings);
  }

  const visit = (id: string): SpawnOutlineItem[] => {
    const rows: SpawnOutlineItem[] = [];
    for (const child of (children.get(id) ?? []).sort((a, b) => a.createdAt.localeCompare(b.createdAt))) {
      rows.push({
        id: child.id,
        sessionId: child.id,
        spawnId: child.providerResumeId ?? child.id,
        ...(child.providerResumeId ? { threadId: child.providerResumeId } : {}),
        label: child.title || child.label,
        detail: "",
        depth: 0,
      });
      for (const row of visit(child.id)) rows.push({ ...row, depth: (row.depth ?? 0) + 1 });
    }
    return rows;
  };

  return new Map(sessions.map((s) => [s.id, visit(s.id)]));
}

/** Merge live discovery with persisted lineage without moving a child to a sibling branch. */
export function mergeChildOutlineGroups(
  discovered: SpawnOutlineItem[],
  history: SpawnOutlineItem[]
): SpawnOutlineItem[][] {
  type Node = { row: SpawnOutlineItem; children: Node[] };
  const roots: Node[] = [];
  for (const outline of [discovered, history]) {
    const ancestors: Node[] = [];
    for (const row of outline) {
      const depth = Math.min(row.depth ?? 0, ancestors.length);
      const siblings = ancestors[depth - 1]?.children ?? roots;
      let node = siblings.find(
        ({ row: existing }) =>
          existing.id === row.id || (!!row.threadId && row.threadId === existing.threadId)
      );
      if (!node) {
        node = { row, children: [] };
        siblings.push(node);
      }
      ancestors.splice(depth, ancestors.length - depth, node);
    }
  }

  const flatten = (node: Node, depth: number): SpawnOutlineItem[] => [
    { ...node.row, depth },
    ...node.children.flatMap((child) => flatten(child, depth + 1)),
  ];
  return roots.map((root) => flatten(root, 0));
}

/** One open session's child outline: discovery + persisted lineage + transcript spawns. */
export function buildSessionChildOutline(
  session: { harness: string; providerResumeId: string | null; messages: readonly ChatMessage[] },
  discovered: readonly SpawnOutlineItem[],
  history: SpawnOutlineItem[],
  hiddenThreads: ReadonlySet<string>
): SpawnOutlineItem[] {
  const hidden = (id?: string) => !!id && hiddenThreads.has(`${session.harness}:${id}`);
  const blocked = new Set<string>();
  const visibleDiscovered = discovered.filter((row) => {
    if (!hidden(row.threadId) && (!row.parentThreadId || !blocked.has(row.parentThreadId)))
      return true;
    if (row.threadId) blocked.add(row.threadId);
    return false;
  });
  const groups = mergeChildOutlineGroups(visibleDiscovered, history);
  const childRows = groups.flat();

  for (const row of buildSpawnOutline(session.messages)) {
    if (row.threadId === session.providerResumeId || hidden(row.threadId)) continue;
    if (
      !childRows.some(
        (child) => (row.threadId && row.threadId === child.threadId) || row.spawnId === child.spawnId
      )
    )
      groups.push([row]);
  }

  const positions = new Map(
    session.messages.flatMap((m, i) => (m.kind === "tool_call" ? [[m.toolId, i] as const] : []))
  );
  const position = (row: SpawnOutlineItem | undefined) =>
    !row
      ? -1
      : (positions.get(row.spawnId) ??
        (row.id.startsWith("local-chat-") ? Number.MAX_SAFE_INTEGER : -1));

  return groups.sort((left, right) => position(left[0]) - position(right[0])).flat();
}
