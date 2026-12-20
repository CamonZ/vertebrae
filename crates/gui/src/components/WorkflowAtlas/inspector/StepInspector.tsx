import { useEffect, useMemo, useState } from "react";
import {
  commands,
  type LlmInferenceConfig,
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
import { PanelCode } from "../../shared/PanelCode";
import { orderedSteps } from "../../WorkflowPanel/workflowSteps";
import { useWorkflowNavigation, type WorkflowNavigation } from "../../WorkflowPanel/workflowNavigation";
import { atlasStepOf } from "../adapter/buildAtlasModel";
import type { AtlasStep } from "../layout/types";
import {
  childSessionEntriesFor,
  sessionEntriesFor,
  transitionSessionEntriesFor,
  type SessionEntry,
} from "./routeSessions";
import { kindClass } from "./selection";
import {
  backendTypeForKind,
  buildStepUpdate,
  draftFromStep,
  EMPTY_STEP_DRAFT,
  extractOutputSchema,
  stepTransitions,
  stepTypeLabelFor,
  type StepDraft,
  type StepTransition,
} from "./stepDraft";
import { StepEditorForm, StepHeader } from "./StepEditorForm";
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
  workflowSteps: readonly AtlasStep[],
  stepId: string,
  cfg: Step | null | undefined,
  target: ProjectTarget | undefined,
): SessionEntry[] {
  const sessionStepIds = useMemo(
    () => workflowSteps.filter((s) => s.kind === "route" || s.kind === "wait").map((s) => s.stepId),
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
    ...transitionSessionEntriesFor(stepId, [...workflowSteps]),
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
          <div className="wfd-text" data-testid="step-harness-value">{cfg?.harness ?? "Sacrum default"}</div>
        </section>
      )}
    </>
  );
}

function OverviewSection({ step, kindCls, stepTypeLabel }: { step: AtlasStep; kindCls: string; stepTypeLabel: string }) {
  const running = step.running > 0 ? <span className="wfd-status live"><span className="pulse" />{step.running}</span> : <span className="wfd-pill">0</span>;
  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">Overview</div>
      <div className="wfd-rows">
        <div className="wfd-row"><span className="rk">Type</span><span data-testid="step-type-badge" className={"wfd-tag " + kindCls}>{stepTypeLabel}</span></div>
        <div className="wfd-row"><span className="rk">Tasks parked</span><span className="wfd-pill">{step.total}</span></div>
        <div className="wfd-row"><span className="rk">Running</span>{running}</div>
      </div>
    </section>
  );
}

function PersistenceSection({ cfg, isLoading }: { cfg: Step | null | undefined; isLoading: boolean }) {
  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">Persistence</div>
      {cfg?.persistence_options ? (
        <PanelCode source={JSON.stringify(cfg.persistence_options, null, 2)} language="json" label="Persistence options" />
      ) : (
        <div className="wfd-placeholder">{isLoading ? "Loading…" : "No persistence configured"}</div>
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
  cfg, step, workflowId, isLoading, kindCls, stepTypeLabel, transitions, sessionEntries, navigation, stepName, selectStep,
}: {
  cfg: Step | null | undefined;
  step: AtlasStep;
  workflowId: string;
  isLoading: boolean;
  kindCls: string;
  stepTypeLabel: string;
  transitions: StepTransition[];
  sessionEntries: SessionEntry[];
  navigation: WorkflowNavigation;
  stepName: (id: string) => string;
  selectStep: (id: string) => void;
}) {
  return (
    <div className="wfd-body">
      <GoalAndHarnessSections cfg={cfg} isLoading={isLoading} />
      <StepBodyPrompt cfg={cfg} step={step} isLoading={isLoading} />
      <OverviewSection step={step} kindCls={kindCls} stepTypeLabel={stepTypeLabel} />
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

function useStepMutations(
  scope: ReturnType<typeof useProjectQueryTarget>["scope"],
  cfg: Step | null | undefined,
  step: AtlasStep | null,
  draft: StepDraft,
  onSaved: () => void,
  onDeleted?: () => void,
) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async () => {
    if (!step) return;
    const built = buildStepUpdate(draft, cfg, step);
    if (!built.ok) { setError(built.error); return; }
    setSaving(true);
    setError(null);
    try {
      await unwrapCommand(commands.updateStep(built.input, requireProjectScope(scope)));
      onSaved();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };
  const remove = async () => {
    if (!step || !window.confirm(`Delete step “${step.name}”?`)) return;
    setSaving(true);
    setError(null);
    try {
      await unwrapCommand(commands.deleteStep(step.stepId, requireProjectScope(scope)));
      onDeleted?.();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };
  return { saving, error, setError, save, remove };
}

function useStepInspectorData(workflows: readonly PipelineWorkflow[], workflow: PipelineWorkflow, stepId: string, target: ProjectTarget | undefined) {
  const effectiveTarget = target ?? SELECTED_PROJECT_TARGET;
  const { scope } = useProjectQueryTarget(effectiveTarget);
  const navigation = useWorkflowNavigation(workflows, effectiveTarget);
  const workflowSteps = useMemo(() => orderedSteps(workflow).map((s, index) => atlasStepOf(workflow.id, s, index)), [workflow]);
  const idx = workflowSteps.findIndex((s) => s.stepId === stepId);
  const step = workflowSteps.at(idx) ?? null;
  const { step: cfg, isLoading } = useStep(stepId, effectiveTarget);
  const sessionEntries = useStepSessionEntries(workflowSteps, stepId, cfg, target);

  return { scope, navigation, workflowSteps, idx, step, cfg, isLoading, sessionEntries };
}

function StepInspectorContent({ workflows, workflow, stepId, target, onClose, onDeleted }: StepInspectorProps) {
  const { scope, navigation, workflowSteps, idx, step, cfg, isLoading, sessionEntries } = useStepInspectorData(workflows, workflow, stepId, target);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState<StepDraft>(EMPTY_STEP_DRAFT);
  const { saving, error, setError, save, remove } = useStepMutations(scope, cfg, step, draft, () => { setEditing(false); }, onDeleted);

  useEffect(() => { setEditing(false); setError(null); }, [stepId, setError]);
  useEffect(() => { if (cfg && !editing) setDraft(draftFromStep(cfg)); }, [cfg, editing]);

  const transitions = useMemo(() => stepTransitions(workflows, workflow, stepId), [workflows, workflow, stepId]);
  const pickerSteps = useMemo(() => workflowSteps.map((s) => ({ id: s.stepId, name: s.name })), [workflowSteps]);

  if (!step) return null;

  const stepName = (id: string) => workflowSteps.find((s) => s.stepId === id)?.name ?? id;
  const selectStep = (id: string) => { navigation.openStep(workflow.id, id); };
  const kindCls = kindClass(step.kind);
  const stepTypeLabel = stepTypeLabelFor(step.stepType) ?? stepTypeLabelFor(cfg?.step_type) ?? backendTypeForKind(step.kind);
  const canEdit = !saving && !isLoading && Boolean(cfg);

  return (
    <div className={"wfd kindspine " + kindCls} data-no-pan>
      <StepHeader
        step={step} idx={idx} kindCls={kindCls} editing={editing} canEdit={canEdit}
        workflowName={navigation.workflowName(workflow.id)} onOpenWorkflow={() => { navigation.openWorkflow(workflow.id); }}
        onToggleEdit={() => { setEditing((v) => !v); }} onDelete={() => { void remove(); }} onClose={onClose}
      />

      {editing && (
        <StepEditorForm
          stepId={step.stepId} workflowSteps={pickerSteps}
          draft={draft} stepType={cfg?.step_type} stepTypeLabel={stepTypeLabel} saving={saving} error={error}
          onChange={(patch) => { setDraft((prev) => ({ ...prev, ...patch })); }} onSave={() => { void save(); }}
        />
      )}

      <StepDetailsBody
        cfg={cfg} step={step} workflowId={workflow.id} isLoading={isLoading} kindCls={kindCls} stepTypeLabel={stepTypeLabel}
        transitions={transitions} sessionEntries={sessionEntries} navigation={navigation}
        stepName={stepName} selectStep={selectStep}
      />
    </div>
  );
}
