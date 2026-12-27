import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export interface Observation {
  action?: string;
  params?: readonly (string | number)[];
  /** The model variables read back from production after the action. */
  state?: Record<string, unknown>;
}

/** Save a production run for `everystate conform` when the model check asks for one. */
export function saveTrace(model: string, scenario: string, trace: readonly Observation[]): void {
  const root = process.env.VTB_GUI_TRACES;
  if (!root) return;

  const directory = join(root, model);
  mkdirSync(directory, { recursive: true });
  writeFileSync(join(directory, `${scenario}.jsonl`), trace.map((row) => JSON.stringify(row)).join("\n") + "\n");
}
