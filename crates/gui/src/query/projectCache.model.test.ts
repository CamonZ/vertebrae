import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { cleanup } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import {
  PROJECTS,
  ProjectCacheHarness,
  SURFACES,
  type Boundary,
  type Step,
  type Surface,
} from "../test/projectCacheHarness";

const boundary = vi.hoisted(() => ({ read: vi.fn(), emit: {} }) as unknown as Boundary);

vi.mock("../bindings", () => {
  const listenTo = (name: string) => ({
    listen: (handler: Boundary["emit"][string]) => {
      boundary.emit[name] = handler;
      return Promise.resolve(() => undefined);
    },
  });
  return {
    commands: {
      listTasks: (_filter: unknown, scope: Parameters<Boundary["read"]>[0]) => boundary.read(scope),
      getTask: (_id: string, scope: Parameters<Boundary["read"]>[0]) => boundary.read(scope),
      getTaskRuns: (_id: string, scope: Parameters<Boundary["read"]>[0]) => boundary.read(scope),
      listProjectNotifications: () =>
        Promise.resolve({ status: "ok", data: { notifications: [], has_more: false } }),
    },
    events: {
      taskChangedEvent: listenTo("taskChangedEvent"),
      taskStepChangedEvent: listenTo("taskStepChangedEvent"),
      taskRunStepChangedEvent: listenTo("taskRunStepChangedEvent"),
      taskRunChangedEvent: listenTo("taskRunChangedEvent"),
    },
  };
});

afterEach(() => { vi.restoreAllMocks(); });

const STEPS: Step[] = [
  ["Disconnect"],
  ["Reconnect"],
  ...PROJECTS.flatMap((project) =>
    (["Select", "Mutate", "Deliver", "Serve", "Reply", "Late", "Replace"] as const).map(
      (action): Step => [action, project]
    )
  ),
];

const parse = (schedule: string) =>
  schedule.trim().split(/\s*,\s*/).map((step) => step.split(" ") as unknown as Step);

/** Each schedule is also a trace checked against ProjectCache.tla in CI. */
const SCENARIOS = {
  // A change arrives while an older answer is on its way.
  "overtaken-read": "Serve a, Mutate a, Deliver a, Reply a, Serve a, Reply a",
  // The user leaves project A before it answers. Both hold the same task ID.
  "project-switch":
    "Serve a, Select b, Serve b, Reply a, Mutate b, Deliver b, Reply b, Serve b, Reply b, Select a, Mutate a, Deliver a",
  // Background project B changes twice during its first read. A must not notice.
  "background-changes-during-first-read":
    "Serve a, Reply a, Select b, Select a, Serve b, Mutate b, Mutate b, Deliver b, Deliver b, Reply b, Serve b, Reply b",
  // The socket drops and rejoins while the first read is still pending.
  "reconnect-during-first-read":
    "Serve a, Disconnect, Mutate a, Reconnect, Late a, Serve a, Reply a",
  "reconnect-both-projects":
    "Serve a, Reply a, Select b, Serve b, Reply b, Disconnect, Mutate a, Mutate b, Reconnect, Serve b, Reply b, Serve a, Mutate a, Deliver a, Reply a, Serve a, Reply a",
  // A new account connection retires reads started by the old one.
  "connection-replaced":
    "Serve a, Mutate a, Replace b, Late a, Serve b, Reply b, Select a, Serve a, Reply a",
};

/** Skips steps that a surface has no use for, such as answering a reread. */
async function play(harness: ProjectCacheHarness, steps: Step[]) {
  for (const step of steps) {
    if (!harness.can(step)) continue;
    await harness.run(step);
    expect(harness.violations(), harness.schedule()).toEqual([]);
  }
}

describe.each(SURFACES)("%s cache", (surface: Surface) => {
  let harness: ProjectCacheHarness;

  beforeEach(() => {
    vi.spyOn(console, "debug").mockImplementation(() => undefined);
    harness = new ProjectCacheHarness(surface, boundary);
  });
  afterEach(() => { harness.close(); });

  test.each(Object.entries(SCENARIOS))("%s follows the model", async (name, schedule) => {
    await harness.start();
    await play(harness, parse(schedule));

    const lines = harness.trace.map((observation) => JSON.stringify(observation));
    await expect(`${lines.join("\n")}\n`).toMatchFileSnapshot(`model/traces/${surface}/${name}.jsonl`);
  });
});

// Declared last so that a slow shrink cannot disturb the schedules above.
test.each(SURFACES)("%s cache stays current under any order of switches, replies, events and outages", async (surface) => {
  vi.spyOn(console, "debug").mockImplementation(() => undefined);
  // Replacing the connection cancels a run read that reconnecting started.
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  await hegel.testAsync(async (tc) => {
    const harness = new ProjectCacheHarness(surface, boundary);
    await harness.start();
    try {
      const length = tc.draw(gs.integers({ minValue: 1, maxValue: 20 }));
      for (let index = 0; index < length; index++) {
        const step = tc.draw(gs.sampledFrom(STEPS.filter((candidate) => harness.can(candidate))));
        await play(harness, [step]);
      }
    } finally {
      harness.close();
      cleanup();
    }
  }, { testCases: 200 });
}, 60_000);
