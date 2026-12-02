/**
 * A workflow's steps in order, one small square per step coloured by step
 * type (never by name). Each square names its step and type on hover, and
 * the strip's accessible name lists them all, so colour is never the only
 * signal. Long workflows stop at `STRIP_CAP` squares plus "+N".
 */
import type { PipelineWorkflow } from "../../bindings";
import { kindFor } from "./adapter/buildAtlasModel";
import { KIND_LABELS } from "./stepKinds";
import "./StepStrip.css";

/** Steps drawn before the rest collapse into "+N". */
export const STRIP_CAP = 14;

export function StepStrip({ workflow }: { workflow: PipelineWorkflow }) {
  const steps = [...workflow.workflow_steps].sort(
    (a, b) => a.step_order - b.step_order
  );
  const named = steps.map(
    (step, index) =>
      `${index + 1} · ${step.name} · ${KIND_LABELS[kindFor(step)]}`
  );
  const shown = steps.slice(0, STRIP_CAP);
  const rest = steps.length - shown.length;
  return (
    <span
      className="uv-step-strip"
      role="img"
      aria-label={`${steps.length} ${steps.length === 1 ? "step" : "steps"}: ${named.join(", ")}`}
    >
      {shown.map((step, index) => (
        <span
          key={step.id}
          className={"k-" + kindFor(step)}
          title={named[index]}
        />
      ))}
      {rest > 0 && <em title={named.slice(STRIP_CAP).join("\n")}>+{rest}</em>}
    </span>
  );
}
