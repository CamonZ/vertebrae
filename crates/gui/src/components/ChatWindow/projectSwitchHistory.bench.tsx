import { render } from "@testing-library/react";
import { test, vi } from "vitest";
import { queryClient } from "../../query/queryClient";
import { useProjectScopeStore } from "../../stores/projectSelection";
import {
  HistoryDaemon,
  indexEntry,
  serveCommands,
} from "../../test/historyDaemon";
import { HistorySidebar, shownChats } from "../../test/historySidebar";
import { required } from "../../test/required";
import { activateProject } from "../ProjectSwitcher/projectActivation";

/**
 * Time from selecting a project to its first correct row, and to the end of its
 * background refresh. Run with `bun run bench:project-switch`; set
 * `BENCH_LABEL` to name the build being measured.
 */
vi.mock("../../bindings", async (original) => {
  const actual = await original<typeof import("../../bindings")>();
  const { overrideCommands } = await import("../../test/historyDaemon");
  return { ...actual, commands: overrideCommands(actual.commands) };
});
vi.mock("../../hooks/useHistoryRuns", () => ({
  useHistoryRuns: () => ({
    rows: [],
    tasksById: new Map(),
    hiddenCompletedCount: 0,
    isLoading: false,
    isError: false,
  }),
}));

const PROJECTS = 10;
const RECORDS = 2_200;
const WARM_ROUNDS = 4;
const COLD_SAMPLES = 20;
const REMOTE_MS = 150;

const projects = Array.from({ length: PROJECTS }, (_, index) => {
  const name = `project-${String(index)}`;
  return { slug: name, project_id: name, path: `/work/${name}` };
});

const sleep = (ms: number) =>
  new Promise((resolve) => {
    setTimeout(resolve, ms);
  });

/** The daemon answering each command after the time it takes. */
function delayed(daemon: HistoryDaemon, lookupMs: number) {
  const delays: Record<string, number> = {
    getProjects: lookupMs,
    getCurrentProjectPath: lookupMs,
    loadLocalChatProjectHistory: REMOTE_MS,
  };
  return Object.fromEntries(
    Object.entries(daemon.commands).map(([name, command]) => [
      name,
      async (...args: unknown[]) => {
        if (delays[name]) await sleep(delays[name]);
        return (command as (...args: unknown[]) => unknown)(...args);
      },
    ])
  );
}

function startDaemon(lookupMs: number) {
  const daemon = new HistoryDaemon();
  daemon.projects = projects;
  const rows = Array.from({ length: RECORDS }, (_, index) => {
    const owner = required(projects[index % PROJECTS]);
    return indexEntry(`${owner.slug}/${String(index)}`, owner.path, index);
  });
  rows.forEach((row, index) => {
    if (Math.floor(index / PROJECTS) % 5 === 0) daemon.completed.add(row.id);
  });
  daemon.remote.set("account", rows);
  daemon.local.set("account", rows);
  serveCommands(delayed(daemon, lookupMs));
  return daemon;
}

async function until(done: () => boolean) {
  while (!done()) await sleep(0);
}

async function measure(daemon: HistoryDaemon, index: number) {
  const target = required(projects[index]);
  const start = performance.now();
  void activateProject(target);
  await until(() => {
    const first = shownChats().at(0);
    return (
      first !== undefined &&
      first.startsWith(`${target.slug}/`) &&
      !daemon.completed.has(first)
    );
  });
  const row = performance.now() - start;
  await until(() => queryClient.isFetching() === 0);
  return { row, refresh: performance.now() - start };
}

function reset() {
  queryClient.clear();
  useProjectScopeStore.setState({
    ...useProjectScopeStore.getInitialState(),
    scope: null,
  });
}

async function warm(lookupMs: number) {
  reset();
  const daemon = startDaemon(lookupMs);
  const view = render(<HistorySidebar />);
  for (let index = 0; index < PROJECTS; index++) await measure(daemon, index);
  const samples = [];
  for (let round = 0; round < WARM_ROUNDS; round++)
    for (let index = 0; index < PROJECTS; index++)
      samples.push(await measure(daemon, index));
  view.unmount();
  return samples;
}

/** Nothing cached: the stored chat index is read as part of the switch. */
async function cold(lookupMs: number) {
  const samples = [];
  for (let sample = 0; sample < COLD_SAMPLES; sample++) {
    reset();
    const daemon = startDaemon(lookupMs);
    const view = render(<HistorySidebar />);
    samples.push(await measure(daemon, sample % PROJECTS));
    view.unmount();
  }
  return samples;
}

function percentile(values: number[], fraction: number) {
  const sorted = [...values].sort((a, b) => a - b);
  return required(sorted[Math.ceil(sorted.length * fraction) - 1]).toFixed(1);
}

test("project switch", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  const label = process.env.BENCH_LABEL ?? "current";
  const lines = [];
  for (const lookupMs of [0, 50])
    for (const [name, run] of [
      ["warm", warm],
      ["cold", cold],
    ] as const) {
      const samples = await run(lookupMs);
      const report = (values: number[]) =>
        `median ${percentile(values, 0.5)} ms, p95 ${percentile(values, 0.95)} ms`;
      lines.push(
        `${label} ${name}, ${String(lookupMs)} ms lookups, n=${String(samples.length)}: ` +
          `first row ${report(samples.map(({ row }) => row))}; refresh ${report(samples.map(({ refresh }) => refresh))}`
      );
    }
  process.stdout.write(`\n${lines.join("\n")}\n`);
}, 600_000);
