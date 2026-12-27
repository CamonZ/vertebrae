import type * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { Task } from "../bindings";
import type { LocalChatSessionSummary } from "../utils/localChatPersistence";

export type Entity = Pick<Task, "id" | "title" | "level" | "parent_id">;

/** Anything listed under an entity (a chat or a run); `null` when unlinked. */
export interface ForestItem {
  id: string;
  entityId: string | null;
}

/** An entity's place in the forest, outermost ancestor first, and its own items. */
export interface Branch {
  path: string[];
  items: string[];
}

export const UNLINKED = "Other chats";

const CHILD_LEVEL = { epic: "ticket", ticket: "task" } as const;

/** Epics, tickets and tasks nested by level; any level may also be a root. Titles can collide. */
export function drawForest(
  tc: hegel.TestCase,
  maxSize = 20
): Map<string, Entity> {
  const entities = new Map<string, Entity>();
  const count = tc.draw(gs.integers({ minValue: 1, maxValue: maxSize }));

  for (let index = 0; index < count; index += 1) {
    const id = `entity-${String(index)}`;
    const title = tc.draw(
      gs.sampledFrom(["Shared title", `Title ${String(index)}`])
    );
    const parents = [...entities.values()].filter(
      ({ level }) => level !== "task"
    );
    const parent = tc.draw(gs.sampledFrom([null, ...parents]));
    const level = parent
      ? CHILD_LEVEL[parent.level as keyof typeof CHILD_LEVEL]
      : tc.draw(gs.sampledFrom(["epic", "ticket", "task"] as const));

    entities.set(id, { id, title, level, parent_id: parent?.id ?? null });
  }

  return entities;
}

/** Chats newest first, as the catalog lists them. */
export function drawChats(
  tc: hegel.TestCase,
  entities: ReadonlyMap<string, Entity>,
  projectPaths: string[],
  maxSize: number
): LocalChatSessionSummary[] {
  const placements = tc.draw(
    gs.arrays(
      gs.record({
        entityId: gs.sampledFrom([null, ...entities.keys()]),
        projectPath: gs.sampledFrom(projectPaths),
      }),
      { maxSize }
    )
  );

  return placements.map(({ entityId, projectPath }, index) => ({
    id: `chat-${String(index)}`,
    label: `chat-${String(index)}`,
    harness: "claude",
    lifecycle: "idle",
    messageCount: 1,
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: new Date(Date.UTC(2026, 0, 2) - index * 1000).toISOString(),
    projectPath,
    providerResumeId: null,
    association: entityId ? { ticketId: entityId } : null,
  }));
}

export const chatItem = (chat: LocalChatSessionSummary): ForestItem => ({
  id: chat.id,
  entityId: (chat.association as { ticketId: string } | null)?.ticketId ?? null,
});

const byPath = (a: Branch, b: Branch) =>
  JSON.stringify(a.path) < JSON.stringify(b.path) ? -1 : 1;

export const sortBranches = (branches: Branch[]): Branch[] =>
  [...branches].sort(byPath);

function pathTo(
  entityId: string | null,
  entities: ReadonlyMap<string, Entity>
): string[] {
  const path: string[] = [];
  for (let id = entityId; id; id = entities.get(id)?.parent_id ?? null)
    path.unshift(id);

  return entityId ? path : [UNLINKED];
}

/**
 * The branches that must be listed, sorted by path. Works upwards from each
 * visible item through the parent links, so an entity appears exactly when it
 * or a descendant has something to show.
 */
export function expectedBranches(
  items: readonly ForestItem[],
  entities: ReadonlyMap<string, Entity>
): Branch[] {
  const branches = new Map<string, Branch>();

  for (const { id, entityId } of items) {
    const path = pathTo(entityId, entities);

    path.forEach((_, depth) => {
      const prefix = path.slice(0, depth + 1);
      const key = JSON.stringify(prefix);
      const branch = branches.get(key) ?? { path: prefix, items: [] };
      if (prefix.length === path.length) branch.items.push(id);
      branches.set(key, branch);
    });
  }

  return sortBranches([...branches.values()]);
}

/** Pairs listed the wrong way round: an entity's own item above one of its descendants' items. */
export function parentsBeforeChildren(
  listed: readonly string[],
  items: readonly ForestItem[],
  entities: ReadonlyMap<string, Entity>
): [string, string][] {
  const pathOf = new Map(
    items.map(({ id, entityId }) => [id, pathTo(entityId, entities)])
  );

  return listed.flatMap((upper, index) =>
    listed.slice(index + 1).flatMap((lower): [string, string][] => {
      const owner = pathOf.get(upper)?.at(-1) ?? "";
      return pathOf.get(lower)?.slice(0, -1).includes(owner)
        ? [[upper, lower]]
        : [];
    })
  );
}
