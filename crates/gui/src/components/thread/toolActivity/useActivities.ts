import { useEffect, useRef, useState } from "react";
import { commands } from "../../../bindings";
import { errorMessage, unwrapCommand } from "../../../query/commandResult";
import type { ToolMessage } from "../types";
import {
  fallbackAnalysis,
  loadingAnalysis,
  unavailableAnalysis,
  type ActivityAnalysis,
  type ActivityInput,
} from "./types";

const fallbackInput: ActivityInput = { name: "Tool", input: {} };
const PROJECTION_KEYS = ["cmd", "command", "shell", "code", "query", "expression", "input", "arguments", "raw", "file_path", "path"] as const;

const needsAnalysis = (call: ActivityInput): boolean =>
  call.name !== "Tool" || Object.keys(call.input).length > 0;

async function requestGroup(inputs: ActivityInput[]): Promise<ActivityAnalysis[]> {
  const encoder = new TextEncoder();
  let remainingBytes = 4_194_304;
  let remainingCalls = 1024;
  const admitted = inputs.map((input) => {
    if (!needsAnalysis(input) || !remainingCalls) return false;
    const size = encoder.encode(JSON.stringify(input)).length;
    if (size > 131_072 || size > remainingBytes) return false;
    remainingBytes -= size;
    remainingCalls--;
    return true;
  });
  const calls = inputs.filter((_, idx) => admitted.at(idx));
  if (!calls.length) return inputs.map(() => fallbackAnalysis);
  try {
    const rows = await unwrapCommand(commands.analyzeToolActivities(calls));
    if (rows.length !== calls.length) throw new Error("Incomplete tool activity analysis");
    let idx = 0;
    return inputs.map((_, i) => (admitted.at(i) ? (rows.at(idx++) ?? fallbackAnalysis) : fallbackAnalysis));
  } catch (error) {
    return inputs.map((_, i) => (admitted.at(i) ? unavailableAnalysis(errorMessage(error)) : fallbackAnalysis));
  }
}

function projectionInput(call: ToolMessage): ActivityInput {
  const name = call.activityInput?.name ?? call.name ?? call.cmd ?? "Tool";
  const input: ActivityInput["input"] = {};
  let chars = name.length;
  for (const key of PROJECTION_KEYS) {
    const value = call.activityInput?.input[key];
    if (typeof value === "string") {
      chars += value.length;
      if (chars > 131_072) return fallbackInput;
      input[key] = value;
    } else if (value === null || typeof value === "boolean" || typeof value === "number") {
      input[key] = value;
    } else if (typeof value === "object") {
      input[key] = { unresolved: true };
    }
  }
  return { name, input };
}

export function useActivities(calls: ToolMessage[], retryToken = 0): ActivityAnalysis[] {
  const projected = calls.map(projectionInput);
  const inputs = projected.map((c) => JSON.stringify(c));
  const key = JSON.stringify(inputs);
  const [state, setState] = useState<{ retryToken: number; rows: ReadonlyMap<string, ActivityAnalysis> }>();
  const completed = useRef<typeof state>(undefined);

  useEffect(() => {
    const keys = JSON.parse(key) as string[];
    const prior = completed.current?.retryToken === retryToken ? completed.current.rows : undefined;
    const rows = new Map<string, ActivityAnalysis>();
    const missing = new Set<string>();
    for (const input of keys) {
      const row = prior?.get(input);
      if (row && row.analysisState !== "unavailable") rows.set(input, row);
      else missing.add(input);
    }
    let active = true;
    const pending = [...missing];
    void requestGroup(pending.map((input) => JSON.parse(input) as ActivityInput)).then((results) => {
      if (!active) return;
      pending.forEach((input, idx) => {
        const res = results.at(idx);
        if (res) rows.set(input, res);
      });
      completed.current = { retryToken, rows };
      setState(completed.current);
    });
    return () => { active = false; };
  }, [key, retryToken]);

  return projected.map((input, idx) => {
    const serialized = inputs.at(idx);
    const hit = state?.retryToken === retryToken && serialized !== undefined ? state.rows.get(serialized) : undefined;
    return hit ?? (needsAnalysis(input) ? loadingAnalysis : fallbackAnalysis);
  });
}

export async function associationSyntax(call: ActivityInput): Promise<ActivityAnalysis> {
  return (await requestGroup([call])).at(0) ?? fallbackAnalysis;
}
