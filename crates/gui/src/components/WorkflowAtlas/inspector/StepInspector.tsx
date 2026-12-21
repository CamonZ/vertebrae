import { useEffect, useMemo, useState } from "react";
import {
  commands,
  type LlmInferenceConfig,
  type PipelineStep,
  type PipelineWorkflow,
  type RouteConfig,
  type Step,
  type WaitChildrenConfig,
} from "../../../bindings";
import { useStep, useSteps } from "../../../hooks";
import { unwrapCommand } from "../../../query";
import {
  projectTargetKey,
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../../../query/projectTarget";
import { requireProjectScope, useProjectScopeGeneration } from "../../../stores/projectSelection";
import { StepEditForm } from "../../StepPanel/StepEditForm";
import { stepTypeLabel } from "../../StepPanel/stepDraft";
import { useStepGraph } from "../../StepPanel/useStepGraph";
import { refreshWorkflowTopology } from "../../WorkflowPanel/useWorkflowEdits";
import { orderedSteps } from "../../WorkflowPanel/workflowSteps";
import { useWorkflowNavigation, type WorkflowNavigation } from "../../WorkflowPanel/workflowNavigation";
import { kindFor } from "../adapter/buildAtlasModel";
import {
  childSessionEntriesFor,
  sessionEntriesFor,
  transitionSessionEntriesFor,
  type SessionEntry,
} from "./routeSessions";
import { kindClass } from "./selection";
import { extractOutputSchema, stepTransitions, type StepTransition } from "./stepTransitions";
import { StepHeader } from "./StepHeader";
import { STEP_HARNESS_LABELS } from "./stepHarnessOptions";
import {
  ChildrenSessionSection,
  ChipListSection,
  ConversationSection,
  ModelSection,
  RouteSections,
  SchemaAndQuestionsSections,
  StepBodyPrompt,
} from "./StepSections";

export interface StepInspectorProps {
  workflows: readonly PipelineWorkflow[];
  workflow: PipelineWorkflow;
  stepId: string;
  target?: ProjectTarget;
  onClose: () => void;
  onDeleted?: () => void;
}

export function StepInspector(props: StepInspectorProps) {
  const generation = useProjectScopeGeneration();
  const scopePart = props.target !== undefined ? projectTargetKey(props.target) : String(generation);
  return <StepInspectorContent key={`${scopePart}:${props.workflow.id}:${props.stepId}`} {...props} />;
}

function useStepSessionEntries(
  workflowSteps: readonly PipelineStep[],
  stepId: string,
  cfg: Step | null | undefined,
  target: ProjectTarget | undefined,
): SessionEntry[] {
  const sessionStepIds = useMemo(
    () => workflowSteps.filter((s) => s.step_type === "route" || s.step_type === "wait_children").map((s) => s.id),
    [workflowSteps],
  );
  const sessionSteps = useSteps(sessionStepIds, cfg?.step_type === "llm_inference", ...(target !== undefined ? [target] : []));
  if (cfg?.step_type !== "llm_inference") return [];
  return [
    ...sessionEntriesFor(
      stepId,
      sessionStepIds.map((id, i) => ({
        routeStepId: id,
        routeConfig: sessionSteps[i]?.step_type === "route" ? (sessionSteps[i]?.config as RouteConfig | null)?.route_config : null,
      })),
    ),
    ...childSessionEntriesFor(
      stepId,
      sessionStepIds.map((id, i) => ({
        waitStepId: id,
        session: sessionSteps[i]?.step_type === "wait_children" ? ((sessionSteps[i]?.config as WaitChildrenConfig | null)?.session ?? null) : null,
      })),
    ),
    ...transitionSessionEntriesFor(stepId, workflowSteps.map((s) => ({ stepId: s.id, transitionSessions: s.transition_sessions }))),
  ];
}

function TransitionsSection({ transitions, navigation, workflowId }: { transitions: StepTransition[]; navigation: WorkflowNavigation; workflowId: string }) {
  const open = ({ target }: StepTransition) => {
    if (target.kind === "step") navigation.openStep(workflowId, target.stepId);
    else navigation.openWorkflow(target.workflowId);
  };

  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">Transitions <span className="n">{transitions.length}</span></div>
      {transitions.length ? (
        <div className="wfd-chiprow">
          {transitions.map((tr) => (
            <button key={tr.key} className={"wfd-trans" + (tr.loop ? " loop" : "")} onClick={() => { open(tr); }} type="button">
              <span className="arr">→</span>{tr.label}
              {tr.session && (
                <span data-testid="step-transition-session" className={"wfd-tag wfd-session " + tr.session.mode}>
                  {tr.session.mode}{tr.session.source ? <> · {tr.session.source}</> : null}
                </span>
              )}
            </button>
          ))}
        </div>
      ) : (
        <div className="wfd-placeholder">Terminal — no transitions</div>
      )}
    </section>
  );
}

function GoalAndHarnessSections({ cfg, isLoading }: { cfg: Step | null | undefined; isLoading: boolean }) {
  return (
    <>
      <section className="wfd-sec">
        <div className="wfd-lbl">Goal</div>
        {cfg?.goal ? <div className="wfd-text">{cfg.goal}</div> : <div className="wfd-placeholder">{isLoading ? "Loading…" : "No goal set"}</div>}
      </section>
      {cfg?.step_type !== "execute" && (
        <section className="wfd-sec" data-testid="step-harness-section">
          <div className="wfd-lbl">Harness</div>
          <div className="wfd-text" data-testid="step-harness-value">{cfg?.harness ? STEP_HARNESS_LABELS[cfg.harness] : "No harness"}</div>
        </section>
      )}
    </>
  );
}

function OverviewSection({ step, kindCls, typeLabel }: { step: PipelineStep; kindCls: string; typeLabel: string }) {
  const { epic, ticket, task, active } = step.pipeline_counts;
  const running = active > 0 ? <span className="wfd-status live"><span className="pulse" />{active}</span> : <span className="wfd-pill">0</span>;
  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">Overview</div>
      <div className="wfd-rows">
        <div className="wfd-row"><span className="rk">Type</span><span data-testid="step-type-badge" className={"wfd-tag " + kindCls}>{typeLabel}</span></div>
        <div className="wfd-row"><span className="rk">Tasks parked</span><span className="wfd-pill">{epic + ticket + task}</span></div>
        <div className="wfd-row"><span className="rk">Running</span>{running}</div>
      </div>
    </section>
  );
}

function PersistenceSection({ cfg, isLoading }: { cfg: Step | null | undefined; isLoading: boolean }) {
  const name = (cfg?.persistence_options as { artifact?: { logical_name?: string } } | null | undefined)?.artifact?.logical_name;

  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">Save output</div>
      {name ? (
        <div className="wfd-row"><span className="rk">Artifact</span><span className="wfd-pill" data-testid="step-artifact-name">{name}</span></div>
      ) : (
        <div className="wfd-placeholder">{isLoading ? "Loading…" : "Output is not saved as an artifact"}</div>
      )}
    </section>
  );
}

function StepAgentsAndSkills({ cfg }: { cfg: Step | null | undefined }) {
  if (cfg?.step_type === "execute") return null;
  const inf = cfg?.step_type === "llm_inference" ? (cfg.config as LlmInferenceConfig | null) : null;
  return (
    <>
      <ChipListSection title="Agents" items={inf?.agents ?? []} empty="No agents" />
      <ChipListSection title="Skills" items={inf?.skills ?? []} empty="No skills" />
    </>
  );
}

function StepDetailsBody({
  cfg, step, workflowId, isLoading, kindCls, typeLabel, transitions, sessionEntries, navigation, stepName, selectStep,
}: {
  cfg: Step | null | undefined;
  step: PipelineStep;
  workflowId: string;
  isLoading: boolean;
  kindCls: string;
  typeLabel: string;
  transitions: StepTransition[];
  sessionEntries: SessionEntry[];
  navigation: WorkflowNavigation;
  stepName: (id: string) => string;
  selectStep: (id: string) => void;
}) {
  return (
    <div className="wfd-body">
      <GoalAndHarnessSections cfg={cfg} isLoading={isLoading} />
      <StepBodyPrompt cfg={cfg} kind={kindFor(step)} isLoading={isLoading} />
      <OverviewSection step={step} kindCls={kindCls} typeLabel={typeLabel} />
      <StepAgentsAndSkills cfg={cfg} />
      <TransitionsSection transitions={transitions} navigation={navigation} workflowId={workflowId} />
      <ModelSection cfg={cfg} />
      <SchemaAndQuestionsSections cfg={cfg} isLoading={isLoading} outputSchema={extractOutputSchema(cfg)} />
      <PersistenceSection cfg={cfg} isLoading={isLoading} />
      {cfg?.step_type === "llm_inference" && <ConversationSection entries={sessionEntries} stepName={stepName} workflowName={navigation.workflowName} selectStep={selectStep} />}
      <ChildrenSessionSection cfg={cfg} isLoading={isLoading} stepName={stepName} selectStep={selectStep} />
      {cfg?.step_type === "route" && (
        <RouteSections
          route={cfg.config as RouteConfig | null} isLoading={isLoading} stepName={stepName}
          workflowName={navigation.workflowName} selectStep={selectStep} openWorkflow={navigation.openWorkflow}
        />
      )}
    </div>
  );
}

function useStepRemoval(
  scope: ReturnType<typeof useProjectQueryTarget>["scope"],
  step: PipelineStep | null,
  onDeleted?: () => void,
) {
  const [removing, setRemoving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const remove = async () => {
    if (!step || !window.confirm(`Delete step “${step.name}”?`)) return;

    setRemoving(true);
    setError(null);
    try {
      await unwrapCommand(commands.deleteStep(step.id, requireProjectScope(scope)));
      onDeleted?.();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setRemoving(false);
    }
  };

  return { removing, error, remove };
}

function useStepInspectorData(workflows: readonly PipelineWorkflow[], workflow: PipelineWorkflow, stepId: string, target: ProjectTarget | undefined) {
  const effectiveTarget = target ?? SELECTED_PROJECT_TARGET;
  const { scope } = useProjectQueryTarget(effectiveTarget);
  const navigation = useWorkflowNavigation(workflows, effectiveTarget);
  const workflowSteps = useMemo(() => orderedSteps(workflow), [workflow]);
  const idx = workflowSteps.findIndex((s) => s.id === stepId);
  const step = workflowSteps.at(idx) ?? null;
  const { step: cfg, isLoading, refetch } = useStep(stepId, effectiveTarget);
  const sessionEntries = useStepSessionEntries(workflowSteps, stepId, cfg, target);

  return { scope, navigation, workflowSteps, idx, step, cfg, isLoading, refetch, sessionEntries };
}

const kindTypeOf = (step: PipelineStep, cfg: Step | null | undefined): Step["step_type"] =>
  cfg?.step_type ?? (step.step_type as Step["step_type"] | null) ?? "llm_inference";

const editableStep = (cfg: Step | null | undefined): (Step & { id: string }) | null =>
  cfg?.id ? { ...cfg, id: cfg.id } : null;

function StepInspectorContent({ workflows, workflow, stepId, target, onClose, onDeleted }: StepInspectorProps) {
  const { scope, navigation, workflowSteps, idx, step, cfg, isLoading, refetch, sessionEntries } = useStepInspectorData(workflows, workflow, stepId, target);
  const [editing, setEditing] = useState(false);
  const graph = useStepGraph(editing ? workflow : undefined, workflows, stepId, target ?? SELECTED_PROJECT_TARGET);
  const { removing, error, remove } = useStepRemoval(scope, step, onDeleted);

  useEffect(() => { setEditing(false); }, [stepId]);

  const transitions = useMemo(() => stepTransitions(workflows, workflow, stepId), [workflows, workflow, stepId]);

  if (!step) return null;

  const stepName = (id: string) => workflowSteps.find((s) => s.id === id)?.name ?? id;
  const selectStep = (id: string) => { navigation.openStep(workflow.id, id); };
  const kindCls = kindClass(kindFor(step));
  const typeLabel = stepTypeLabel(kindTypeOf(step, cfg));
  const editable = editableStep(cfg);

  const saved = async () => {
    await refreshWorkflowTopology(requireProjectScope(scope));
    refetch();
    setEditing(false);
  };

  return (
    <div className={"wfd kindspine " + kindCls} data-no-pan>
      <StepHeader
        name={step.name} stepId={step.id} idx={idx} kindCls={kindCls} editing={editing} canEdit={editable !== null && !removing && !isLoading}
        workflowName={navigation.workflowName(workflow.id)} onOpenWorkflow={() => { navigation.openWorkflow(workflow.id); }}
        onToggleEdit={() => { setEditing((v) => !v); }} onDelete={() => { void remove(); }} onClose={onClose}
      />

      {error && <div role="alert" className="wfd-error">{error}</div>}

      {editing && editable && scope ? (
        <StepEditForm step={editable} graph={graph} scope={scope} onSaved={saved} onCancel={() => { setEditing(false); }} />
      ) : (
        <StepDetailsBody
          cfg={cfg} step={step} workflowId={workflow.id} isLoading={isLoading} kindCls={kindCls} typeLabel={typeLabel}
          transitions={transitions} sessionEntries={sessionEntries} navigation={navigation}
          stepName={stepName} selectStep={selectStep}
        />
      )}
    </div>
  );
}
