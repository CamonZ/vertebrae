import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { LocalChatRunRow, LocalChatSessionGroup } from "../../utils/localChatSessionGroups";
import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";
import { initializeProjectScope } from "../../stores/projectSelection";
import { StatefulMiniPanel } from "../../test/miniPanel";
import { createMockTask, createMockTaskRun } from "../../test/test-utils";
import type { HistoryRuns } from "../../hooks/useHistoryRuns";

const { runsOf } = vi.hoisted(() => ({
  runsOf: new Map<string, Partial<HistoryRuns>>(),
}));

vi.mock("../../hooks/useHistoryRuns", () => ({
  useHistoryRuns: ({ scope }: { scope: { project_id: string } | null }) => ({
    rows: [],
    tasksById: new Map(),
    hiddenCompletedCount: 0,
    isLoading: false,
    isError: false,
    isFetching: false,
    hasMore: false,
    loadingMore: false,
    ...runsOf.get(scope?.project_id ?? ""),
  }),
}));

Element.prototype.scrollIntoView = vi.fn();

const NAMES = ["alpha", "bravo", "charlie"];

const chat = (id: string): LocalChatSessionSummary => ({
  id,
  label: id,
  title: id,
  harness: "claude",
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
  projectPath: null,
  providerResumeId: null,
  messageCount: 1,
  lifecycle: "idle",
});

const group = (name: string, chats: string[]): LocalChatSessionGroup => ({
  id: name,
  label: name,
  projectId: name,
  projectPath: `/work/${name}`,
  isCurrentProject: name === NAMES[0],
  isFallback: false,
  sessions: chats.map(chat),
});

function run(taskId: string): Partial<HistoryRuns> {
  const row: LocalChatRunRow = {
    id: `run-${taskId}`,
    taskId,
    run: createMockTaskRun({ id: `run-${taskId}`, task_id: taskId }),
    label: "Delivery run",
    updatedAt: "2026-01-02T00:00:00Z",
    completed: false,
  };

  return { rows: [row], tasksById: new Map([[taskId, createMockTask({ id: taskId, title: taskId })]]) };
}

function renderPanel(projects: LocalChatSessionGroup[], searchQuery = "") {
  return render(
    <StatefulMiniPanel
      width={272}
      allProjects
      projects={projects}
      activeSessionId=""
      searchQuery={searchQuery}
      onSearchQueryChange={vi.fn()}
      deleteError={null}
      projectWarning={null}
      spawnOutlineBySessionId={new Map()}
      onSelect={vi.fn()}
      onDelete={vi.fn()}
      onSelectRun={vi.fn()}
    />
  );
}

afterEach(() => {
  runsOf.clear();
  initializeProjectScope(null);
});

test("each project with something to show is one named section, and arrow keys cross from one to the next", () => {
  initializeProjectScope({ connection_id: "connection", project_id: "alpha" });

  hegel.test((tc) => {
    runsOf.clear();
    const chatCounts = NAMES.map(() => tc.draw(gs.integers({ minValue: 0, maxValue: 3 })));
    const withRuns = NAMES.filter(() => tc.draw(gs.booleans()));
    for (const name of withRuns) runsOf.set(name, run(`ticket-${name}`));

    const projects = NAMES.map((name, index) =>
      group(name, Array.from({ length: chatCounts[index] ?? 0 }, (_, chatIndex) => `${name}-${String(chatIndex)}`))
    );
    const shown = projects.filter(({ label, sessions }) => sessions.length > 0 || withRuns.includes(label));
    const chatsInOrder = projects.flatMap(({ label, sessions }) =>
      sessions.map(({ id }) => `Open local chat ${id} in ${label}`)
    );

    const view = renderPanel(projects);
    try {
      expect(screen.queryAllByRole("heading", { level: 2 }).map((title) => title.textContent)).toEqual(
        shown.map(({ label }) => label)
      );
      for (const { label, sessions } of shown) {
        const section = within(screen.getByRole("region", { name: label }));
        expect(section.queryAllByRole("button", { name: /^Open local chat/ })).toHaveLength(sessions.length);
      }
      expect(screen.queryByTestId("local-chat-history-empty") !== null).toBe(shown.length === 0);

      const first = screen.queryAllByRole("button", { name: /^Open local chat/ }).at(0);
      if (!first) return;

      first.focus();
      const walked = chatsInOrder.map(() => {
        const label = document.activeElement?.getAttribute("aria-label");
        fireEvent.keyDown(document.activeElement ?? first, { key: "ArrowDown" });
        return label;
      });
      expect(walked).toEqual(chatsInOrder);
    } finally {
      view.unmount();
    }
  }, { testCases: 60 });
}, 60_000);

test("a project whose runs fail to load says so by name and leaves the others alone", () => {
  initializeProjectScope({ connection_id: "connection", project_id: "alpha" });
  const retry = vi.fn();
  runsOf.set("bravo", { isError: true, retry });

  renderPanel([group("alpha", ["one"]), group("bravo", [])]);

  expect(screen.getByRole("alert")).toHaveTextContent("Could not load run history for bravo.");
  expect(screen.getByRole("button", { name: "Open local chat one in alpha" })).toBeInTheDocument();

  fireEvent.click(screen.getByRole("button", { name: "Retry run history" }));
  expect(retry).toHaveBeenCalledOnce();
});
