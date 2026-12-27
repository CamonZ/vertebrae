import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { SessionGroupList } from "../components/ChatWindow/SessionGroupList";
import type { SavedProject } from "../bindings";
import {
  chatItem,
  drawChats,
  drawForest,
  expectedBranches,
  parentsBeforeChildren,
  sortBranches,
  UNLINKED,
  type Branch,
  type Entity,
  type ForestItem,
} from "../test/conversationForest";
import { createMockTaskRun } from "../test/test-utils";
import type { LocalChatSessionSummary } from "./localChatPersistence";
import {
  groupLocalChatSessionsByHierarchy,
  groupLocalChatSessionsByProject,
  type LocalChatRunRow,
  type LocalChatTicketGroup,
} from "./localChatSessionGroups";

const PROJECTS: SavedProject[] = ["a", "b"].map((id) => ({
  slug: id,
  project_id: id,
  path: `/${id}`,
}));

const session = (
  id: string,
  entity: string,
  projectPath: string
): LocalChatSessionSummary => ({
  id,
  label: id,
  harness: "claude",
  lifecycle: "idle",
  messageCount: 1,
  createdAt: "2026-01-01",
  updatedAt: "2026-01-01",
  projectPath,
  providerResumeId: null,
  association: { ticketId: entity },
});

const branchesOf = (
  groups: LocalChatTicketGroup[],
  parents: string[] = []
): Branch[] =>
  groups.flatMap((group) => {
    const path = [...parents, group.ticketId ?? UNLINKED];
    const items = [...group.sessions, ...(group.runs ?? [])].map(
      ({ id }) => id
    );

    return [{ path, items }, ...branchesOf(group.children ?? [], path)];
  });

function renderedItems(groups: LocalChatTicketGroup[]): string[] {
  const list = createElement(SessionGroupList<LocalChatTicketGroup>, {
    sessionGroups: groups,
    activeSessionId: "",
    getChildGroups: (group) => group.children ?? [],
    renderRow: ({ id }) => createElement("span", { "data-item": id }),
    renderRunRow: ({ id }) => createElement("span", { "data-item": id }),
    renderGroup: (group, rows) =>
      createElement("section", { "data-entity": group.ticketId }, rows),
  });
  const page = new DOMParser().parseFromString(
    renderToStaticMarkup(list),
    "text/html"
  );

  return [...page.querySelectorAll("[data-item]")].map(
    (row) => row.getAttribute("data-item") ?? ""
  );
}

function expectHierarchy(
  groups: LocalChatTicketGroup[],
  items: ForestItem[],
  entities: Map<string, Entity>
) {
  expect(sortBranches(branchesOf(groups))).toEqual(
    expectedBranches(items, entities)
  );

  const unlinkedAt = groups.findIndex(({ ticketId }) => ticketId === null);
  if (unlinkedAt >= 0) expect(unlinkedAt).toBe(groups.length - 1);

  const listed = renderedItems(groups);
  expect([...listed].sort()).toEqual(items.map(({ id }) => id).sort());
  expect(parentsBeforeChildren(listed, items, entities)).toEqual([]);
}

test("each project lists its chats once, under every ancestor, children first and unlinked last", () => {
  hegel.test((tc) => {
    const entities = drawForest(tc);
    const chats = drawChats(tc, entities, ["/a", "/b"], 70);
    const before = structuredClone({ chats, entities });

    const projects = groupLocalChatSessionsByProject(
      chats,
      PROJECTS,
      "/a",
      true
    );
    expect(projects.map(({ projectPath }) => projectPath).sort()).toEqual([
      "/a",
      "/b",
    ]);

    for (const { projectPath, sessions } of projects) {
      const items = chats
        .filter((chat) => chat.projectPath === projectPath)
        .map(chatItem);
      const groups = groupLocalChatSessionsByHierarchy(sessions, entities);
      expectHierarchy(groups, items, entities);
      expect(groupLocalChatSessionsByHierarchy(sessions, entities, [])).toEqual(
        groups
      );
    }

    expect({ chats, entities }).toEqual(before);
  });
});

test("runs join the same hierarchy, labelled by entity, and siblings follow their newest activity", () => {
  hegel.test((tc) => {
    const entities = drawForest(tc);
    const chats = drawChats(tc, entities, ["/a"], 20);
    const runs = tc
      .draw(
        gs.arrays(
          gs.record({
            taskId: gs.sampledFrom([...entities.keys()]),
            second: gs.integers({ minValue: -30, maxValue: 30 }),
          }),
          { minSize: 1, maxSize: 10 }
        )
      )
      .map(({ taskId, second }, index): LocalChatRunRow => {
        const id = `run-${String(index)}`;
        const updatedAt = new Date(
          Date.UTC(2026, 0, 2) + second * 1000 + 500
        ).toISOString();

        return {
          id,
          taskId,
          run: createMockTaskRun({ id, task_id: taskId }),
          label: "Run",
          updatedAt,
          completed: false,
        };
      });

    const groups = groupLocalChatSessionsByHierarchy(chats, entities, runs);
    const items = [
      ...chats.map(chatItem),
      ...runs.map(({ id, taskId }) => ({ id, entityId: taskId })),
    ];
    expectHierarchy(groups, items, entities);

    const activityOf = new Map(
      [...chats, ...runs].map(({ id, updatedAt }) => [
        id,
        Date.parse(updatedAt),
      ])
    );
    const newest = (group: LocalChatTicketGroup) =>
      Math.max(
        ...branchesOf([group]).flatMap((branch) =>
          branch.items.map((id) => activityOf.get(id) ?? 0)
        )
      );

    const checkSiblings = (siblings: LocalChatTicketGroup[]) => {
      const linked = siblings.filter(({ ticketId }) => ticketId !== null);
      const activity = linked.map(newest);
      expect(activity).toEqual([...activity].sort((a, b) => b - a));

      for (const { ticketId, label, entityLevel, children } of linked) {
        const entity = entities.get(ticketId ?? "");
        expect(label).toBe(entity?.title);
        expect(entityLevel).toBe(
          entity?.level === "ticket" ? undefined : entity?.level
        );
        checkSiblings(children ?? []);
      }
    };
    checkSiblings(groups);
  });
});

test("missing ancestors and cyclic metadata never lose conversations", () => {
  const rows = [session("one", "child", "/a"), session("two", "unknown", "/a")];
  const tasks = new Map<string, Entity>([
    [
      "child",
      { id: "child", title: "Child", level: "task", parent_id: "missing" },
    ],
  ]);
  expect(groupLocalChatSessionsByHierarchy(rows, tasks)[1]).toMatchObject({
    ticketId: "missing",
    sessions: [],
    children: [{ ticketId: "child", sessions: [rows[0]] }],
  });

  tasks.set("missing", {
    id: "missing",
    title: "Parent",
    level: "task",
    parent_id: "child",
  });
  const flatten = (groups: LocalChatTicketGroup[]): string[] =>
    groups.flatMap((g) => [
      ...flatten(g.children ?? []),
      ...g.sessions.map((r) => r.id),
    ]);
  expect(
    flatten(groupLocalChatSessionsByHierarchy(rows, tasks)).sort()
  ).toEqual(["one", "two"]);
});
