import type { ActivityAnalysis as ParsedActivity } from "../../../bindings";

export type { ActivityInput } from "../../../bindings";
export type ActivityAnalysis = ParsedActivity & {
  analysisState?: "loading" | "unavailable";
};

const baseOperation = {
  source: "Tool invocation",
  activities: [] as string[],
  relationships: [] as string[],
};

export const fallbackAnalysis: ActivityAnalysis = {
  analysisState: "unavailable",
  operations: [{ ...baseOperation, unresolved: "Activity unavailable; inspect raw call" }],
};

export function unavailableAnalysis(reason: string): ActivityAnalysis {
  return { analysisState: "unavailable", operations: [{ ...baseOperation, unresolved: reason }] };
}

export const loadingAnalysis: ActivityAnalysis = {
  analysisState: "loading",
  operations: [{ ...baseOperation, unresolved: "Analyzing tool activity" }],
};
