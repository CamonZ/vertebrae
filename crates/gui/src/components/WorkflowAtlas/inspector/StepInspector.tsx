import { useEffect, useMemo, useState } from "react";
import {
  commands,
  type LlmInferenceConfig,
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
import type { AtlasModel, AtlasStep, AtlasWorkflow } from "../layout/types";
import {
  childSessionEntriesFor,
  sessionEntriesFor,
  transitionSessionEntriesFor,
  type SessionEntry,
} from "./routeSessions";
import { kindClass, type AtlasSelection } from "./selection";
import {
  backendTypeForKind,
  buildStepUpdate,
  draftFromStep,
  EMPTY_STEP_DRAFT,
  extractOutputSchema,
  resolveStepTransitions,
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
  model: AtlasModel;
  workflowId: string;
  stepId: string;
  target?: ProjectTarget;
  onSelect: (sel: AtlasSelection) => void;
  onClose: () => void;
  onDeleted?: () => void;
}

export function StepInspector(props: StepInspectorProps) {
  const generation = useProjectScopeGeneration();
  const scopePart = props.target !== undefined ? projectTargetKey(props.target) : String(generation);
  return <StepInspectorContent key={`${scopePart}:${props.workflowId}:${props.stepId}`} {...props} />;
}

function useStepSessionEntries(
  model: AtlasModel,
  workflowId: string,
  stepId: string,
  cfg: Step | null | undefined,
  target: ProjectTarget | undefined,
): SessionEntry[] {
  const sessionStepIds = useMemo(
    () => model.steps.filter((s) => s.workflowId === workflowId && (s.kind === "route" || s.kind === "wait")).map((s) => s.stepId),
    [model.steps, workflowId],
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
    ...transitionSessionEntriesFor(stepId, model.steps.filter((s) => s.workflowId === workflowId)),
  ];
}

function TransitionsSection({ transitions }: { transitions: StepTransition[] }) {
  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">Transitions <span className="n">{transitions.length}</span></div>
      {transitions.length ? (
        <div className="wfd-chiprow">
          {transitions.map((tr) => (
            <button key={tr.key} className={"wfd-trans" + (tr.loop ? " loop" : "")} onClick={tr.onClick} type="button">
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
        <div className="wfd-row"><span className="rk">Order</span><span className="wfd-pill">{step.order}</span></div>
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
  cfg, step, isLoading, kindCls, stepTypeLabel, transitions, sessionEntries, wfById, stepName, selectStep, onSelect,
}: {
  cfg: Step | null | undefined;
  step: AtlasStep;
  isLoading: boolean;
  kindCls: string;
  stepTypeLabel: string;
  transitions: StepTransition[];
  sessionEntries: SessionEntry[];
  wfById: Map<string, AtlasWorkflow>;
  stepName: (id: string) => string;
  selectStep: (id: string) => void;
  onSelect: (sel: AtlasSelection) => void;
}) {
  return (
    <div className="wfd-body">
      <GoalAndHarnessSections cfg={cfg} isLoading={isLoading} />
      <StepBodyPrompt cfg={cfg} step={step} isLoading={isLoading} />
      <OverviewSection step={step} kindCls={kindCls} stepTypeLabel={stepTypeLabel} />
      <StepAgentsAndSkills cfg={cfg} />
      <TransitionsSection transitions={transitions} />
      <ModelSection cfg={cfg} />
      <SchemaAndQuestionsSections cfg={cfg} isLoading={isLoading} outputSchema={extractOutputSchema(cfg)} />
      <PersistenceSection cfg={cfg} isLoading={isLoading} />
      {cfg?.step_type === "llm_inference" && <ConversationSection entries={sessionEntries} stepName={stepName} wfById={wfById} selectStep={selectStep} />}
      <ChildrenSessionSection cfg={cfg} isLoading={isLoading} stepName={stepName} selectStep={selectStep} />
      {cfg?.step_type === "route" && (
        <RouteSections route={cfg.config as RouteConfig | null} isLoading={isLoading} stepName={stepName} wfById={wfById} selectStep={selectStep} onSelect={onSelect} />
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

function useStepInspectorData(model: AtlasModel, workflowId: string, stepId: string, target: ProjectTarget | undefined) {
  const effectiveTarget = target ?? SELECTED_PROJECT_TARGET;
  const { scope } = useProjectQueryTarget(effectiveTarget);
  const wfById = useMemo(() => new Map(model.workflows.map((w) => [w.id, w])), [model.workflows]);
  const wf = wfById.get(workflowId);
  const idx = wf ? wf.stepIds.indexOf(stepId) : -1;
  const step = model.steps.find((s) => s.id === `${workflowId}.${stepId}`) ?? null;
  const { step: cfg, isLoading } = useStep(stepId, effectiveTarget);
  const sessionEntries = useStepSessionEntries(model, workflowId, stepId, cfg, target);
  return { scope, wfById, wf, idx, step, cfg, isLoading, sessionEntries };
}

function StepInspectorContent({ model, workflowId, stepId, target, onSelect, onClose, onDeleted }: StepInspectorProps) {
  const { scope, wfById, wf, idx, step, cfg, isLoading, sessionEntries } = useStepInspectorData(model, workflowId, stepId, target);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState<StepDraft>(EMPTY_STEP_DRAFT);
  const { saving, error, setError, save, remove } = useStepMutations(scope, cfg, step, draft, () => { setEditing(false); }, onDeleted);

  useEffect(() => { setEditing(false); setError(null); }, [stepId, setError]);
  useEffect(() => { if (cfg && !editing) setDraft(draftFromStep(cfg)); }, [cfg, editing]);

  const transitions = useMemo(
    () => (wf && step ? resolveStepTransitions(model, wf, step, idx, wfById, onSelect) : []),
    [model, wf, step, idx, wfById, onSelect],
  );

  if (!wf || !step) return null;

  const stepName = (id: string) => model.steps.find((s) => s.id === `${wf.id}.${id}`)?.name ?? id;
  const selectStep = (id: string) => { onSelect({ type: "step", workflowId: wf.id, stepId: id }); };
  const kindCls = kindClass(step.kind);
  const stepTypeLabel = stepTypeLabelFor(step.stepType) ?? stepTypeLabelFor(cfg?.step_type) ?? backendTypeForKind(step.kind);
  const canEdit = !saving && !isLoading && Boolean(cfg);

  return (
    <div className={"wfd kindspine " + kindCls} data-no-pan>
      <StepHeader
        step={step} idx={idx} kindCls={kindCls} editing={editing} canEdit={canEdit}
        onToggleEdit={() => { setEditing((v) => !v); }} onDelete={() => { void remove(); }} onClose={onClose}
      />
      {editing && (
        <StepEditorForm
          draft={draft} stepType={cfg?.step_type} stepTypeLabel={stepTypeLabel} saving={saving} error={error}
          onChange={(patch) => { setDraft((prev) => ({ ...prev, ...patch })); }} onSave={() => { void save(); }}
        />
      )}
      <StepDetailsBody
        cfg={cfg} step={step} isLoading={isLoading} kindCls={kindCls} stepTypeLabel={stepTypeLabel}
        transitions={transitions} sessionEntries={sessionEntries} wfById={wfById}
        stepName={stepName} selectStep={selectStep} onSelect={onSelect}
      />
    </div>
  );
}
