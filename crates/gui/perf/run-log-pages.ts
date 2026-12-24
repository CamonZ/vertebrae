// Run with bun perf/run-log-pages.ts. Measure the page model in isolation,
// excluding WebView layout and the backend fixture from the retained heap.
import { heapStats } from "bun:jsc";
import type { RunLogEntry } from "../src/bindings";
import { mergeRunLogPages, projectRunLogs } from "../src/query/runLogPages";

const time = "2026-01-01T00:00:00Z";
function entry(index: number) {
  const id = String(index).padStart(8, "0");
  const execution = String(Math.floor(index / 10)).padStart(8, "0");
  return {
    step_execution: {
      id: execution, task_id: "task", task_run_id: "run", workflow_id: "workflow",
      step_name: "retry", started_at: time, status: "completed",
    },
    session_log: {
      id, step_execution_id: execution, inserted_at: time, updated_at: time,
      content: id.padEnd(512, "."), content_bytes: 512, oversized: false,
      format: "text", logical_key: null, item_started_at: null,
    },
  } satisfies RunLogEntry;
}

function heap() {
  Bun.gc(true);
  return heapStats().heapSize;
}

for (const size of [100, 100_000]) {
  const baseline = heap();
  let rows: RunLogEntry[] = [];
  for (let end = size; end > Math.max(0, size - 5000); end -= 50) {
    const payload = JSON.stringify({
      task_run: { id: "run", task_id: "task", status: "completed" },
      entries: Array.from({ length: 50 }, (_, i) => entry(end - i - 1)),
      next_cursor: String(end - 50).padStart(8, "0"), has_more: end > 50,
    });
    const page = JSON.parse(payload) as { entries: RunLogEntry[] };
    rows = mergeRunLogPages(rows, page.entries.reverse(), true);
    const model = projectRunLogs(rows, new Map(), new Map());
    if ([50, 500, 5000].includes(rows.length)) {
      const retained = heap() - baseline;
      console.log({ size, loaded: rows.length, bytes: Buffer.byteLength(payload),
        retained, executions: model.stepExecutions.length });
    }
  }
}
