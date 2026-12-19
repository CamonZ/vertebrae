import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { SessionGroupList } from "../components/ChatWindow/SessionGroupList";
import type { Task, SavedProject } from "../bindings";
import type { LocalChatSessionSummary } from "./localChatPersistence";
import {
  groupLocalChatSessionsByHierarchy,
  groupLocalChatSessionsByProject,
  type LocalChatTicketGroup,
} from "./localChatSessionGroups";

type Entity = Pick<Task, "id" | "title" | "level" | "parent_id">;

const session = (id: string, entity: string | null, projectPath: string): LocalChatSessionSummary => ({
  id,
  label: id,
  harness: "claude",
  lifecycle: "idle",
  messageCount: 1,
  createdAt: "2026-01-01",
  updatedAt: "2026-01-01",
  projectPath,
  providerResumeId: null,
  association: entity ? { ticketId: entity } : null,
});

const ticketIdOf = (row: LocalChatSessionSummary) =>
  (row.association as { ticketId?: string } | null)?.ticketId ?? null;

function generateEntities(tc: hegel.TestCase) {
  const entities = new Map<string, Entity>();
  const count = tc.draw(gs.integers({ minValue: 1, maxValue: 20 }));
  for (let i = 0; i < count; i += 1) {
    const candidates = [...entities.values()].filter((e) => e.level !== "task");
    const hasParent = candidates.length > 0 && tc.draw(gs.booleans());
    const parent = hasParent
      ? (candidates[tc.draw(gs.integers({ minValue: 0, maxValue: candidates.length - 1 }))] ?? null)
      : null;
    const id = `entity-${String(i)}`;
    const level = parent ? (parent.level === "epic" ? "ticket" : "task") : "epic";
    entities.set(id, { id, title: id, level, parent_id: parent?.id ?? null });
  }
  return { entities, count };
}

test("generated hierarchies conserve eligible conversations, parent edges, child-first order and project isolation", () => {
  hegel.test((tc) => {
    const { entities, count } = generateEntities(tc);

    const entityIds = [...entities.keys()];
    const completed = new Set(tc.draw(gs.arrays(gs.sampledFrom(entityIds), { maxSize: count })));
    const assignments = tc.draw(
      gs.arrays(gs.record({ entity: gs.sampledFrom([null, ...entityIds]), project: gs.sampledFrom(["/a", "/b"]) }), {
        maxSize: 70,
      })
    );
    const sessions = assignments.map((r, i) => session(`chat-${String(i)}`, r.entity, r.project));
    const projects: SavedProject[] = ["a", "b"].map((id) => ({ slug: id, project_id: id, path: `/${id}` }));
    const before = JSON.stringify({ sessions, entities: [...entities] });

    for (const showCompleted of [false, true]) {
      const eligible = sessions.filter((r) => {
        const taskId = ticketIdOf(r);
        return showCompleted || taskId === null || !completed.has(taskId);
      });
      const found: string[] = [];

      for (const project of groupLocalChatSessionsByProject(eligible, projects, "/a")) {
        const groups = groupLocalChatSessionsByHierarchy(project.sessions, entities);
        expect(groups).toEqual(groupLocalChatSessionsByHierarchy(project.sessions, entities));

        const walk = (nodes: LocalChatTicketGroup[], parentId: string | null): string[] =>
          nodes.flatMap((node) => {
            if (node.ticketId) expect(entities.get(node.ticketId)?.parent_id).toBe(parentId);
            const childRows = walk(node.children ?? [], node.ticketId);
            const ownRows = node.sessions.map((row) => {
              expect(row.projectPath).toBe(project.projectPath);
              expect(ticketIdOf(row)).toBe(node.ticketId);
              return row.id;
            });
            expect(childRows.length + ownRows.length).toBeGreaterThan(0);
            return [...childRows, ...ownRows];
          });
        const expectedOrder = walk(groups, null);

        const list = createElement(SessionGroupList<LocalChatTicketGroup>, {
          sessionGroups: groups,
          activeSessionId: "",
          getChildGroups: (g) => g.children ?? [],
          renderRow: (r) => createElement("span", { "data-chat": r.id }),
          renderGroup: (g, rows) => createElement("section", { "data-entity": g.ticketId }, rows),
        });
        const doc = new DOMParser().parseFromString(renderToStaticMarkup(list), "text/html");
        expect([...doc.querySelectorAll("[data-chat]")].map((r) => r.getAttribute("data-chat"))).toEqual(expectedOrder);
        found.push(...expectedOrder);
      }

      expect([...found].sort()).toEqual(eligible.map((r) => r.id).sort());
      expect(new Set(found).size).toBe(found.length);
    }

    expect(JSON.stringify({ sessions, entities: [...entities] })).toBe(before);
  });
});

test("missing ancestors and cyclic metadata never lose conversations", () => {
  const rows = [session("one", "child", "/a"), session("two", "unknown", "/a")];
  const tasks = new Map<string, Entity>([["child", { id: "child", title: "Child", level: "task", parent_id: "missing" }]]);
  expect(groupLocalChatSessionsByHierarchy(rows, tasks)[1]).toMatchObject({
    ticketId: "missing",
    sessions: [],
    children: [{ ticketId: "child", sessions: [rows[0]] }],
  });

  tasks.set("missing", { id: "missing", title: "Parent", level: "task", parent_id: "child" });
  const flatten = (groups: LocalChatTicketGroup[]): string[] =>
    groups.flatMap((g) => [...flatten(g.children ?? []), ...g.sessions.map((r) => r.id)]);
  expect(flatten(groupLocalChatSessionsByHierarchy(rows, tasks)).sort()).toEqual(["one", "two"]);
});
