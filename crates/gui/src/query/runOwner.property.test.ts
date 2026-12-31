import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { TaskRun } from "../bindings";
import { createMockTask, createMockTaskRun } from "../test/test-utils";
import { required } from "../test/required";
import { testProjectScope } from "../test/projectScope";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";
import { upsertTaskRunInHistoryCache, type TaskRunHistoryData } from "./taskRunHistoryQueries";

const OWNER = { actual_location_id: "location-a", actual_daemon_id: "daemon-a" };
const OTHER_ACCOUNT = { ...testProjectScope, connection_id: "other-connection" };
const STATUSES = ["executing", "waiting", "completed", "failed"] as const;
const historyKey = queryKeys.taskRunHistory.list(testProjectScope, true, "");

const task = createMockTask({ id: "task-1", title: "Ship it", workflow_id: "workflow" });
const at = (revision: number) => new Date(Date.UTC(2026, 10, 15, 6, revision)).toISOString();

/** A run list as it was fetched before the run was placed. */
function seedHistory() {
  const run = createMockTaskRun({ id: "run-1", task_id: task.id, status: "queued", updated_at: at(0) });
  const historyTask = {
    id: task.id, title: task.title, level: task.level, parent_id: null,
    workflow_id: "workflow", workflow_name: null, completed_at: null,
  };
  queryClient.setQueryData<TaskRunHistoryData>(historyKey, {
    pages: [{ entries: [{ task_run: run, task: historyTask }], has_more: false, hidden_completed_count: 0, next: null }],
    pageParams: [null],
  });
}

const cachedRuns = (): TaskRun[] =>
  queryClient.getQueryData<TaskRunHistoryData>(historyKey)?.pages.flatMap((page) => page.entries.map((entry) => entry.task_run)) ?? [];

// Each revision has one server state. Deliveries may repeat, arrive in any
// order, omit the owner, or belong to another account.
test("any delivery order converges on the newest state and the recorded owner", async () => {
  await hegel.testAsync((tc) => {
    queryClient.clear();
    seedHistory();

    const statuses = tc.draw(gs.arrays(gs.sampledFrom(STATUSES), { minSize: 1, maxSize: 6 }));
    const deliveries = tc.draw(gs.arrays(
      gs.record({
        revision: gs.integers({ minValue: 1, maxValue: statuses.length }),
        withOwner: gs.booleans(),
        foreign: gs.booleans(),
      }),
      { minSize: 1, maxSize: 15 }
    ));

    for (const { revision, withOwner, foreign } of deliveries) {
      const run = createMockTaskRun({
        id: "run-1", task_id: task.id, status: required(statuses[revision - 1]), updated_at: at(revision),
        ...(withOwner && OWNER),
        ...(foreign && { status: "stopped", updated_at: at(59), actual_daemon_id: "foreign", actual_location_id: "foreign" }),
      });
      upsertTaskRunInHistoryCache(run, foreign ? OTHER_ACCOUNT : testProjectScope);
    }

    const own = deliveries.filter((delivery) => !delivery.foreign);
    const placed = own.some((delivery) => delivery.withOwner);
    const newest = Math.max(0, ...own.map((delivery) => delivery.revision));
    const status = ["queued", ...statuses][newest];

    expect(cachedRuns()).toEqual([
      expect.objectContaining({ status, updated_at: at(newest), ...(placed && OWNER) }),
    ]);
    if (!placed) expect(cachedRuns()[0]).not.toHaveProperty("actual_daemon_id");

    // Realtime rows never carry the owner, so an unplaced executing run must
    // leave the list due for a refetch.
    if (status === "executing" && !placed)
      expect(queryClient.getQueryState(historyKey)?.isInvalidated).toBe(true);
    return Promise.resolve();
  }, { testCases: 200 });
});
