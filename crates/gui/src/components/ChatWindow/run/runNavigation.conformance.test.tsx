/**
 * Drives a run pane through its own controls while the logs it scrolls to are
 * still loading, and compares what it shows with an oracle that only records
 * where the reader chose to go. Saved traces are checked against
 * RunNavigation.tla.
 */
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { EMPTY_WORKSPACE, isRunPane, type RunChatPane } from "../../../chat/chatWorkspace";
import { runNavigation, type ReadingPosition } from "../../../chat/runNavigation";
import { queryClient } from "../../../query";
import { useChatStore } from "../../../stores/chatStore";
import { deferred } from "../../../test/deferred";
import { saveTrace, type Observation } from "../../../test/modelTrace";
import { required } from "../../../test/required";
import {
  contentTop, evidence, executionOf, HEADING_GAP, headings, installLayout, logPage, MESSAGE_FROM, PAGES, runId, runs,
  scope, viewport, VIEWPORT, visitId, visitNumber, VISITS,
} from "../../../test/runNavigationStage";
import { RunPaneWindow } from "./RunChatPane";

const mocks = vi.hoisted(() => ({
  commands: {
    getRunLogPage: vi.fn(),
    getRunTreePage: vi.fn(),
    getRunExecutionsPage: vi.fn(),
    getStepEvidence: vi.fn(),
    getTaskRuns: vi.fn(),
  },
  connection: new Set<(event: { payload: string }) => void>(),
}));
vi.mock("../../../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../bindings")>();
  return { ...actual, commands: { ...actual.commands, ...mocks.commands } };
});
vi.mock("../../../hooks", () => ({ useTask: () => ({ task: null, isLoading: false, error: null }) }));
vi.mock("../../../hooks/useRetainedEventListener", () => ({ useRetainedEventListener: vi.fn() }));
vi.mock("./RunArtifactsMenu", () => ({ RunArtifactsMenu: () => null }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, handler: (event: { payload: string }) => void) => {
    if (name === "websocket-state-changed") mocks.connection.add(handler);
    return Promise.resolve(() => mocks.connection.delete(handler));
  },
}));

/** Px past a visit's heading, or the tail. */
type Position = "tail" | { visit: number; past: number };

const modelPosition = (position: Position) =>
  position === "tail" ? 0 : position.visit + (position.past > MESSAGE_FROM ? 4 : 0);
const modelReading = (reading: ReadingPosition) =>
  reading.kind === "tail" ? 0 : visitNumber(reading.visitId) + (reading.rowKey === null ? 0 : 4);

type Step =
  | { action: "Go"; run: number; visit: number }
  | { action: "Scroll"; visit: number; past: number }
  | { action: "Back" | "Page" | "Reconnect" };

interface Place { run: number; visit: number }

/** Where the reader chose to be. It knows nothing of requests, anchors or the store. */
class Reader {
  place: Place = { run: 1, visit: 0 };
  here: Position = "tail";
  /** What the pane still has to scroll to, once enough is loaded. */
  owed: Position | null = null;
  left: { place: Place; here: Position }[] = [];
  pages = 0;

  #settle() {
    if (!this.owed) return;
    const needed = this.owed === "tail" ? 0 : PAGES.indexOf(this.owed.visit as 1 | 2 | 4) + 1;
    const isMessage = this.owed !== "tail" && this.owed.past > MESSAGE_FROM;
    const isShown = this.pages >= needed && (isMessage || this.pages > needed || this.pages === PAGES.length);
    if (this.owed !== "tail" && !isShown) return;
    this.here = this.owed;
    this.owed = null;
  }

  #show(place: Place, owed: Position | null) {
    if (place.run !== this.place.run) {
      this.pages = 0;
      this.here = "tail";
    }
    this.place = place;
    this.owed = owed;
    this.#settle();
  }

  take(step: Step) {
    if (step.action === "Go") {
      this.left.push({ place: this.place, here: this.here });
      const hasLogs = PAGES.some((visit) => visit === step.visit);
      this.#show(step, hasLogs ? { visit: step.visit, past: -HEADING_GAP } : null);
    } else if (step.action === "Back") {
      const { place, here } = required(this.left.pop());
      this.#show(place, here);
    } else if (step.action === "Scroll") {
      this.here = { visit: step.visit, past: step.past };
      this.owed = null;
    } else if (step.action === "Page") {
      this.pages += 1;
      this.#settle();
    }
  }
}

const settle = () => act(() => vi.advanceTimersByTimeAsync(300));

function Pane() {
  const pane = useChatStore(({ paneLayout }) => paneLayout.order.find(isRunPane));
  return pane ? <RunPaneWindow pane={pane} focusPane={vi.fn()} closeChatPanel={vi.fn()} /> : null;
}

class World {
  reader = new Reader();
  trace: Observation[] = [];
  #request: { run: number; page: number; reply: ReturnType<typeof deferred<unknown>> } | null = null;

  async open() {
    mocks.commands.getRunLogPage.mockImplementation((id: string, before: string | null) => {
      const reply = deferred<unknown>();
      this.#request = { run: Number(id.at(-1)), page: Number(before ?? 0), reply };
      return reply.promise;
    });
    useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: EMPTY_WORKSPACE, panelOpen: true });
    useChatStore.getState().openRunPane({ taskId: "task-1", runId: runId(1), scope }, { showSteps: true });
    render(<Pane />);
    await settle();
    this.trace.push({ state: this.observe() });
  }

  get pane(): RunChatPane {
    return required(useChatStore.getState().paneLayout.order.find(isRunPane));
  }

  get isLoading() { return this.#request !== null; }

  /** Everything the reader could do next. */
  steps(): Step["action"][] {
    return [
      "Go",
      ...(this.reader.left.length > 0 ? (["Back"] as const) : []),
      ...(this.isLoading ? (["Page", "Page"] as const) : (["Reconnect"] as const)),
      ...(this.reader.pages > 0 ? (["Scroll"] as const) : []),
    ];
  }

  /** Places a control on screen leads to. */
  places(): Place[] {
    const { run, visit } = this.reader.place;
    const other = { run: 3 - run, visit: 0 };
    return [
      ...VISITS.map((next) => ({ run, visit: next === visit ? 0 : next })),
      other,
      ...(run === 2 ? [{ run: 1, visit: 2 }] : []),
    ];
  }

  async take(step: Step) {
    if (step.action === "Go") this.#go(step);
    else if (step.action === "Back") fireEvent.click(screen.getByTestId("run-pane-back"));
    else if (step.action === "Scroll") this.#scroll(step.visit, step.past);
    else if (step.action === "Page") await this.#answer();
    else {
      act(() => { for (const connected of mocks.connection) connected({ payload: "connected" }); });
      await settle();
      await this.#answer();
    }
    await settle();

    this.reader.take(step);
    this.trace.push({ action: step.action, ...this.#params(step), state: this.observe() });
    this.check();
  }

  #params(step: Step) {
    if (step.action === "Go") return { params: [step.run, step.visit] };
    return step.action === "Scroll" ? { params: [modelPosition(step)] } : {};
  }

  #go({ run, visit }: Place) {
    const { place } = this.reader;
    const panel = within(screen.getByTestId("run-steps"));
    const related = panel.queryAllByTestId("run-steps-related-run");

    if (run === place.run) {
      fireEvent.click(required(panel.getAllByTestId("run-steps-visit")[(visit || place.visit) - 1]));
    } else if (related.length > 0 && (visit > 0 || run === 2)) {
      fireEvent.click(required(related[0]));
    } else {
      fireEvent.click(panel.getByTestId("run-steps-runs"));
      fireEvent.click(screen.getByRole("menuitemcheckbox", { name: new RegExp(`^${runId(run)}`) }));
    }
  }

  #scroll(visit: number, past: number) {
    const heading = required(headings().find((row) => visitNumber(row.dataset.threadId) === visit));
    fireEvent.wheel(viewport());
    viewport().scrollTop = contentTop(heading) + past;
    fireEvent.scroll(viewport());
  }

  async #answer() {
    const { run, page, reply } = required(this.#request);
    this.#request = null;
    await act(async () => {
      reply.resolve({ status: "ok", data: logPage(run, page) });
      await reply.promise;
    });
  }

  position(): Position {
    const view = viewport();
    if (view.scrollHeight - view.scrollTop - VIEWPORT < 48) return "tail";

    const heading = required(headings().filter((row) => contentTop(row) - view.scrollTop <= HEADING_GAP).at(-1));
    return { visit: visitNumber(heading.dataset.threadId), past: view.scrollTop - contentTop(heading) };
  }

  observe() {
    const rows = within(screen.getByTestId("run-steps")).getAllByTestId("run-steps-visit");
    return {
      run: visitNumber(screen.getByTestId("run-pane").dataset.runId),
      visit: rows.findIndex((row) => row.getAttribute("aria-current") === "true") + 1,
      at: modelPosition(this.position()),
      trail: runNavigation(this.pane).trail.map(({ place, reading }) => [
        visitNumber(place.runId), visitNumber(place.visitId), modelReading(reading),
      ]),
      low: visitNumber(headings().at(0)?.dataset.threadId) || 5,
      reading: this.isLoading,
    };
  }

  check() {
    const { place, here, left } = this.reader;
    const shown = this.observe();
    const { visitId: selected } = runNavigation(this.pane);

    expect({ run: shown.run, visit: shown.visit }).toEqual({ run: place.run, visit: place.visit });
    expect(selected).toBe(place.visit === 0 ? null : visitId(place.run, place.visit));
    expect(runNavigation(this.pane).trail.map((stop) => stop.place)).toEqual(
      left.map(({ place: { run, visit } }) => ({
        taskId: "task-1", runId: runId(run), visitId: visit === 0 ? null : visitId(run, visit),
      }))
    );
    expect(screen.queryByTestId("run-pane-back") !== null).toBe(left.length > 0);
    expect(this.position()).toEqual(here);
  }
}

beforeEach(() => {
  vi.useFakeTimers();
  installLayout();
  mocks.commands.getTaskRuns.mockResolvedValue({ status: "ok", data: runs });
  mocks.commands.getRunTreePage.mockResolvedValue({ status: "ok", data: { runs: [...runs].reverse(), next_cursor: null } });
  mocks.commands.getRunExecutionsPage.mockImplementation((id: string) => {
    const run = Number(id.at(-1));
    const executions = [...VISITS].reverse().map((visit) => executionOf(run, visit));
    return Promise.resolve({ status: "ok", data: { run: runs[run - 1], executions, next_cursor: null } });
  });
  mocks.commands.getStepEvidence.mockImplementation((_run: string, id: string) =>
    Promise.resolve({ status: "ok", data: evidence(id) })
  );
});

function closeWorld() {
  cleanup();
  mocks.connection.clear();
  queryClient.clear();
}

afterEach(() => {
  closeWorld();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const go = (run: number, visit: number): Step => ({ action: "Go", run, visit });
const scroll = (visit: number, past: number): Step => ({ action: "Scroll", visit, past });
const page: Step = { action: "Page" };
const back: Step = { action: "Back" };
const reconnect: Step = { action: "Reconnect" };

const SCENARIOS: Record<string, Step[]> = {
  "back-restores-offsets": [
    page, scroll(4, 230), go(1, 1), page, page, scroll(1, 420), go(1, 3), go(1, 2), back, back, back,
  ],
  "parent-and-child-run": [
    page, go(1, 2), page, page, go(2, 0), page, go(1, 2), page, page, page, back, page, back, page, page, page,
  ],
  "a-later-choice-drops-an-earlier-jump": [go(1, 1), page, go(1, 4), go(1, 0), page, back, go(2, 0), page],
  "reading-by-hand-cancels-a-jump": [page, go(1, 1), scroll(4, 300), page],
  "reconnect-keeps-the-place": [page, go(1, 2), page, page, scroll(2, 310), reconnect, back, reconnect],
};

it.each(Object.entries(SCENARIOS))("shows the chosen visit and place: %s", async (name, steps) => {
  const world = new World();
  await world.open();
  for (const step of steps) await world.take(step);
  saveTrace("RunNavigation", name, world.trace);
});

it("follows any path through runs, visits and slow logs", async () => {
  await hegel.testAsync(async (tc) => {
    const world = new World();
    try {
      await world.open();
      const count = tc.draw(gs.integers({ minValue: 3, maxValue: 14 }));
      for (let index = 0; index < count; index += 1) {
        const action = tc.draw(gs.sampledFrom(world.steps()));
        if (action === "Go") await world.take({ action, ...tc.draw(gs.sampledFrom(world.places())) });
        else if (action === "Scroll") {
          const visit = tc.draw(gs.sampledFrom(PAGES.slice(0, world.reader.pages)));
          const past = tc.draw(gs.sampledFrom([-10, 0, 90, 140, 160, 300, 440]));
          await world.take({ action, visit, past });
        } else await world.take({ action });
      }
    } finally {
      closeWorld();
    }
  }, { testCases: 300 });
}, 60_000);
