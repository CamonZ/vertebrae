/** Two runs of one task, their paged logs, and a layout for the pane that shows them. */
import { screen } from "@testing-library/react";
import { vi } from "vitest";
import type { RunExecution, RunLogPage, StepEvidence, TaskRun } from "../bindings";
import { required } from "./required";
import { createMockStepExecution, createMockTaskRun } from "./test-utils";

export const scope = { connection_id: "local", project_id: "project-1" };
const AT = "2027-01-01T00:00:00Z";
const MESSAGES = 3;
/** Visits whose logs each page holds, newest first. Visit 3 decides a route and writes none. */
export const PAGES = [4, 2, 1] as const;
export const VISITS = [1, 2, 3, 4] as const;
const STEPS = ["build", "review", "route", "build"] as const;

export const runId = (run: number) => `run-${String(run)}`;
export const visitId = (run: number, visit: number) => `${runId(run)}-visit-${String(visit)}`;
export const visitNumber = (id: string | null | undefined) => (id ? Number(id.at(-1)) : 0);

export const runs: TaskRun[] = [1, 2].map((run) =>
  createMockTaskRun({
    id: runId(run),
    status: "completed",
    started_at: `2027-01-01T0${String(run)}:00:00Z`,
    // Visit 2 of the first run started the second.
    ...(run === 2
      ? { parent_task_run_id: runId(1), root_task_run_id: runId(1), triggered_by_step_execution_id: visitId(1, 2) }
      : {}),
  })
);

export const executionOf = (run: number, visit: number): RunExecution => ({
  id: visitId(run, visit), task_id: "task-1", task_run_id: runId(run), workflow_id: null, step_id: null,
  step_name: required(STEPS[visit - 1]), step_type: visit === 3 ? "route" : "llm_inference",
  status: "completed", attempt: 1, retry_of_execution_id: null, model: null, model_provider: null,
  harness: null, duration_ms: 1000, inserted_at: AT, updated_at: AT,
});

export function logPage(run: number, index: number): RunLogPage {
  const visit = required(PAGES[index]);
  const id = visitId(run, visit);
  const isLast = index === PAGES.length - 1;

  return {
    task_run: required(runs[run - 1]),
    has_more: !isLast,
    next_cursor: isLast ? null : String(index + 1),
    entries: Array.from({ length: MESSAGES }, (_, at) => MESSAGES - at).map((message) => {
      const item = `${id}-message-${String(message)}`;
      const at = `2027-01-01T00:0${String(visit)}:0${String(message)}Z`;
      const content = JSON.stringify({
        version: 1, event_id: item, stream_id: id, sequence: message, correlation: { item_id: item },
        timestamp: at, semantics: "snapshot", type: "text", data: { text: item },
      });
      return {
        step_execution: createMockStepExecution({
          id, task_run_id: runId(run), step_name: required(STEPS[visit - 1]), status: "completed",
          started_at: `2027-01-01T00:0${String(visit)}:00Z`,
        }),
        session_log: {
          id: item, step_execution_id: id, content, format: "harness", oversized: false,
          content_bytes: content.length, logical_key: `harness:${item}`, item_started_at: null,
          inserted_at: at, updated_at: at,
        },
      };
    }),
  };
}

export const evidence = (id: string): StepEvidence => ({
  execution: executionOf(Number(id.at(4)), visitNumber(id)), redacted: false,
  config: { state: "not_recorded" }, prompt: { state: "not_recorded" }, session: { state: "not_recorded" },
  native_session_id: { state: "not_recorded" }, routing: { state: "not_applicable" },
  source_revision: { state: "not_recorded" }, artifacts: { state: "not_recorded" },
});

/* Layout: 200px above the first heading, then 1000px per visit with a message
   every 300px, in a 500px viewport. */
const TOP = 200;
const VISIT = 1000;
export const VIEWPORT = 500;
export const HEADING_GAP = 16;
/** Further into a visit than this, its first message is nearer the top than its heading. */
export const MESSAGE_FROM = 150;

export const viewport = () => screen.getByTestId("run-pane-scroll");
export const headings = () => [...viewport().querySelectorAll<HTMLElement>("[data-thread-id]")];
const contentHeight = () => TOP + VISIT * headings().length;

export function contentTop(row: HTMLElement) {
  const section = headings().filter(
    (heading) => heading === row || heading.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING
  ).length;
  const heading = TOP + VISIT * (section - 1);
  const message = Number(/message-(\d)/.exec(row.dataset.historyKey ?? "")?.[1] ?? 0);
  return heading + 300 * message;
}

/** Gives the rendered rows the positions above. */
export function installLayout() {
  let top = 0;
  const isViewport = (element: Element) => element.getAttribute("data-testid") === "run-pane-scroll";
  const clamp = (value: number) => Math.max(0, Math.min(value, contentHeight() - VIEWPORT));

  vi.spyOn(Element.prototype, "scrollTop", "get").mockImplementation(function (this: Element) {
    return isViewport(this) ? clamp(top) : 0;
  });
  vi.spyOn(Element.prototype, "scrollTop", "set").mockImplementation(function (this: Element, value: number) {
    if (isViewport(this)) top = clamp(value);
  });
  vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(function (this: Element) {
    return isViewport(this) ? contentHeight() : 0;
  });
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(VIEWPORT);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const isRow = this instanceof HTMLElement && (this.dataset.threadId ?? this.dataset.historyKey);
    return new DOMRect(0, isRow ? contentTop(this) - clamp(top) : 0, 800, isViewport(this) ? VIEWPORT : 20);
  });
  document.elementFromPoint = () => null;
  Element.prototype.scrollIntoView = vi.fn();
}
