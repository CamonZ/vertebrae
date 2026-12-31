import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { queryClient } from "../../query/queryClient";
import { initializeProjectScope } from "../../stores/projectSelection";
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
} from "../../test/conversationForest";
import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";
import {
  groupLocalChatSessionsByProject,
  type LocalChatSessionGroup,
} from "../../utils/localChatSessionGroups";
import { LocalChatMiniPanel } from "./LocalChatMiniPanel";
import { useHistorySidebarModel } from "./useHistorySidebarModel";

const { catalog, tasks } = vi.hoisted(() => ({
  catalog: { completedChatIds: [] as string[] },
  tasks: { byId: new Map<string, unknown>() },
}));

/** The daemon's catalog read: completed chats are excluded unless asked for. */
vi.mock("../../bindings", async (original) => {
  const actual = await original<typeof import("../../bindings")>();
  const ok = (data: unknown) => Promise.resolve({ status: "ok", data });

  return {
    ...actual,
    commands: {
      ...actual.commands,
      loadCachedLocalChatProjectExclusions: () => ok(catalog.completedChatIds),
      loadLocalChatProjectHistory: (
        _projectId: string,
        includeCompleted: boolean
      ) =>
        ok({
          sessions: [],
          excludedIds: includeCompleted ? [] : catalog.completedChatIds,
        }),
    },
  };
});

vi.mock("../../query/localChatPersistence", async (original) => ({
  ...(await original<typeof import("../../query/localChatPersistence")>()),
  hydrateLocalChatSessionIndex: () => Promise.resolve(),
}));

vi.mock("../../hooks/useHistoryRuns", () => ({
  useHistoryRuns: () => ({
    rows: [],
    tasksById: tasks.byId,
    hiddenCompletedCount: 0,
    isLoading: false,
    isError: false,
  }),
}));

const NO_OUTLINES = new Map();
const NO_SESSIONS: string[] = [];

function Sidebar({ projects }: { projects: LocalChatSessionGroup[] }) {
  const sidebar = useHistorySidebarModel({
    visible: true,
    projects,
    sessionList: NO_SESSIONS,
    spawnOutlineToken: "",
    discoveredChildOutlines: NO_OUTLINES,
    sessionQuery: "",
  });

  return (
    <LocalChatMiniPanel
      width={320}
      projects={sidebar.visibleHistoryProjects}
      activeSessionId=""
      searchQuery=""
      onSearchQueryChange={vi.fn()}
      deleteError={null}
      projectWarning={null}
      completedSessionIds={sidebar.completedHistoryIds}
      hiddenCompletedCount={sidebar.hiddenCompletedCount}
      showCompleted={sidebar.showCompletedHistory}
      onShowCompletedChange={sidebar.setShowCompletedHistory}
      runLocation={sidebar.runLocation}
      onRunLocationChange={sidebar.setRunLocation}
      spawnOutlineBySessionId={sidebar.spawnOutlineBySessionId}
      onSelect={vi.fn()}
      onDelete={vi.fn()}
    />
  );
}

const GROUP = ".hc-mini-history-group";

function expandAll() {
  for (;;) {
    const collapsed = document.querySelector(
      ".hc-mini-history-ticket-toggle[aria-expanded=false]"
    );
    if (!collapsed) return;
    fireEvent.click(collapsed);
  }
}

const entityOf = (group: Element) =>
  group
    .querySelector(":scope > h3 > button")
    ?.getAttribute("title")
    ?.split(" · ")
    .at(-1) ?? UNLINKED;

function shownBranches(): Branch[] {
  expandAll();

  return [...document.querySelectorAll(GROUP)].map((group) => {
    const path: string[] = [];
    for (
      let node: Element | null = group;
      node;
      node = node.parentElement?.closest(GROUP) ?? null
    )
      path.unshift(entityOf(node));

    const items = [
      ...group.querySelectorAll<HTMLElement>("[data-history-session]"),
    ]
      .filter((row) => row.closest(GROUP) === group)
      .map((row) => row.dataset.historySession ?? "");

    return { path, items };
  });
}

const shownChats = () =>
  [...document.querySelectorAll<HTMLElement>("[data-history-session]")].map(
    (row) => row.dataset.historySession ?? ""
  );

async function expectListed(
  chats: LocalChatSessionSummary[],
  entities: Map<string, Entity>
): Promise<Branch[]> {
  const items = chats.map(chatItem);
  const expected = expectedBranches(items, entities);
  await waitFor(() => {
    expect(sortBranches(shownBranches())).toEqual(expected);
  });
  expect(parentsBeforeChildren(shownChats(), items, entities)).toEqual([]);

  return shownBranches();
}

function toggleCompleted() {
  fireEvent.click(screen.getByTestId("local-chat-filters"));
  fireEvent.click(screen.getByTestId("local-chat-show-completed"));
}

afterEach(() => {
  queryClient.clear();
  initializeProjectScope(null);
});

test("showing completed chats adds them without moving any other chat, and hiding them restores the list", async () => {
  initializeProjectScope({ connection_id: "connection", project_id: "alpha" });

  await hegel.testAsync(
    async (tc) => {
      const entities = drawForest(tc, 8);
      const completedEntities = new Set(
        tc.draw(
          gs.arrays(gs.sampledFrom([...entities.keys()]), { unique: true })
        )
      );
      const chats = drawChats(tc, entities, ["/alpha"], 12);
      const active = chats.filter(
        (chat) => !completedEntities.has(chatItem(chat).entityId ?? "")
      );

      queryClient.clear();
      tasks.byId = entities;
      catalog.completedChatIds = chats
        .filter((chat) => !active.includes(chat))
        .map(({ id }) => id);
      const projects = groupLocalChatSessionsByProject(
        chats,
        [{ slug: "alpha", project_id: "alpha", path: "/alpha" }],
        "/alpha",
        true
      );

      const view = render(<Sidebar projects={projects} />);
      try {
        const before = await expectListed(active, entities);

        toggleCompleted();
        const all = await expectListed(chats, entities);
        const branchByPath = new Map(
          all.map(({ path, items }) => [JSON.stringify(path), items])
        );
        for (const { path, items } of before) {
          expect(
            branchByPath
              .get(JSON.stringify(path))
              ?.filter((id) => active.some((chat) => chat.id === id))
          ).toEqual(items);
        }

        toggleCompleted();
        await expectListed(active, entities);
        expect(shownBranches()).toEqual(before);
      } finally {
        view.unmount();
      }
    },
    { testCases: 60 }
  );
}, 60_000);
