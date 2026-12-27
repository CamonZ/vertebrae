import type { ReactElement } from "react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { beforeEach, describe, expect, test, vi } from "vitest";
import type { Task } from "../../bindings";
import { TasksPage } from "../../pages/TasksPage";
import { useUIStore } from "../../stores/uiStore";
import { required } from "../../test/required";
import { cleanup, createMockTask, createMockWorkflow, fireEvent, render, screen, within } from "../../test/test-utils";
import { NO_FACTORY_SCOPE } from "../../utils/workflowFactory";
import { KanbanBoard } from "../KanbanBoard";
import { CommandPalette } from "./CommandPalette";
import { labelMatchesQuery, matchesQuery, type PaletteItem } from "./paletteModel";

let tasks: Task[] = [];
const workflows = [createMockWorkflow({ id: "wf-1", kanban_column: "Column" })];

vi.mock("../../hooks/useTasks", () => ({
  useTasks: () => ({ tasks, isLoading: false, error: null, refetch: vi.fn() }),
}));
vi.mock("../../hooks/useWorkflows", () => ({
  useWorkflows: () => ({ workflows, isLoading: false, error: null, refetch: vi.fn() }),
}));
vi.mock("../../hooks/useWorkflowTransitions", () => ({
  useWorkflowTransitions: () => ({ transitions: [], isLoading: false, error: null, refetch: vi.fn() }),
}));

/** Replays the same cases on every run; change it locally to explore others. */
const SEED = 0x3c162863;
const ALL_SCOPE_CAP = 8;

const TITLE_WORDS = ["Palette", "search", "GUI", "Éclair", "re-open", "(draft)", "c++"];
const DESCRIPTION_WORDS = ["needle", "Hearth", "chrome", "search", "a.b", "[x]"];
const TAGS = ["design", "GUI", "needle"];
/** Two short IDs, so most generated sets hold tasks that share one. */
const SHORT_IDS = ["df875b15", "df875c22"];
/** In no word, tag, level, key or ID above. */
const ABSENT = "zzz";

const phrase = (words: string[], minSize: number) =>
  gs.arrays(gs.sampledFrom(words), { minSize, maxSize: 3 }).map((drawn) => drawn.join(" "));

function drawTasks(tc: hegel.TestCase, maxSize: number): Task[] {
  const size = tc.draw(gs.integers({ minValue: 1, maxValue: maxSize }));

  return Array.from({ length: size }, (_, index) =>
    createMockTask({
      id: `${tc.draw(gs.sampledFrom(SHORT_IDS))}-de5c-47b4-9d13-${String(index).padStart(12, "0")}`,
      key: tc.draw(gs.booleans()) ? `VTB-${String(index)}` : null,
      title: tc.draw(phrase(TITLE_WORDS, 1)),
      description: tc.draw(gs.optional(phrase(DESCRIPTION_WORDS, 1))),
      level: tc.draw(gs.sampledFrom(["epic", "ticket", "task"] as const)),
      tags: tc.draw(gs.arrays(gs.sampledFrom(TAGS), { maxSize: 2, unique: true })),
      workflow_id: "wf-1",
    })
  );
}

function drawPart(tc: hegel.TestCase, word: string): string {
  const start = tc.draw(gs.integers({ minValue: 0, maxValue: word.length - 1 }));
  const end = tc.draw(gs.integers({ minValue: start + 1, maxValue: word.length }));
  return word.slice(start, end);
}

/** Any case, any run of whitespace between and around the tokens. */
function drawTyped(tc: hegel.TestCase, tokens: string[]): string {
  const space = gs.sampledFrom([" ", "   ", "\t", "\u00a0 "]);
  const cased = tokens.map((token) => tc.draw(gs.sampledFrom([token, token.toUpperCase(), token.toLowerCase()])));
  const padding = () => (tc.draw(gs.booleans()) ? tc.draw(space) : "");

  return cased.reduce((typed, token) => typed + token + tc.draw(space), padding()).trimEnd() + padding();
}

const wordsOf = (text: string | null | undefined) => (text ?? "").split(" ").filter(Boolean);

const SEARCHED_BY = ["title", "description", "id", "prefix", "mixed", "blank"] as const;

interface Search {
  query: string;
  target: Task;
  spoiled: boolean;
}

/** A query aimed at one task by a field a user would search, sometimes spoiled by an absent word. */
function drawSearch(tc: hegel.TestCase, by: (typeof SEARCHED_BY)[number]): Search {
  const target = tc.draw(gs.sampledFrom(tasks));
  const prefix = target.id.slice(0, tc.draw(gs.sampledFrom([4, 8, 13])));
  const partsOf = (text: string | null | undefined) => wordsOf(text).map((word) => drawPart(tc, word));
  const tokens = {
    title: () => wordsOf(target.title),
    description: () => wordsOf(target.description),
    id: () => [target.id],
    prefix: () => [prefix],
    mixed: () => [...partsOf(target.description), prefix, ...partsOf(target.title), ...(target.tags ?? [])],
    blank: () => [],
  }[by]();
  const spoiled = tc.draw(gs.integers({ minValue: 0, maxValue: 4 })) === 0;

  return { query: drawTyped(tc, spoiled ? [...tokens, ABSENT] : tokens), target, spoiled };
}

/** One search of every kind, then one more whose result is opened. */
function drawSearches(tc: hegel.TestCase): Search[] {
  return [...SEARCHED_BY, tc.draw(gs.sampledFrom(SEARCHED_BY))].map((by) => drawSearch(tc, by));
}

/**
 * The search rule restated without the model: each typed word occurs, in any
 * case, inside one field. Fields are compared one at a time, never joined.
 */
function occursIn(fields: (string | null | undefined)[], query: string): boolean {
  return (query.match(/\S+/g) ?? []).every((word) => {
    const literal = new RegExp(word.replace(/[^\p{L}\p{N}]/gu, "\\$&"), "i");
    return fields.some((field) => literal.test(field ?? ""));
  });
}

/** Tasks a query finds, those whose title holds every word first. */
function expectedIds(query: string): string[] {
  const found = tasks.filter((task) =>
    occursIn([task.title, task.description, task.id, task.key, task.level, ...(task.tags ?? [])], query)
  );
  const byTitle = found.filter((task) => occursIn([task.title], query));
  const byOtherFields = found.filter((task) => !byTitle.includes(task));

  return [...byTitle, ...byOtherFields].map((task) => task.id);
}

function listedTasks(): HTMLElement[] {
  const group = screen.queryByRole("group", { name: "Tasks" });
  return group ? within(group).getAllByRole("option") : [];
}

const idsOf = (rows: HTMLElement[]) => rows.map((row) => row.id.replace("palette-option-task-", ""));

function search(query: string): string[] {
  fireEvent.change(screen.getByRole("combobox"), { target: { value: query } });
  return idsOf(listedTasks());
}

function expectOpened(taskId: string) {
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(useUIStore.getState().project.selection).toEqual({
    type: "task",
    taskId,
    target: { kind: "selected" },
  });
}

const SURFACES: { name: string; path: string; button: string; page: ReactElement }[] = [
  { name: "Tasks", path: "/tasks", button: "task-search-button", page: <TasksPage /> },
  {
    name: "Board",
    path: "/design",
    button: "board-task-search-button",
    page: <KanbanBoard factoryName={NO_FACTORY_SCOPE} />,
  },
];

function resetUi() {
  cleanup();
  useUIStore.getState().closePalette();
  useUIStore.getState().resetEntityPanel();
}

/** Launches from the surface's own button, searches, and opens a result of the last query. */
function searchFrom({ path, button, page }: (typeof SURFACES)[number], queries: string[], pick: number): string[][] {
  resetUi();
  window.history.pushState({}, "", path);
  render(
    <>
      {page}
      <CommandPalette />
    </>
  );
  fireEvent.click(screen.getByTestId(button));
  expect(screen.getByRole("tab", { name: "Tasks" })).toHaveAttribute("aria-selected", "true");

  const results = queries.map(search);
  const listed = required(results.at(-1));

  if (listed.length === 0) {
    expect(within(screen.getByRole("dialog")).getByRole("status")).toHaveTextContent("No matches");
    return results;
  }

  const index = pick % listed.length;
  const input = screen.getByRole("combobox");
  for (let step = 0; step < index; step++) fireEvent.keyDown(input, { key: "ArrowDown" });
  fireEvent.keyDown(input, { key: "Enter" });
  expectOpened(required(listed[index]));

  return results;
}

function expectSameResultsEverywhere(queries: string[], expected: string[][], pick: number) {
  for (const surface of SURFACES) {
    expect({ surface: surface.name, results: searchFrom(surface, queries, pick) }).toEqual({
      surface: surface.name,
      results: expected,
    });
  }
}

beforeEach(() => {
  tasks = [];
  resetUi();
});

describe("task search in the command palette", () => {
  test("Tasks and Board list exactly the tasks holding every word, title matches first, and open the chosen one", () => {
    hegel.test(
      (tc) => {
        tasks = drawTasks(tc, 5);
        const searches = drawSearches(tc);
        const pick = tc.draw(gs.integers({ minValue: 0, maxValue: 4 }));
        const queries = searches.map(({ query }) => query);
        const expected = queries.map(expectedIds);

        // Each query was built from its target, so the oracle cannot pass by finding nothing.
        expect(expected.map((ids, index) => ids.includes(required(searches[index]).target.id))).toEqual(
          searches.map(({ spoiled }) => !spoiled)
        );
        expectSameResultsEverywhere(queries, expected, pick);
      },
      { seed: SEED, testCases: 20 }
    );
  }, 60_000);

  test("⌘K without a scope lists the first eight of the same tasks and opens a clicked one", () => {
    hegel.test(
      (tc) => {
        resetUi();
        tasks = drawTasks(tc, 14);
        const queries = drawSearches(tc).map(({ query }) => query);
        const expected = queries.map((query) => expectedIds(query).slice(0, ALL_SCOPE_CAP));

        render(<CommandPalette />);
        fireEvent.keyDown(window, { key: "k", metaKey: true });

        expect(queries.map(search)).toEqual(expected);
        const rows = listedTasks();
        if (rows.length === 0) return;
        const chosen = tc.draw(gs.integers({ minValue: 0, maxValue: rows.length - 1 }));
        fireEvent.click(required(rows[chosen]));
        expectOpened(required(expected.at(-1)?.[chosen]));
      },
      { seed: SEED, testCases: 30 }
    );
  }, 60_000);

  test("regression: a shared short ID finds both tasks until a description word in another case narrows it", () => {
    const [first, second] = ["000000000001", "000000000002"].map((end) => `df875b15-de5c-47b4-9d13-${end}`) as [
      string,
      string,
    ];
    tasks = [
      createMockTask({ id: first, title: "GUI clean-up pass", description: "Hearth chrome reduction" }),
      createMockTask({ id: second, title: "Unrelated chore", description: null }),
    ];

    expectSameResultsEverywhere(
      ["  DF875B15\t", second.toUpperCase(), "df875b15   hearth"],
      [[first, second], [second], [first]],
      0
    );
  });
});

test("a palette item matches on its label, hint, detail, key and keywords, and ranks on its label alone", () => {
  // Distinct words per field: a field left out of the search cannot hide behind another.
  const fields = { label: "Refine Chip", hint: "Epic", detail: "abcd1234", key: "⌘O", keywords: "Font size" };

  hegel.test(
    (tc) => {
      const has = (value: string) => (tc.draw(gs.booleans()) ? value : undefined);
      const hint = has(fields.hint);
      const detail = has(fields.detail);
      const key = has(fields.key);
      const keywords = has(fields.keywords);
      const item: PaletteItem = {
        id: "item",
        scope: "actions",
        label: fields.label,
        ...(hint && { hint }),
        ...(detail && { detail }),
        ...(keywords && { keywords }),
        access: key ? { key } : "palette-only",
        run: () => undefined,
      };
      const words = Object.values(fields).flatMap(wordsOf);
      const tokens = tc
        .draw(gs.arrays(gs.sampledFrom([...words, ABSENT, "palette-only"]), { maxSize: 3 }))
        .map((word) => drawPart(tc, word));
      const query = drawTyped(tc, tokens);

      expect(matchesQuery(item, query)).toBe(occursIn([fields.label, hint, detail, key, keywords], query));
      expect(labelMatchesQuery(item, query)).toBe(query.trim() !== "" && occursIn([fields.label], query));
    },
    { seed: SEED, testCases: 300 }
  );
});
