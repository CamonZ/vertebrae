import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { PipelineStep, PipelineWorkflow } from "../../bindings";
import { kindFor } from "./adapter/buildAtlasModel";
import { machineId } from "./adapter/buildMachineFlow";
import { KIND_LABELS } from "./stepKinds";

interface WorkflowIndexProps {
  workflows: readonly PipelineWorkflow[];
  entries: ReadonlyMap<string, string>;
  hotId: string | null;
  onPoint: (partId: string | null) => void;
  onActivateWorkflow: (workflowId: string) => void;
  onActivateStep: (workflowId: string, stepId: string) => void;
}

interface Row {
  readonly part: string;
  readonly workflow: PipelineWorkflow;
  readonly step?: PipelineStep;
}

const workflowName = (wf: PipelineWorkflow) => wf.name || "Unnamed workflow";
const itemCount = (s: PipelineStep) => s.pipeline_counts.epic + s.pipeline_counts.ticket + s.pipeline_counts.task;

export function WorkflowIndex({
  workflows, entries, hotId, onPoint, onActivateWorkflow, onActivateStep,
}: WorkflowIndexProps) {
  const rows: Row[] = workflows.flatMap((workflow) => [
    { part: machineId("region", workflow.id), workflow },
    ...[...workflow.workflow_steps]
      .sort((a, b) => a.step_order - b.step_order)
      .map((step) => ({ part: machineId("step", workflow.id, step.id), workflow, step })),
  ]);
  const [focusIndex, setFocusIndex] = useState(0);
  const rowRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const activeIndex = Math.min(focusIndex, Math.max(0, rows.length - 1));

  useEffect(() => {
    if (hotId === null) return;
    const index = rows.findIndex((r) => r.part === hotId);
    const el = rowRefs.current[index];
    if (el) (el as Partial<HTMLButtonElement>).scrollIntoView?.({ block: "nearest" });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hotId]);

  const handleKeyDown = (e: KeyboardEvent<HTMLUListElement>) => {
    const moves: Partial<Record<string, number>> = { ArrowDown: activeIndex + 1, ArrowUp: activeIndex - 1, Home: 0, End: rows.length - 1 };
    const target = moves[e.key];
    if (target === undefined) return;
    e.preventDefault();
    const next = Math.max(0, Math.min(rows.length - 1, target));
    setFocusIndex(next);
    rowRefs.current[next]?.focus();
  };

  const rowProps = (row: Row, index: number) => ({
    type: "button" as const,
    ref: (el: HTMLButtonElement | null) => { rowRefs.current[index] = el; },
    tabIndex: index === activeIndex ? 0 : -1,
    onMouseEnter: () => { onPoint(row.part); },
    onMouseLeave: () => { onPoint(null); },
    onFocus: () => { setFocusIndex(index); onPoint(row.part); },
    onBlur: () => { onPoint(null); },
  });
  const hot = (row: Row) => row.part === hotId;

  return (
    <nav className="factory-index level-index" aria-label="Workflows" data-no-pan data-testid="atlas-workflow-index">
      <header className="factory-index-head">
        <h2 className="factory-index-title">Workflows</h2>
        <span className="factory-index-count">{workflows.length}</span>
      </header>
      <p className="factory-index-hint">
        Select a workflow to centre it, or a step to inspect it.
      </p>
      <ul className="factory-index-list" onKeyDown={handleKeyDown}>
        {rows.map((row, index) => {
          const { workflow, step } = row;
          if (!step) {
            const name = workflowName(workflow);
            const entry = entries.get(workflow.id);
            return (
              <li key={workflow.id} className="workflow-index-group">
                <button
                  {...rowProps(row, index)}
                  className={"factory-index-row workflow-index-row" + (hot(row) ? " is-hot" : "")}
                  data-testid={`atlas-workflow-row-${name}`}
                  title={name}
                  onClick={() => { onActivateWorkflow(workflow.id); }}
                >
                  <span className="factory-index-name">{name}</span>
                  {entry && (
                    <span className="factory-index-meta">
                      <span className="workflow-index-start">{entry}</span>
                    </span>
                  )}
                </button>
              </li>
            );
          }
          const total = itemCount(step);
          const running = step.pipeline_counts.active;
          const kind = kindFor(step);
          return (
            <li key={`${workflow.id}:${step.id}`}>
              <button
                {...rowProps(row, index)}
                className={"factory-index-row workflow-index-step k-" + kind + (hot(row) ? " is-hot" : "")}
                data-testid={`atlas-step-row-${step.name}`}
                title={step.name}
                onClick={() => { onActivateStep(workflow.id, step.id); }}
              >
                <span className="factory-index-name">
                  <i className="factory-index-kind" data-kind={kind} aria-hidden="true" />
                  {step.name}
                </span>
                <span className="factory-index-meta">
                  <span>{KIND_LABELS[kind]}</span>
                  {total > 0 && <span>{total} {total === 1 ? "item" : "items"}</span>}
                  {running > 0 && <span className="factory-index-active"><i aria-hidden="true" />{running} running</span>}
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}
