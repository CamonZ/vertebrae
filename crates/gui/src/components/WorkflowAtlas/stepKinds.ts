/**
 * The Workflow Atlas step types: their legend order and user-facing names.
 * Each type's colour comes from its `k-<kind>` carrier class (src/index.css).
 */
import type { Kind } from "./layout/types";

/** Every step type, in legend order. */
export const KINDS: ReadonlyArray<Kind> = [
  "llm",
  "structured",
  "execute",
  "route",
  "wait",
  "human",
  "stop",
  "finish",
];

/** The user-facing name of each step type, wherever a step type is named. */
export const KIND_LABELS: Readonly<Record<Kind, string>> = {
  llm: "LLM inference",
  structured: "System1 inference",
  execute: "Run command",
  route: "Route",
  wait: "Wait for children",
  human: "Human input",
  stop: "Stop",
  finish: "Finish",
};
