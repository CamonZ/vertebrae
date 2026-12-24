import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { createRoot } from "react-dom/client";
import { events, type SessionLog } from "../src/bindings";
import { RunPaneWindow } from "../src/components/ChatWindow/run/RunChatPane";
import { useSessionLogChangeListener } from "../src/hooks/useSessionLogChangeListener";
import { queryClient } from "../src/query/queryClient";
import { initializeProjectScope } from "../src/stores/projectSelection";
import { emit as emitEvent } from "@tauri-apps/api/event";
import "../src/index.css";

const scope = { connection_id: "local", project_id: "fixture" };
const pane = {
  id: "pane",
  kind: "run",
  taskId: "task",
  runId: "run",
  scope,
} as const;
const started_at = "2026-10-27T20:22:39.550Z";
const execution = {
  id: "step",
  task_id: pane.taskId,
  task_run_id: pane.runId,
  step_name: "Replay",
  step_type: "llm_inference",
  status: "in_progress",
  started_at,
};

// Sacrum accepts each event a microsecond apart and stamps it with the
// acceptance time of its item's first event.
const accepted = (sequence: number) =>
  started_at.replace("Z", String(sequence).padStart(3, "0") + "Z");

function log(
  sequence: number,
  type: string,
  data: Record<string, unknown>,
  itemSequence = sequence
): SessionLog {
  const id = String(sequence);
  return {
    id,
    format: "harness",
    created_at: accepted(sequence),
    item_started_at: accepted(itemSequence),
    step_execution_id: execution.id,
    logical_key: "harness:" + id,
    content: JSON.stringify({
      version: 1,
      stream_id: "replay",
      event_id: id,
      sequence,
      semantics: "snapshot",
      timestamp: started_at,
      type,
      data,
    }),
  };
}

const tool_call_id = "exec-da5af6af-b2f4-4d0a-a158-eb7efab7d140";
const command = "/bin/zsh -lc 'echo from-subagent'";
const call = log(3, "tool_call", {
  tool_call_id,
  name: "Bash",
  input: { command, cwd: "/fixture" },
  status: "started",
});
const other = log(4, "tool_call", {
  tool_call_id: "other",
  name: "Search",
  input: { query: "fixture" },
  status: "running",
});
// Between B starting and A's update: usage, background work and an
// uncorrelated event. None of them may split the turn or move A below B.
const usage = log(5, "usage", { turn_delta: { output_tokens: 3 } });
const work = log(6, "background_work", {
  work_id: "fixture-work",
  kind: "shell",
  status: "running",
  description: "Fixture background work",
});
const note = "Uncorrelated note.";
const uncorrelated = log(7, "text", { text: note });
// Interleaved: A's arguments are replaced after B starts, B finishes first.
const updatedCall = log(
  8,
  "tool_call",
  {
    tool_call_id,
    name: "Bash",
    input: { command, cwd: "/fixture/updated" },
    status: "running",
  },
  3
);
const progress = log(
  9,
  "tool_output",
  { tool_call_id, output: "working", status: "running" },
  3
);
const result = log(
  11,
  "tool_output",
  {
    tool_call_id,
    output: "from-subagent\n",
    status: "completed",
    content_semantics: "snapshot",
  },
  3
);
const before = log(2, "text", { text: "Earlier transcript.\n\n".repeat(48) });
const after = log(12, "text", { text: "Later transcript.\n\n".repeat(48) });
let history = [before, call, other, after];

initializeProjectScope(scope);
mockIPC(
  async (command, args) => {
    switch (command) {
      case "get_task":
        return { id: pane.taskId, title: "Execution replay" };
      case "get_run_log_page": {
        await new Promise((resolve) => setTimeout(resolve, 100));
        const older = (args as { before: string | null }).before;
        const rows = older ? history.slice(0, 1) : history;
        return {
          task_run: { id: pane.runId, task_id: pane.taskId, project_id: scope.project_id, started_at, status: "executing" },
          entries: rows.toReversed().map((row) => ({
            step_execution: execution,
            session_log: { ...row, inserted_at: row.created_at, oversized: false },
          })),
          has_more: !older,
          next_cursor: older ? null : "earlier",
        };
      }
      case "analyze_tool_activities":
        return (args as { calls: unknown[] }).calls.map(() => ({
          operations: [],
        }));
      default:
        throw new Error(command);
    }
  },
  { shouldMockEvents: true }
);

function Replay() {
  useSessionLogChangeListener();
  return (
    <RunPaneWindow pane={pane} focusPane={() => {}} closeChatPanel={() => {}} />
  );
}

const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
async function waitFor(check: () => boolean) {
  const start = performance.now();
  while (!check()) {
    if (performance.now() - start > 5000)
      throw new Error(
        "Missing replay milestone: " + document.body.innerText.slice(0, 200)
      );
    await frame();
  }
  await frame();
  await frame();
}

async function verify() {
  createRoot(document.getElementById("root")!).render(
    <QueryClientProvider client={queryClient}>
      <Replay />
    </QueryClientProvider>
  );
  await waitFor(() => !!document.querySelector(".tool-activity-summary"));
  document.querySelector<HTMLButtonElement>(".tool-activity-summary")!.click();
  await waitFor(() => !!document.querySelector(".tool-activity-call-toggle"));
  const anchor = document.querySelector<HTMLButtonElement>(
    ".tool-activity-call-toggle"
  )!;
  anchor.click();
  await waitFor(() => anchor.ariaExpanded === "true");
  await document.fonts.ready;
  const scroll = document.querySelector<HTMLElement>(
    '[data-testid="run-pane-scroll"]'
  )!;
  const offset = () =>
    anchor.getBoundingClientRect().top - scroll.getBoundingClientRect().top;
  scroll.scrollTop += offset() - 64;
  await waitFor(
    () =>
      scroll.scrollTop > 0 &&
      scroll.scrollHeight - scroll.clientHeight - scroll.scrollTop > 48
  );
  const initial = offset();
  const positions: Record<string, number> = {};
  async function check(stage: string, expected: string) {
    await waitFor(
      () =>
        document.querySelector('[aria-label="Raw recorded result"]')
          ?.textContent === expected
    );
    positions[stage] = offset();
    const [first, second] = document.querySelectorAll(".tool-activity-call");
    const noteNode = document.evaluate(
      `//*[contains(text(), "${note}")]`,
      scroll,
      null,
      XPathResult.FIRST_ORDERED_NODE_TYPE,
      null
    ).singleNodeValue;
    if (
      !noteNode ||
      !second ||
      !(
        second.compareDocumentPosition(noteNode) &
        Node.DOCUMENT_POSITION_FOLLOWING
      ) ||
      !first?.contains(anchor) ||
      !second ||
      !first
        .querySelector('[aria-label="Raw arguments"]')
        ?.textContent?.includes("/fixture/updated") ||
      !anchor.isConnected ||
      anchor.ariaExpanded !== "true" ||
      offset() < 0 ||
      offset() > scroll.clientHeight ||
      Math.abs(offset() - initial) > 1
    )
      throw new Error(JSON.stringify({ initial, positions }));
  }
  const emit = (row: SessionLog) =>
    events.sessionLogCreatedEvent.emit({
      scope,
      log_id: row.id!,
      step_execution_id: execution.id,
      session_log: row,
    });
  await emit(usage);
  await emit(work);
  await emit(uncorrelated);
  await emit(updatedCall);
  await emit(progress);
  await check("progress", "working");
  const otherResult = log(
    10,
    "tool_output",
    { tool_call_id: "other", output: "done", status: "completed" },
    4
  );
  await emit(otherResult);
  await emit(result);
  await check("completed", "from-subagent\n");
  // Compacted history has lost A's first event.
  history = [
    before,
    other,
    usage,
    work,
    uncorrelated,
    updatedCall,
    otherResult,
    result,
    after,
  ];
  await emitEvent("websocket-state-changed", "connected");
  await waitFor(() => scroll.innerText.includes("Loading"));
  await waitFor(() => scroll.innerText.includes("Load older logs"));
  await check("reconnect", "from-subagent\n");

  await emitEvent("websocket-state-changed", "connected");
  await waitFor(() => scroll.innerText.includes("Loading"));
  await waitFor(() => scroll.innerText.includes("Load older logs"));
  await check("history", "from-subagent\n");

  const earlier = "Newly loaded earlier prose.";
  history = [log(1, "text", { text: earlier }), ...history];
  scroll.querySelector<HTMLButtonElement>("button")!.click();
  await waitFor(() => scroll.innerText.includes(earlier));
  await check("prepended", "from-subagent\n");
  return {
    initial,
    positions,
    height: scroll.clientHeight,
    content: scroll.scrollHeight,
  };
}

const output = document.querySelector("output")!;
verify()
  .then((report) => {
    output.textContent = "PASS " + JSON.stringify(report);
  })
  .catch((error) => {
    output.textContent = "FAIL " + String(error);
  });
