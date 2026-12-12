import type { StepHarness } from "../../../bindings";
import {
  STEP_REASONING_EFFORTS,
  stepReasoningEffort,
} from "./stepHarnessOptions";

export function StepReasoningEffortField({
  harness,
  value,
  onChange,
}: {
  harness: StepHarness | null;
  value: string;
  onChange: (value: string) => void;
}) {
  if (!harness || STEP_REASONING_EFFORTS[harness].length === 0) return null;

  return (
    <label>
      Reasoning effort
      <select
        value={stepReasoningEffort(harness, value) ?? ""}
        onChange={(event) => {
          onChange(event.target.value);
        }}
      >
        <option value="">Provider default</option>
        {STEP_REASONING_EFFORTS[harness].map((effort) => (
          <option key={effort} value={effort}>
            {effort}
          </option>
        ))}
      </select>
    </label>
  );
}
