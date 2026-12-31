import { required } from "../../test/required";
import { StatefulMiniPanel } from "../../test/miniPanel";
import { act, render, waitFor, within } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { Task, TaskRun, TaskRunHistoryEntry } from "../../bindings";
import { commands as commandBindings } from "../../bindings";
import { queryClient, queryKeys, upsertTaskRunInHistoryCache, type TaskRunHistoryData } from "../../query";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import { runStatusLabel } from "../../utils/runState";
import { createMockTask, createMockTaskRun, createMockTaskRunControls } from "../../test/test-utils";

const commands = vi.mocked(commandBindings);
vi.mock("../../bindings", async (orig) => { const a = await orig<typeof import("../../bindings")>(); return { ...a, commands: { ...a.commands, listTasks: vi.fn(), getTaskRunHistory: vi.fn(), getTaskRuns: vi.fn() } }; });
vi.mock("../../hooks", () => ({ useRunTrace: vi.fn() }));

const ACTIVE = ["queued", "executing", "waiting", "stopping"] as const;
const TERMINAL = ["completed", "stopped", "failed"] as const;
const LEVELS = ["epic", "ticket", "task"] as const;
const at = (rev: number) => new Date(Date.UTC(2026, 10, 15, 0, rev)).toISOString();
/** Placed runs; an executing run without an owner is refetched instead. */
const placedRun = (run: Partial<TaskRun>) => createMockTaskRun({ actual_daemon_id: "daemon-a", ...run });
const latestActive = (runs: TaskRun[]) => [...runs].reverse().find((r) => ACTIVE.some((s) => s === r.status));
const entry = (t: Task, task_run: TaskRun): TaskRunHistoryEntry => ({
  task_run, task: { id: t.id, title: t.title, level: t.level, parent_id: t.parent_id ?? null, workflow_id: t.workflow_id ?? null, workflow_name: t.workflow_name ?? null, completed_at: t.completed_at ?? null },
});

test("generated lifecycle sequences keep the latest active run of every open entity available beyond history pages", async () => {
  await hegel.testAsync(async (tc) => {
    queryClient.clear(); commands.listTasks.mockClear(); commands.getTaskRunHistory.mockClear(); commands.getTaskRuns.mockClear();
    const generation = getSelectedProjectScope(), tasksKey = queryKeys.tasks.list(generation, null), historyKey = queryKeys.taskRunHistory.list(generation, false, "entity");
    const entities = LEVELS.map((level, i) => ({
      task: createMockTask({ id: `entity-${String(i)}`, title: `Entity ${level}`, level, parent_id: i ? `entity-${String(i - 1)}` : null, workflow_id: "workflow", workflow_name: "Delivery" }),
      runs: [placedRun({ id: `initial-${String(i)}`, task_id: `entity-${String(i)}`, status: tc.draw(gs.sampledFrom(ACTIVE)), inserted_at: at(i), started_at: at(i), updated_at: at(i) })],
    }));
    const publishTasks = () => queryClient.setQueryData(tasksKey, entities.map((e) => { const active = latestActive(e.runs); return { ...e.task, run_controls: active ? createMockTaskRunControls(active) : null }; }));
    const noise = createMockTask({ id: "noise", title: "Entity noise", workflow_id: "workflow" });
    queryClient.setQueryData<TaskRunHistoryData>(historyKey, {
      pages: [{ entries: Array.from({ length: 3 }, (_, i) => entry(noise, createMockTaskRun({ id: `noise-${String(i)}`, task_id: noise.id, status: "failed", updated_at: at(100 + i) }))), has_more: true, hidden_completed_count: 0, next: { id: "noise-2", updated_at: at(102) } }],
      pageParams: [null],
    });
    publishTasks();

    const onSelectRun = vi.fn();
    const view = render(<StatefulMiniPanel width={272} activeSessionId="" searchQuery="entity" onSearchQueryChange={vi.fn()} projects={[{ id: "project", label: "Project", projectId: "project", projectPath: "/repo", isCurrentProject: true, isFallback: false, sessions: [] }]} deleteError={null} projectWarning={null} spawnOutlineBySessionId={new Map()} onSelect={vi.fn()} onDelete={vi.fn()} onSelectRun={onSelectRun} />);
    const check = async () => {
      const ready = await waitFor(() => {
        const visible = [...view.container.querySelectorAll<HTMLElement>("[data-run-id]")], ids = visible.map((r) => r.dataset.runId);
        expect(new Set(ids).size).toBe(ids.length);
        const selections: { button: HTMLElement; id: string; taskId: string }[] = [];
        for (const e of entities) {
          const active = latestActive(e.runs), own = visible.filter((r) => e.runs.some((run) => run.id === r.dataset.runId));
          if (e.task.completed_at || e.task.archived) { expect(own).toHaveLength(0); }
          else if (active) {
            const row = required(own.find((r) => r.dataset.runId === active.id));
            expect(row).toBeVisible();
            expect(view.getByRole("region", { name: `${e.task.title} conversations` })).toContainElement(row);
            expect(within(row).getByText(runStatusLabel(active.status))).toBeVisible();
            selections.push({ button: within(row).getByRole("button", { name: /Open run/ }), id: active.id, taskId: e.task.id });
          }
        }
        return selections;
      });
      for (const { button, id, taskId } of ready) { button.click(); expect(onSelectRun).toHaveBeenLastCalledWith(expect.objectContaining({ id, taskId })); }
    };
    try {
      await check();
      const actions = tc.draw(gs.arrays(gs.record({ entity: gs.integers({ minValue: 0, maxValue: 2 }), kind: gs.sampledFrom(["start", "status", "complete", "reopen", "archive", "history"] as const), status: gs.sampledFrom([...ACTIVE, ...TERMINAL]) }), { minSize: 1, maxSize: 12 }));
      for (const [i, a] of actions.entries()) {
        const e = required(entities[a.entity]), rev = 200 + i;
        await act(async () => {
          if (a.kind === "start") e.runs.push(placedRun({ id: `new-${String(rev)}`, task_id: e.task.id, status: a.status, inserted_at: at(rev), started_at: at(rev), updated_at: at(rev) }));
          else if (a.kind === "status") { const updated = { ...required(e.runs.at(-1)), status: a.status, updated_at: at(rev) }; e.runs[e.runs.length - 1] = updated; upsertTaskRunInHistoryCache(updated, generation); }
          else if (a.kind === "complete") e.task = { ...e.task, completed_at: at(rev) };
          else if (a.kind === "reopen") e.task = { ...e.task, completed_at: null, archived: false };
          else if (a.kind === "archive") e.task = { ...e.task, archived: true };
          else { const entries = e.runs.map((r) => entry(e.task, r)); queryClient.setQueryData<TaskRunHistoryData>(historyKey, (d) => ({ ...required(d), pages: [...required(d).pages, { entries: [...entries, ...entries], has_more: false, hidden_completed_count: 0, next: null }], pageParams: [...required(d).pageParams, null] })); }
          publishTasks();
        });
        await check();
      }
      expect(commands.listTasks).not.toHaveBeenCalled(); expect(commands.getTaskRunHistory).not.toHaveBeenCalled(); expect(commands.getTaskRuns).not.toHaveBeenCalled();
    } finally { view.unmount(); queryClient.clear(); }
  }, { testCases: 35 });
}, 60_000);
