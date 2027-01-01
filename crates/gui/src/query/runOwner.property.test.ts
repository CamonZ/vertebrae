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
/** What one delivery may say of the owner, which never changes once recorded. */
const KNOWN = [
  {},
  OWNER,
  { actual_location_id: OWNER.actual_location_id },
  { actual_daemon_id: OWNER.actual_daemon_id },
];
const STATUSES = ["executing", "waiting", "stopping", "stopped", "completed", "failed"] as const;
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
        owner: gs.sampledFrom(KNOWN),
        foreign: gs.booleans(),
      }),
      { minSize: 1, maxSize: 15 }
    ));

    for (const { revision, owner, foreign } of deliveries) {
      const run = createMockTaskRun({
        id: "run-1", task_id: task.id, status: required(statuses[revision - 1]), updated_at: at(revision),
        ...owner,
        ...(foreign && { status: "stopped", updated_at: at(59), actual_daemon_id: "foreign", actual_location_id: "foreign" }),
      });
      upsertTaskRunInHistoryCache(run, foreign ? OTHER_ACCOUNT : testProjectScope);
    }

    const own = deliveries.filter((delivery) => !delivery.foreign);
    const owner = Object.assign({}, ...own.map((delivery) => delivery.owner)) as Partial<typeof OWNER>;
    const placed = Object.keys(owner).length > 0;
    const newest = Math.max(0, ...own.map((delivery) => delivery.revision));
    const status = ["queued", ...statuses][newest];

    expect(cachedRuns()).toEqual([
      expect.objectContaining({ status, updated_at: at(newest), ...owner }),
    ]);
    if (!placed) expect(cachedRuns()[0]).not.toHaveProperty("actual_daemon_id");

    // A list showing a placed run without its owner is due for a refetch.
    if (status !== "queued" && !placed)
      expect(queryClient.getQueryState(historyKey)?.isInvalidated).toBe(true);
    if (own.length === 0)
      expect(queryClient.getQueryState(historyKey)?.isInvalidated).toBe(false);
    return Promise.resolve();
  }, { testCases: 200 });
});
