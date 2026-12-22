import { useState } from "react";
import type { PipelineWorkflow } from "../../bindings";
import { errorMessage } from "../../query";
import { OverflowMenu } from "../molecules/OverflowMenu";
import { GroupLabel } from "../TaskDetail/FieldLabel";
import type { WorkflowNavigation } from "./workflowNavigation";
import { inboundRoutes, routeCandidates } from "./workflowSteps";

interface WorkflowRoutesProps {
  workflow: PipelineWorkflow;
  workflows: readonly PipelineWorkflow[];
  navigation: WorkflowNavigation;
  onAdd: (toWorkflowId: string) => Promise<void>;
  onRemove: (toWorkflowId: string) => Promise<void>;
  onHoverRoute?: ((transitionId: string | null) => void) | undefined;
}

const ROW = "group flex items-center gap-2 rounded-[var(--radius-md)] px-2 hover:bg-[var(--color-bg-2)]";
const ROW_LINK = "flex min-w-0 flex-1 cursor-pointer items-center gap-2 py-1.5 text-left";

function RouteLabel({ label }: { label: string }) {
  return label ? <span className="flex-shrink-0 truncate text-secondary text-[var(--color-fg-mute)]">{label}</span> : null;
}

export function WorkflowRoutes({ workflow, workflows, navigation, onAdd, onRemove, onHoverRoute }: WorkflowRoutesProps) {
  const [error, setError] = useState<string | null>(null);
  const candidates = routeCandidates(workflows, workflow);
  const inbound = inboundRoutes(workflows, workflow.id);

  const run = (action: Promise<void>) => {
    setError(null);
    action.catch((cause: unknown) => { setError(errorMessage(cause)); });
  };

  const hover = (id: string | null) => onHoverRoute && (() => { onHoverRoute(id === null ? null : `X_${id}`); });

  return (
    <section className="space-y-2" data-testid="workflow-routes">
      <div className="flex items-center justify-between">
        <GroupLabel count={workflow.transitions.length}>Routes out</GroupLabel>
        {candidates.length > 0 && (
          <OverflowMenu
            label="Add route to workflow"
            triggerClassName="inline-flex h-[26px] items-center rounded-[var(--radius-md)] px-3 text-secondary font-medium text-[var(--color-fg-mute)] hover:bg-[var(--color-bg-2)] hover:text-[var(--color-fg)]"
            trigger={<>Add route</>}
            testId="workflow-add-route"
            items={candidates.map((candidate) => ({
              key: candidate.id,
              label: navigation.workflowName(candidate.id),
              testId: `workflow-route-option-${candidate.id}`,
              onSelect: () => { run(onAdd(candidate.id)); },
            }))}
          />
        )}
      </div>

      {workflow.transitions.length === 0 && (
        <p className="text-secondary text-[var(--color-fg-mute)]">Tasks finish here. Add a route to hand them to another workflow.</p>
      )}

      <ul className="space-y-0.5">
        {workflow.transitions.map((transition) => {
          const name = navigation.workflowName(transition.to_workflow_id);

          return (
            <li key={transition.id} className={ROW} data-testid="workflow-route-out" onMouseEnter={hover(transition.id)} onMouseLeave={hover(null)}>
              <button type="button" className={ROW_LINK} onClick={() => { navigation.openWorkflow(transition.to_workflow_id); }}>
                <span aria-hidden="true" className="text-[var(--color-fg-faint)]">→</span>
                <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg)]">{name}</span>
                <RouteLabel label={transition.label} />
              </button>
              <button
                type="button"
                aria-label={`Remove route to ${name}`}
                title={`Remove route to ${name}`}
                onClick={() => { run(onRemove(transition.to_workflow_id)); }}
                className="inline-flex h-6 w-6 flex-shrink-0 cursor-pointer items-center justify-center rounded-[var(--radius-md)] text-[var(--color-fg-faint)] opacity-0 hover:bg-[var(--color-bg-3)] hover:text-[var(--color-err)] focus-visible:opacity-100 group-hover:opacity-100"
              >
                ×
              </button>
            </li>
          );
        })}
      </ul>

      {inbound.length > 0 && (
        <div className="space-y-1 pt-2">
          <GroupLabel count={inbound.length}>Routes in</GroupLabel>
          <ul className="space-y-0.5">
            {inbound.map((route) => (
              <li key={route.id} className={ROW} data-testid="workflow-route-in" onMouseEnter={hover(route.id)} onMouseLeave={hover(null)}>
                <button type="button" className={ROW_LINK} onClick={() => { navigation.openWorkflow(route.fromWorkflowId); }}>
                  <span aria-hidden="true" className="text-[var(--color-fg-faint)]">←</span>
                  <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg)]">{navigation.workflowName(route.fromWorkflowId)}</span>
                  <RouteLabel label={route.label} />
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}

      {error && <p role="alert" className="text-secondary text-[var(--color-err)]">{error}</p>}
    </section>
  );
}
