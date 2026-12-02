import { useEffect, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import type { PipelineStep, PipelineWorkflow } from "../../bindings";
import { kindFor } from "./adapter/buildAtlasModel";
import { machineId } from "./adapter/buildMachineFlow";
import { KIND_LABELS } from "./stepKinds";

interface WorkflowIndexProps {
  /** The canvas workflows, in the order the canvas draws them. */
  workflows: readonly PipelineWorkflow[];
  /** Whether a workflow is drawn at step level on the canvas. */
  isExpanded: (workflowId: string) => boolean;
  /** Where work enters, by workflow: "Starts here" or "Spawned work". */
  entries: ReadonlyMap<string, string>;
  /** The part the scene traces; its row lights. */
  hotId: string | null;
  /** The part a row points at; the scene traces it. */
  onPoint: (partId: string | null) => void;
  /** Shows or hides a workflow's steps on the canvas; absent when every workflow shows them. */
  onToggle?: (workflowId: string) => void;
  /** Inspects a step, showing its workflow's steps first. */
  onActivateStep: (workflowId: string, stepId: string) => void;
}

interface Row {
  /** The canvas part the row points at. */
  readonly part: string;
  readonly workflow: PipelineWorkflow;
  readonly step?: PipelineStep;
}

const workflowName = (wf: PipelineWorkflow) => wf.name || "Unnamed workflow";

const itemCount = (step: PipelineStep) =>
  step.pipeline_counts.epic +
  step.pipeline_counts.ticket +
  step.pipeline_counts.task;

/**
 * The list beside the factory canvas: each workflow, with its steps grouped
 * under it. A workflow row shows or hides that workflow's steps on the
 * canvas; a step row inspects the step (showing its workflow's steps first).
 * Pointing at a row traces its part on the canvas, and the part traced
 * there lights its row. Arrow keys move between rows.
 */
export function WorkflowIndex({
  workflows,
  isExpanded,
  entries,
  hotId,
  onPoint,
  onToggle,
  onActivateStep,
}: WorkflowIndexProps) {
  // Collapsed workflows are one station: their step rows point at it.
  const station = (wf: PipelineWorkflow) => machineId("workflow", wf.id);
  const rows: Row[] = workflows.flatMap((workflow) => [
    {
      part: isExpanded(workflow.id)
        ? machineId("region", workflow.id)
        : station(workflow),
      workflow,
    },
    ...[...workflow.workflow_steps]
      .sort((a, b) => a.step_order - b.step_order)
      .map((step) => ({
        part: isExpanded(workflow.id)
          ? machineId("step", workflow.id, step.id)
          : station(workflow),
        workflow,
        step,
      })),
  ]);
  const [focusIndex, setFocusIndex] = useState(0);
  const rowRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const activeIndex = Math.min(focusIndex, Math.max(0, rows.length - 1));

  // Bring a row lit from the scene into view without stealing focus.
  useEffect(() => {
    if (hotId === null) return;
    const index = rows.findIndex((row) => row.part === hotId);
    rowRefs.current[index]?.scrollIntoView?.({ block: "nearest" });
    // rows follow the canvas; hotId is the only trigger that matters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hotId]);

  const handleKeyDown = (event: KeyboardEvent<HTMLUListElement>) => {
    const moves: Record<string, number> = {
      ArrowDown: activeIndex + 1,
      ArrowUp: activeIndex - 1,
      Home: 0,
      End: rows.length - 1,
    };
    if (!(event.key in moves)) return;
    event.preventDefault();
    const next = Math.max(0, Math.min(rows.length - 1, moves[event.key]));
    setFocusIndex(next);
    rowRefs.current[next]?.focus();
  };

  const rowProps = (row: Row, index: number) => ({
    type: "button" as const,
    ref: (element: HTMLButtonElement | null) => {
      rowRefs.current[index] = element;
    },
    tabIndex: index === activeIndex ? 0 : -1,
    onMouseEnter: () => onPoint(row.part),
    onMouseLeave: () => onPoint(null),
    onFocus: () => {
      setFocusIndex(index);
      onPoint(row.part);
    },
    onBlur: () => onPoint(null),
  });
  // A trace on a step lights its own row only, not every row of a station.
  const hot = (row: Row) =>
    row.part === hotId && (!row.step || isExpanded(row.workflow.id));

  return (
    <nav
      className="factory-index level-index"
      aria-label="Workflows"
      data-no-pan
      data-testid="atlas-workflow-index"
    >
      <header className="factory-index-head">
        <h2 className="factory-index-title">Workflows</h2>
        <span className="factory-index-count">{workflows.length}</span>
      </header>
      <p className="factory-index-hint">
        {onToggle
          ? "Open a workflow to show its steps; select a step to inspect it."
          : "Select a step to inspect it."}
      </p>

      <ul className="factory-index-list" onKeyDown={handleKeyDown}>
        {rows.map((row, index) => {
          const { workflow, step } = row;
          if (!step) {
            const open = isExpanded(workflow.id);
            return (
              // Keyed by workflow so toggling keeps the row (and its focus).
              <li key={workflow.id} className="workflow-index-group">
                <button
                  {...rowProps(row, index)}
                  className={
                    "factory-index-row workflow-index-row" +
                    (hot(row) ? " is-hot" : "")
                  }
                  data-testid={`atlas-workflow-row-${workflowName(workflow)}`}
                  title={workflowName(workflow)}
                  {...(onToggle
                    ? {
                        "aria-expanded": open,
                        onClick: () => onToggle(workflow.id),
                      }
                    : {})}
                >
                  <span className="factory-index-name">
                    {workflowName(workflow)}
                  </span>
                  <span className="factory-index-meta">
                    {entries.has(workflow.id) && (
                      <span className="workflow-index-start">
                        {entries.get(workflow.id)}
                      </span>
                    )}
                    {onToggle && (
                      <span>{open ? "Hide steps" : "Show steps"}</span>
                    )}
                  </span>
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
                className={
                  "factory-index-row workflow-index-step k-" +
                  kind +
                  (hot(row) ? " is-hot" : "")
                }
                data-testid={`atlas-step-row-${step.name}`}
                title={step.name}
                onClick={() => onActivateStep(workflow.id, step.id)}
              >
                <span className="factory-index-name">
                  <i
                    className="factory-index-kind"
                    data-kind={kind}
                    aria-hidden="true"
                  />
                  {step.name}
                </span>
                <span className="factory-index-meta">
                  <span>{KIND_LABELS[kind]}</span>
                  {total > 0 && (
                    <span>
                      {total} {total === 1 ? "item" : "items"}
                    </span>
                  )}
                  {running > 0 && (
                    <span className="factory-index-active">
                      <i aria-hidden="true" />
                      {running} running
                    </span>
                  )}
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}
