import { useState } from "react";
import type { PipelineStep, PipelineWorkflow, StepHarness } from "../../bindings";
import { useSteps } from "../../hooks/useStep";
import { errorMessage } from "../../query";
import type { ProjectTarget } from "../../query/projectTarget";
import { Button } from "../atoms/Button";
import { GroupLabel } from "../TaskDetail/FieldLabel";
import { kindFor } from "../WorkflowAtlas/adapter/buildAtlasModel";
import { AddStepForm } from "../WorkflowAtlas/inspector/AddStepForm";
import { kindClass } from "../WorkflowAtlas/inspector/selection";
import { STEP_HARNESS_LABELS } from "../WorkflowAtlas/inspector/stepHarnessOptions";
import { KIND_LABELS } from "../WorkflowAtlas/stepKinds";
import { useDragReorder } from "./useDragReorder";
import type { useWorkflowEdits } from "./useWorkflowEdits";
import { moveItem, orderedSteps } from "./workflowSteps";

type WorkflowEdits = ReturnType<typeof useWorkflowEdits>;

interface WorkflowStepListProps {
  workflow: PipelineWorkflow;
  target: ProjectTarget;
  edits: WorkflowEdits;
  onOpenStep: (stepId: string) => void;
}

function harnessLabel(step: PipelineStep, harness: StepHarness | null | undefined): string | null {
  const kind = kindFor(step);
  if (kind !== "llm" && kind !== "structured") return null;

  return harness ? STEP_HARNESS_LABELS[harness] : "Default harness";
}

function DragHandle({ label, ...handlers }: { label: string } & ReturnType<ReturnType<typeof useDragReorder>["handleProps"]>) {
  return (
    <button
      type="button"
      aria-label={label}
      title={`${label} · drag, or ⌥↑ ⌥↓`}
      className="inline-flex h-6 w-6 flex-shrink-0 cursor-grab touch-none items-center justify-center rounded-[var(--radius-sm)] text-[var(--color-fg-faint)] hover:bg-[var(--color-bg-2)] hover:text-[var(--color-fg-mute)] active:cursor-grabbing"
      {...handlers}
    >
      <svg className="h-3.5 w-3.5" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <circle cx="9" cy="6" r="1.5" />
        <circle cx="15" cy="6" r="1.5" />
        <circle cx="9" cy="12" r="1.5" />
        <circle cx="15" cy="12" r="1.5" />
        <circle cx="9" cy="18" r="1.5" />
        <circle cx="15" cy="18" r="1.5" />
      </svg>
    </button>
  );
}

function RemoveConfirm({ name, busy, onCancel, onConfirm }: { name: string; busy: boolean; onCancel: () => void; onConfirm: () => void }) {
  return (
    <div role="alert" className="flex items-center gap-2 rounded-[var(--radius-sm)] bg-[var(--color-bg-2)] px-2 py-1.5 text-secondary text-[var(--color-fg-soft)]">
      <span className="min-w-0 flex-1">Remove step “{name}” and its transitions?</span>
      <Button size="sm" variant="ghost" onClick={onCancel} disabled={busy}>Cancel</Button>
      <Button size="sm" variant="danger" onClick={onConfirm} loading={busy}>Remove step</Button>
    </div>
  );
}

function usePendingOrder(steps: readonly PipelineStep[]) {
  const [pending, setPending] = useState<string[] | null>(null);
  const settled = pending !== null && steps.map((step) => step.id).join() === pending.join();
  const shown = pending && !settled
    ? pending.map((id) => steps.find((step) => step.id === id)).filter((step): step is PipelineStep => step !== undefined)
    : steps;

  return { shown, setPending };
}

export function WorkflowStepList({ workflow, target, edits, onOpenStep }: WorkflowStepListProps) {
  const steps = orderedSteps(workflow);
  const configs = useSteps(steps.map((step) => step.id), true, target);
  const harnessOf = (stepId: string) => configs.find((config) => config?.id === stepId)?.harness;

  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { shown, setPending } = usePendingOrder(steps);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (cause) {
      setError(errorMessage(cause));
      setPending(null);
    } finally {
      setBusy(false);
    }
  };

  const move = (from: number, to: number) => {
    setPending(moveItem(shown, from, to).map((step) => step.id));
    void run(() => edits.reorder(shown, from, to));
  };

  const { listRef, drag, handleProps } = useDragReorder<HTMLOListElement>(shown.length, move);
  const preview = drag ? moveItem(shown, drag.from, drag.over) : shown;
  const dragged = drag ? shown[drag.from]?.id : null;

  return (
    <section className="space-y-2" data-testid="workflow-steps">
      <div className="flex items-center justify-between">
        <GroupLabel count={steps.length}>Steps</GroupLabel>
        {!adding && <Button size="sm" variant="ghost" onClick={() => { setAdding(true); }} data-testid="workflow-add-step">Add step</Button>}
      </div>

      {adding && (
        <AddStepForm
          workflowId={workflow.id}
          steps={steps}
          scope={edits.scope}
          onCreated={() => {
            setAdding(false);
            void edits.refresh();
          }}
          onCancel={() => { setAdding(false); }}
        />
      )}

      {steps.length === 0 && !adding && (
        <p className="text-secondary text-[var(--color-fg-mute)]">
          No steps yet. Add the first step; tasks start at the top of this list.
        </p>
      )}

      <ol ref={listRef} className="space-y-0.5" aria-label="Steps in order">
        {preview.map((step, position) => {
          const index = shown.indexOf(step);
          const kind = kindFor(step);
          const harness = harnessLabel(step, harnessOf(step.id));

          if (removing === step.id) {
            return (
              <li key={step.id} data-reorder-row>
                <RemoveConfirm
                  name={step.name}
                  busy={busy}
                  onCancel={() => { setRemoving(null); }}
                  onConfirm={() => { void run(async () => { await edits.removeStep(step.id); setRemoving(null); }); }}
                />
              </li>
            );
          }

          return (
            <li
              key={step.id}
              data-reorder-row
              data-testid="workflow-step-row"
              data-dragging={step.id === dragged || undefined}
              className={`group flex items-center gap-1.5 rounded-[var(--radius-sm)] px-1 hover:bg-[var(--color-bg-2)] data-[dragging]:bg-[var(--color-bg-2)] data-[dragging]:shadow-[var(--shadow-1)] ${kindClass(kind)}`}
            >
              <DragHandle label={`Move ${step.name}`} {...handleProps(index)} />
              <button
                type="button"
                className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 py-1.5 text-left"
                onClick={() => { onOpenStep(step.id); }}
              >
                <span className="w-5 flex-shrink-0 text-right font-mono text-meta text-[var(--color-fg-faint)]">{position + 1}</span>
                <span aria-hidden="true" className="h-2 w-2 flex-shrink-0 rounded-full bg-[var(--kc)]" />
                <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg)]" data-testid="workflow-step-name">{step.name}</span>
                <span className="w-28 flex-shrink-0 truncate text-secondary text-[var(--color-fg-mute)]">{KIND_LABELS[kind]}</span>
                <span className="w-28 flex-shrink-0 truncate text-secondary text-[var(--color-fg-faint)]">{harness ?? ""}</span>
              </button>
              <button
                type="button"
                aria-label={`Remove ${step.name}`}
                title={`Remove ${step.name}`}
                onClick={() => { setRemoving(step.id); }}
                className="inline-flex h-6 w-6 flex-shrink-0 cursor-pointer items-center justify-center rounded-[var(--radius-sm)] text-[var(--color-fg-faint)] opacity-0 hover:bg-[var(--color-bg-3)] hover:text-[var(--color-err)] focus-visible:opacity-100 group-hover:opacity-100"
              >
                ×
              </button>
            </li>
          );
        })}
      </ol>

      {error && <p role="alert" className="text-secondary text-[var(--color-err)]">{error}</p>}
    </section>
  );
}
