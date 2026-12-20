import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { createMockTask } from "../../test/test-utils";
import { textMatchesQuery } from "../CommandPalette/paletteModel";
import { MAX_TASK_SEARCH_RESULTS, searchTasks } from "./taskSearch";

const WORDS = ["parent", "panel", "wide", "epic", "draft", "search", "Relations", "side"];

describe("task search picker results", () => {
  test("agree with filtering every candidate in order, capped", () => {
    hegel.test((tc) => {
      const size = tc.draw(gs.integers({ minValue: 0, maxValue: 20 }));
      const tasks = Array.from({ length: size }, (_, index) =>
        createMockTask({
          id: `task-${String(index)}`,
          title: `${tc.draw(gs.sampledFrom(WORDS))} ${tc.draw(gs.sampledFrom(WORDS))}`,
          level: tc.draw(gs.sampledFrom(["epic", "ticket", "task"] as const)),
        })
      );
      const query = tc.draw(gs.sampledFrom(["", ...WORDS, "pan", "ticket", "task-1", "zzz"]));
      const oracle = tasks.filter((task) => textMatchesQuery(`${task.title} ${task.id} ${task.level}`, query));

      expect(searchTasks(tasks, query)).toEqual(oracle.slice(0, MAX_TASK_SEARCH_RESULTS));
    }, { testCases: 200 });
  });
});
