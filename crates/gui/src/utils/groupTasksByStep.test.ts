import { describe, expect, it } from "vitest";
import type { Step } from "../bindings";
import { createMockAgentConfig, createMockTask } from "../test/test-utils";
import { groupTasksByStep } from "./groupTasksByStep";

const task = (id: string, current_step_id: string | null) =>
  createMockTask({ id, current_step_id });

const step = (id: string, name: string, order: number): Step => ({
  id,
  name,
  workflow_id: "test_workflow",
  goal: null,
  harness: null,
  config: {
    version: 1,
    prompt: null,
    output_schema: null,
    agents: [],
    skills: [],
    agent_config: createMockAgentConfig({ model: "haiku" }),
  },
  step_type: "llm_inference",
  transitions_to: [],
  transition_sessions: {},
  order,
  created_at: null,
  updated_at: null,
});

const idsOf = (groups: Map<string, { id: string }[]>) =>
  Object.fromEntries([...groups.entries()].map(([k, v]) => [k, v.map((t) => t.id)]));

describe("groupTasksByStep", () => {
  const [todo, inProgress, done] = [
    step("abc123xyz", "todo", 0),
    step("def456uvw", "in_progress", 1),
    step("ghi789rst", "done", 2),
  ] as const;
  const legacySteps = [step("x1cff77_todo", "todo", 0), step("x1cff77_in_progress", "in_progress", 1), step("x1cff77_done", "done", 2)];

  it("matches direct IDs, case-insensitive IDs, exact names, and falls back to first step by order", () => {
    expect(idsOf(groupTasksByStep([], legacySteps))).toEqual({ todo: [], in_progress: [], done: [] });

    expect(
      idsOf(
        groupTasksByStep(
          [
            task("t1", "abc123xyz"),
            task("t2", "def456uvw"),
            task("t3", "GHI789RST"),
            task("t4", null),
            task("t5", "unknown_id"),
          ],
          [done, todo, inProgress]
        )
      )
    ).toEqual({ todo: ["t1", "t4", "t5"], in_progress: ["t2"], done: ["t3"] });
  });

  it("matches legacy suffixes, multi-word names, exact names, and prefers longer step names", () => {
    expect(
      idsOf(
        groupTasksByStep(
          [
            task("t1", "DEFAULT_TODO"),
            task("t2", "default_in_progress"),
            task("t3", "x1cff77_in_progress"),
            task("t4", "other_workflow_done"),
            task("t5", "done"),
          ],
          legacySteps
        )
      )
    ).toEqual({ todo: ["t1"], in_progress: ["t2", "t3"], done: ["t4", "t5"] });

    const similar = [step("s1", "review", 0), step("s2", "pending_review", 1)];
    expect(
      idsOf(groupTasksByStep([task("t1", "default_pending_review"), task("t2", "default_review")], similar))
    ).toEqual({ review: ["t2"], pending_review: ["t1"] });
  });
});
