import { useState } from "react";
import type { PipelineStep } from "../../../bindings";
import { transitionCandidates } from "../../WorkflowPanel/workflowSteps";

type NamedStep = Pick<PipelineStep, "id" | "name">;

interface StepTransitionsPickerProps {
  label: string;
  help?: string;
  steps: readonly NamedStep[];
  selfId: string | null;
  value: readonly string[];
  limit?: number;
  onChange: (stepIds: string[]) => void;
}

function CandidateRow({ label, candidates, onAdd, onClose }: { label: string; candidates: readonly NamedStep[]; onAdd: (stepId: string) => void; onClose: () => void }) {
  return (
    <div className="wfd-chiprow" role="group" aria-label={`Add ${label.toLowerCase()}`}>
      {candidates.map((step) => (
        <button
          key={step.id}
          type="button"
          className="wfd-trans wfd-trans-option"
          data-testid={`step-transition-option-${step.id}`}
          onClick={() => { onAdd(step.id); }}
        >
          <span className="arr">+</span>{step.name}
        </button>
      ))}
      <button type="button" className="wfd-action" onClick={onClose}>Close</button>
    </div>
  );
}

function SelectedChip({ name, onRemove }: { name: string; onRemove: () => void }) {
  return (
    <span className="wfd-trans wfd-trans-chip" data-testid="step-transition-chip">
      <span className="arr">→</span>{name}
      <button
        type="button"
        className="wfd-chip-remove"
        aria-label={`Remove transition to ${name}`}
        title={`Remove transition to ${name}`}
        onClick={onRemove}
      >
        ×
      </button>
    </span>
  );
}

export function StepTransitionsPicker({ label, help, steps, selfId, value, limit, onChange }: StepTransitionsPickerProps) {
  const nameOf = (id: string) => steps.find((step) => step.id === id)?.name ?? id;
  const candidates = transitionCandidates(steps, selfId, value);
  const addable = (limit === undefined || value.length < limit) && candidates.length > 0;
  const [open, setOpen] = useState(false);

  return (
    <div className="flex flex-col gap-1.5" role="group" aria-label={label} data-testid="step-transitions-picker">
      <span className="text-secondary text-[var(--color-fg-mute)]">{label}</span>

      <div className="wfd-chiprow">
        {value.map((id) => (
          <SelectedChip key={id} name={nameOf(id)} onRemove={() => { onChange(value.filter((selected) => selected !== id)); }} />
        ))}

        {addable && !open && (
          <button type="button" className="wfd-action" data-testid="step-transitions-add" onClick={() => { setOpen(true); }}>
            + Add step
          </button>
        )}

        {value.length === 0 && candidates.length === 0 && <span className="wfd-placeholder">No other steps in this workflow</span>}
      </div>

      {addable && open && (
        <CandidateRow
          label={label}
          candidates={candidates}
          onAdd={(stepId) => { onChange([...value, stepId]); }}
          onClose={() => { setOpen(false); }}
        />
      )}

      {help && <span className="text-meta text-[var(--color-fg-faint)]">{help}</span>}
    </div>
  );
}
