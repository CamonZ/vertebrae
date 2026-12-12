import type { StepHarness } from "../../../bindings";

export const STEP_HARNESS_LABELS = {
  claude: "Claude",
  codex: "Codex",
  typesafe: "TypeSafe",
  acp: "ACP",
} satisfies Record<StepHarness, string>;

const OPENAI_REASONING_EFFORTS = ["low", "medium", "high", "xhigh"] as const;

export const STEP_REASONING_EFFORTS = {
  claude: [...OPENAI_REASONING_EFFORTS, "max"],
  codex: OPENAI_REASONING_EFFORTS,
  typesafe: [],
  acp: OPENAI_REASONING_EFFORTS,
} satisfies Record<StepHarness, readonly string[]>;

export function stepReasoningEffort(
  harness: StepHarness,
  effort: string
): string | null {
  const efforts: readonly string[] = STEP_REASONING_EFFORTS[harness];

  return efforts.includes(effort) ? effort : null;
}
