import { useEffect, useState } from "react";
import { activityNames } from "./classification";
import { commands } from "../../../bindings";
import { useChatStore } from "../../../stores/chatStore";
import type { ActivityAnalysis } from "./types";

export function decisionSources(rows: ActivityAnalysis[]): string[] {
  const sources = new Set<string>();
  const encoder = new TextEncoder();
  for (const row of rows) {
    for (const op of row.operations) {
      if (op.decisionEligible && encoder.encode(op.source).length <= 4096) {
        sources.add(op.source);
        if (sources.size === 16) return [...sources];
      }
    }
  }
  return [...sources];
}

export function applyDecisions(
  rows: ActivityAnalysis[],
  decisions: Record<string, string[]>
): ActivityAnalysis[] {
  return rows.map((row) => ({
    ...row,
    operations: row.operations.map((op) => {
      const value = Object.prototype.hasOwnProperty.call(decisions, op.source) ? decisions[op.source] : undefined;
      const inferredActivities =
        op.decisionEligible && Array.isArray(value)
          ? [...new Set(value.filter((l) => activityNames.has(l) && !op.activities.includes(l)))]
          : [];
      return inferredActivities.length
        ? { ...op, activities: [...op.activities, ...inferredActivities], inferredActivities }
        : op;
    }),
  }));
}

export function useDecisionActivities(
  rows: ActivityAnalysis[],
  sessionId: string | null,
  enabled: boolean
): ActivityAnalysis[] {
  const projectPath = useChatStore((s) => (sessionId ? (s.sessions[sessionId]?.projectPath ?? null) : null));
  const key = JSON.stringify({ sessionId, projectPath, sources: decisionSources(rows) });
  const [state, setState] = useState<{ key: string; decisions: Record<string, string[]> }>();

  useEffect(() => {
    if (!enabled || !sessionId) return;
    setState(undefined);
    const { sources } = JSON.parse(key) as { sources: string[] };
    if (!sources.length) return;
    let alive = true;
    void commands
      .classifyToolOperations(sources, projectPath, sessionId)
      .then((result) => {
        if (alive && result.status === "ok" && result.data.length === sources.length) {
          setState({
            key,
            decisions: Object.fromEntries(sources.map((src, i) => [src, result.data.at(i) ?? []])),
          });
        }
      })
      .catch(() => { /* Syntax and raw disclosure remain available. */ });
    return () => { alive = false; };
  }, [key, enabled, sessionId, projectPath]);

  return state?.key === key ? applyDecisions(rows, state.decisions) : rows;
}
