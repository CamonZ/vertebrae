import {
  requireProjectScope,
  useProjectScopeGeneration,
} from "../../../stores/projectSelection";
import {
  projectTargetKey,
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../../../query/projectTarget";
import { AcpStepProviderFields } from "./AcpStepProviderFields";
import { StepReasoningEffortField } from "./StepReasoningEffortField";
import { STEP_HARNESS_LABELS, stepReasoningEffort } from "./stepHarnessOptions";
/* ──────────────────────────────────────────────────────────────────
   Workflow Atlas — Inspector content (step mode).

   Rendered as the CONTENT inside a right-docked FloatingDetailPanel shell. The
   topology shape (ordering, transitions, kind) comes from the pure `AtlasModel`;
   the rich configuration (goal, prompt, agents, skills, model, route config,
   structured_inference provider/state/questions) is fetched live
   via `useStep(stepId)` because `PipelineStep` carries none of it.

   Transitions — the implicit forward step plus every explicit out-edge — are
   clickable so you can walk the topology without leaving the panel.

   Route steps list each decision's target and session directive; llm_inference
   steps list the route decisions, transitions and wait_children steps that
   enter them or continue their conversation, read from the workflow's route
   and wait_children steps' cached configs. wait_children steps show the
   conversation their children fork.

   Ported from docs/design/wf-detail.jsx (WfInspector, step branch).
   ────────────────────────────────────────────────────────────────── */
import { useEffect, useMemo, useState } from "react";
import { CloseIcon, IconButton } from "../../panels";
import { OverflowMenu } from "../../molecules/OverflowMenu";
import { IdChip } from "../../shared/HearthPrimitives";
import { useStep, useSteps } from "../../../hooks";
import {
  commands,
  type JsonValue,
  type ExecuteConfig,
  type LlmInferenceConfig,
  type RouteConfig,
  type SessionMode,
  type StepHarness,
  type StructuredInferenceConfig,
  type WaitChildrenConfig,
} from "../../../bindings";
import { unwrapCommand } from "../../../query";
import { PanelCode } from "../../shared/PanelCode";
import { LiquidHighlight } from "../../StepDetail/LiquidHighlight";
import { SchemaTree } from "../../StepDetail/SchemaTree";
import { splitRef } from "../layout/geometry";
import type { AtlasModel, AtlasWorkflow } from "../layout/types";
import type { AtlasSelection } from "./selection";
import { kindClass } from "./selection";
import { StructuredInferenceQuestions } from "./StructuredInferenceQuestions";
import { RhaiScript } from "./RhaiScript";
import {
  childSessionEntriesFor,
  routeDecisions,
  sessionEntriesFor,
  transitionSessionEntriesFor,
  type RouteDecision,
} from "./routeSessions";
import {
  EMPTY_STRUCTURED_INPUT,
  structuredInferenceConfig,
  structuredInferenceInput,
  type StructuredInferenceInput,
} from "../../../utils/stepConfig";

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
  const scopePart =
    props.target !== undefined
      ? projectTargetKey(props.target)
      : String(generation);

  return (
    <StepInspectorContent
      key={`${scopePart}:${props.workflowId}:${props.stepId}`}
      {...props}
    />
  );
}

/** A resolved, clickable transition out of the inspected step. */
interface Transition {
  key: string;
  label: string;
  loop: boolean;
  /** Session directive on this intra-workflow transition, if any; `source`
   *  names the step whose conversation continues when not the target. */
  session: { mode: SessionMode; source: string | null } | null;
  onClick: () => void;
}

function backendTypeForKind(kind: string): string {
  switch (kind) {
    case "human":
      return "human_input";
    case "structured":
      return "structured_inference";
    case "execute":
      return "execute";
    case "wait":
      return "wait_children";
    case "route":
      return "route";
    case "finish":
      return "finish";
    case "stop":
      return "stop";
    default:
      return "llm_inference";
  }
}

function stepTypeLabelFor(value: unknown): string | null {
  if (typeof value === "string" && value.length > 0) return value;
  if (value === null || typeof value !== "object") return null;
  if (!("unsupported" in value)) return null;

  const unsupported = (value as { unsupported?: unknown }).unsupported;
  return typeof unsupported === "string" && unsupported.length > 0
    ? unsupported
    : null;
}

function StepInspectorContent({
  model,
  workflowId,
  stepId,
  target,
  onSelect,
  onClose,
  onDeleted,
}: StepInspectorProps) {
  const effectiveTarget = target ?? SELECTED_PROJECT_TARGET;
  const { scope } = useProjectQueryTarget(effectiveTarget);
  const wfById = useMemo(() => {
    const m = new Map<string, AtlasWorkflow>();
    model.workflows.forEach((w) => m.set(w.id, w));
    return m;
  }, [model.workflows]);

  const wf = wfById.get(workflowId);
  const ref = `${workflowId}.${stepId}`;
  const idx = wf ? wf.stepIds.indexOf(stepId) : -1;
  const step = model.steps.find((s) => s.id === ref) ?? null;

  const { step: cfg, isLoading } = useStep(stepId, effectiveTarget);
  const sessionStepIds = useMemo(
    () =>
      model.steps
        .filter(
          (s) =>
            s.workflowId === workflowId &&
            (s.kind === "route" || s.kind === "wait")
        )
        .map((s) => s.stepId),
    [model.steps, workflowId]
  );
  const sessionSteps = useSteps(
    sessionStepIds,
    cfg?.step_type === "llm_inference",
    ...(target !== undefined ? [target] : [])
  );
  const [editing, setEditing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [goal, setGoal] = useState("");
  const [harness, setHarness] = useState<StepHarness | null>(null);
  const [prompt, setPrompt] = useState("");
  const [script, setScript] = useState("");
  const [agentsText, setAgentsText] = useState("");
  const [skillsText, setSkillsText] = useState("");
  const [transitionsTo, setTransitionsTo] = useState("");
  // The outgoing set the draft started from. Save sends transitions only when
  // the draft differs from it, because `update_step` replaces the whole set.
  const [seededTransitionsTo, setSeededTransitionsTo] = useState("");
  const [acpProvider, setAcpProvider] = useState("");
  const [modelValue, setModelValue] = useState("");
  const [reasoningEffort, setReasoningEffort] = useState("");
  const [outputSchema, setOutputSchema] = useState("");
  const [routeConfig, setRouteConfig] = useState("");
  const [persistenceOptions, setPersistenceOptions] = useState("");
  const [structured, setStructured] = useState<StructuredInferenceInput>(
    EMPTY_STRUCTURED_INPUT
  );

  useEffect(() => {
    setEditing(false);
    setError(null);
  }, [stepId]);

  useEffect(() => {
    if (!cfg || editing) return;
    setName(cfg.name);
    setGoal(cfg.goal ?? "");
    setHarness(cfg.harness ?? null);
    const inferenceConfig =
      cfg.step_type === "llm_inference"
        ? (cfg.config as LlmInferenceConfig | null)
        : null;
    setPrompt(inferenceConfig?.prompt ?? "");
    setScript(
      cfg.step_type === "execute"
        ? ((cfg.config as ExecuteConfig | null)?.script ?? "")
        : ""
    );
    setAgentsText((inferenceConfig?.agents ?? []).join(", "));
    setSkillsText((inferenceConfig?.skills ?? []).join(", "));
    const seededTransitions = (cfg.transitions_to ?? []).join(", ");
    setTransitionsTo(seededTransitions);
    setSeededTransitionsTo(seededTransitions);
    setModelValue(inferenceConfig?.agent_config?.model ?? "");
    setAcpProvider(inferenceConfig?.agent_config?.provider ?? "");
    setReasoningEffort(inferenceConfig?.agent_config?.reasoning_effort ?? "");
    setOutputSchema(
      cfg.config && "output_schema" in cfg.config && cfg.config.output_schema
        ? JSON.stringify(cfg.config.output_schema, null, 2)
        : ""
    );
    setRouteConfig(
      cfg.step_type === "route" &&
        cfg.config &&
        "route_config" in cfg.config &&
        cfg.config.route_config
        ? JSON.stringify(cfg.config.route_config, null, 2)
        : ""
    );
    setPersistenceOptions(
      cfg.persistence_options
        ? JSON.stringify(cfg.persistence_options, null, 2)
        : ""
    );
    setStructured(
      structuredInferenceInput(
        cfg.step_type === "structured_inference"
          ? (cfg.config as StructuredInferenceConfig | null)
          : null
      )
    );
  }, [cfg, editing]);

  const transitions = useMemo<Transition[]>(() => {
    if (!wf || !step) return [];
    const list: Transition[] = [];
    const nameOf = (id: string) =>
      model.steps.find((s) => s.id === `${wf.id}.${id}`)?.name ?? id;
    const sessionTo = (targetId: string): Transition["session"] => {
      const session = step.transitionSessions[targetId];
      if (!session) return null;
      return {
        mode: session.mode,
        source:
          session.step_id && session.step_id !== targetId
            ? nameOf(session.step_id)
            : null,
      };
    };
    // implicit forward step (next in order)
    const nextStepId =
      idx >= 0 && idx < wf.stepIds.length - 1 ? wf.stepIds[idx + 1] : null;
    if (nextStepId && step.kind !== "finish" && step.kind !== "stop") {
      const next = model.steps.find((s) => s.id === `${wf.id}.${nextStepId}`);
      list.push({
        key: "next",
        label: next?.name ?? nextStepId,
        loop: false,
        session: sessionTo(nextStepId),
        onClick: () =>
          onSelect({ type: "step", workflowId: wf.id, stepId: nextStepId }),
      });
    }
    // every explicit out-edge (loop within wf, or handoff to another wf)
    for (const e of model.edges) {
      if (e.from !== ref) continue;
      const [tw, ts] = splitRef(e.to);
      const intra = tw === wf.id;
      const loop = e.kind === "loop";
      // loop / route branch → name the target step (ts is a bare step id);
      // handoff → name the target workflow. Fall back to the raw id only if it
      // can't be resolved.
      const label = intra
        ? (model.steps.find((s) => s.id === `${wf.id}.${ts}`)?.name ?? ts)
        : (wfById.get(tw)?.name ?? tw);
      list.push({
        key: e.id,
        label,
        loop,
        session: intra ? sessionTo(ts) : null,
        onClick: () =>
          intra
            ? onSelect({ type: "step", workflowId: wf.id, stepId: ts })
            : onSelect({ type: "workflow", workflowId: tw }),
      });
    }

    // Forward intra-workflow edges are intentionally omitted from AtlasModel
    // because ordinary steps already expose their implicit next step. A stop
    // boundary has no implicit continuation, so surface its explicit target.
    if (step.kind === "stop") {
      for (const targetId of step.transitionsTo) {
        const key = `${ref}->${wf.id}.${targetId}`;
        if (list.some((transition) => transition.key === key)) continue;
        list.push({
          key,
          label:
            model.steps.find(
              (candidate) => candidate.id === `${wf.id}.${targetId}`
            )?.name ?? targetId,
          loop: false,
          session: sessionTo(targetId),
          onClick: () =>
            onSelect({ type: "step", workflowId: wf.id, stepId: targetId }),
        });
      }
    }
    return list;
  }, [model.edges, model.steps, wf, step, idx, ref, wfById, onSelect]);

  const sessionEntries =
    cfg?.step_type === "llm_inference"
      ? [
          ...sessionEntriesFor(
            stepId,
            sessionStepIds.map((sessionStepId, index) => {
              const sessionStep = sessionSteps[index];
              return {
                routeStepId: sessionStepId,
                routeConfig:
                  sessionStep?.step_type === "route"
                    ? (sessionStep.config as RouteConfig | null)?.route_config
                    : null,
              };
            })
          ),
          ...childSessionEntriesFor(
            stepId,
            sessionStepIds.map((waitStepId, index) => {
              const waitStep = sessionSteps[index];
              return {
                waitStepId,
                session:
                  waitStep?.step_type === "wait_children"
                    ? ((waitStep.config as WaitChildrenConfig | null)
                        ?.session ?? null)
                    : null,
              };
            })
          ),
          ...transitionSessionEntriesFor(
            stepId,
            model.steps.filter((s) => s.workflowId === workflowId)
          ),
        ]
      : [];

  if (!wf || !step) return null;

  const stepName = (id: string) =>
    model.steps.find((s) => s.id === `${wf.id}.${id}`)?.name ?? id;
  const selectStep = (id: string) =>
    onSelect({ type: "step", workflowId: wf.id, stepId: id });
  const sessionTag = (entry: RouteDecision, testId: string) =>
    entry.session ? (
      <span
        data-testid={testId}
        className={"wfd-tag wfd-session " + entry.session.mode}
      >
        {entry.session.mode}
        {entry.session.stepId && entry.session.stepId !== entry.targetStepId ? (
          <> · {stepName(entry.session.stepId)}</>
        ) : null}
      </span>
    ) : (
      <span data-testid={testId} className="wfd-placeholder">
        {entry.targetStepId ? "new (implicit)" : "—"}
      </span>
    );

  const kindCls = kindClass(step.kind);
  const isFinish = step.kind === "finish";
  const isStop = step.kind === "stop";
  const inference =
    cfg?.step_type === "llm_inference"
      ? (cfg.config as LlmInferenceConfig | null)
      : null;
  const executeConfig =
    cfg?.step_type === "execute" ? (cfg.config as ExecuteConfig | null) : null;
  const isExecute = cfg?.step_type === "execute";
  const route =
    cfg?.step_type === "route" ? (cfg.config as RouteConfig | null) : null;
  const structuredConfig =
    cfg?.step_type === "structured_inference"
      ? (cfg.config as StructuredInferenceConfig | null)
      : null;
  const isStructured = cfg?.step_type === "structured_inference";
  const outputConfig =
    cfg?.step_type === "llm_inference" || cfg?.step_type === "wait_children"
      ? (cfg.config as LlmInferenceConfig | WaitChildrenConfig | null)
      : null;
  const childrenSession =
    cfg?.step_type === "wait_children"
      ? ((cfg.config as WaitChildrenConfig | null)?.session ?? null)
      : null;
  const agents = inference?.agents ?? [];
  const skills = inference?.skills ?? [];
  const model_ =
    inference?.agent_config?.model ?? structuredConfig?.model ?? null;
  const structuredState = structuredConfig?.state ?? null;
  const stepTypeLabel =
    stepTypeLabelFor(step.stepType) ??
    stepTypeLabelFor(cfg?.step_type) ??
    backendTypeForKind(step.kind);
  const isInference = cfg?.step_type === "llm_inference";
  const hasRouteConfig = route?.route_config != null;

  const fieldError = (field: string) =>
    error?.toLowerCase().includes(field) ? error : undefined;

  const listValue = (value: string) =>
    value
      .split(/[\n,]/)
      .map((item) => item.trim())
      .filter(Boolean);

  const save = async () => {
    const nextTransitions = listValue(transitionsTo);
    const transitionsChanged =
      nextTransitions.join("\n") !== listValue(seededTransitionsTo).join("\n");
    if (cfg?.step_type === "stop" && nextTransitions.length !== 1) {
      setError("Stop steps require exactly one outgoing transition.");
      return;
    }

    let parsedSchema: JsonValue | null = null;
    if ((outputConfig || isExecute) && outputSchema.trim()) {
      try {
        parsedSchema = JSON.parse(outputSchema) as JsonValue;
      } catch {
        setError("Output schema must be valid JSON.");
        return;
      }
    }
    if (
      isExecute &&
      (parsedSchema === null ||
        typeof parsedSchema !== "object" ||
        Array.isArray(parsedSchema))
    ) {
      setError("Execute steps require a valid output schema.");
      return;
    }

    let structuredPatch: Record<string, JsonValue> | undefined;
    if (isStructured) {
      const result = structuredInferenceConfig(structured);
      if ("error" in result) {
        setError(result.error);
        return;
      }
      structuredPatch = result.config;
    }

    let parsedRouteConfig: JsonValue | null = null;
    if (cfg?.step_type === "route" && routeConfig.trim()) {
      try {
        parsedRouteConfig = JSON.parse(routeConfig) as JsonValue;
      } catch {
        setError("Route config must be valid JSON.");
        return;
      }
    }

    let parsedPersistence: JsonValue | null = null;
    let clearPersistenceOptions = !persistenceOptions.trim();
    if (persistenceOptions.trim()) {
      try {
        parsedPersistence = JSON.parse(persistenceOptions) as JsonValue;
      } catch {
        setError("Persistence options must be valid JSON.");
        return;
      }
      if (
        parsedPersistence === null ||
        typeof parsedPersistence !== "object" ||
        Array.isArray(parsedPersistence)
      ) {
        setError(
          "Persistence options must be an artifact configuration object."
        );
        return;
      }
      const artifact = (parsedPersistence as Record<string, JsonValue>)
        .artifact;
      const logicalName =
        artifact && typeof artifact === "object" && !Array.isArray(artifact)
          ? (artifact as Record<string, JsonValue>).logical_name
          : undefined;
      if (
        Object.keys(parsedPersistence as Record<string, JsonValue>).length !==
          1 ||
        !artifact ||
        typeof artifact !== "object" ||
        Array.isArray(artifact) ||
        Object.keys(artifact as Record<string, JsonValue>).length !== 1 ||
        typeof logicalName !== "string" ||
        !logicalName.trim()
      ) {
        setError(
          'Persistence options must match {"artifact":{"logical_name":"..."}}.'
        );
        return;
      }
      if (isStructured ? !structured.questions.trim() : !outputSchema.trim()) {
        setError("Artifact persistence requires an output schema.");
        return;
      }
      if (
        cfg?.step_type !== "llm_inference" &&
        cfg?.step_type !== "wait_children" &&
        !isStructured
      ) {
        setError("Finish and stop steps cannot persist artifacts.");
        return;
      }
      clearPersistenceOptions = false;
    }

    setSaving(true);
    setError(null);
    if (isInference && harness === "acp" && !acpProvider.trim()) {
      setError("Enter a configured ACP provider ID.");
      setSaving(false);
      return;
    }
    try {
      const config = isExecute
        ? {
            version: executeConfig?.version ?? 1,
            script,
            context: null,
            output_schema: parsedSchema as JsonValue,
          }
        : isInference
          ? {
              prompt: prompt || null,
              agents: listValue(agentsText),
              skills: listValue(skillsText),
              agent_config: {
                ...inference?.agent_config,
                ...(harness === "acp"
                  ? { provider: acpProvider.trim() }
                  : cfg?.harness === "acp"
                    ? { provider: null }
                    : {}),
                ...(harness
                  ? {
                      reasoning_effort: stepReasoningEffort(
                        harness,
                        reasoningEffort
                      ),
                    }
                  : {}),
                model: modelValue || null,
              },
              output_schema: parsedSchema,
            }
          : cfg?.step_type === "wait_children"
            ? { output_schema: parsedSchema }
            : cfg?.step_type === "route"
              ? { route_config: parsedRouteConfig }
              : structuredPatch;
      await unwrapCommand(
        commands.updateStep(
          {
            step_id: stepId,
            name,
            goal,
            harness: isExecute ? null : harness,
            config,
            persistence_options: parsedPersistence,
            clear_persistence_options: clearPersistenceOptions,
            order: step.order,
            transitions_to: transitionsChanged ? nextTransitions : null,
          },
          requireProjectScope(scope)
        )
      );
      setEditing(false);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const remove = async () => {
    if (!window.confirm(`Delete step “${step.name}”?`)) return;
    setSaving(true);
    setError(null);
    try {
      await unwrapCommand(
        commands.deleteStep(stepId, requireProjectScope(scope))
      );
      onDeleted?.();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className={"wfd kindspine " + kindCls} data-no-pan>
      <div className="wfd-hd pane-head">
        <div className="wfd-hd-top">
          <span className="wfd-eyebrow">
            <span className="dot" />
            Step configuration
          </span>
          <button
            className="wfd-action"
            disabled={saving || isLoading || !cfg}
            onClick={() => setEditing((value) => !value)}
            type="button"
          >
            {editing ? "Cancel" : "Edit"}
          </button>
          <OverflowMenu
            label="More step actions"
            triggerClassName="wfd-action wfd-more"
            testId="step-overflow-menu"
            items={[
              {
                key: "delete",
                label: "Delete step",
                danger: true,
                onSelect: () => void remove(),
              },
            ]}
          />
          <span className="wfd-close">
            <IconButton onClick={onClose} ariaLabel="Close panel">
              <CloseIcon />
            </IconButton>
          </span>
        </div>
        <div className="wfd-step-id">
          <span className={"wfd-num " + kindCls}>{idx + 1}</span>
          <div className="wfd-step-name">
            <div className="wfd-title mono">{step.name}</div>
            <IdChip id={step.stepId} kind="step" testId="step-detail-id" />
          </div>
        </div>
      </div>

      {editing ? (
        <section className="wfd-sec wfd-editor" data-testid="step-editor">
          <div className="wfd-lbl">Edit step</div>
          <label>
            Name
            <input value={name} onChange={(e) => setName(e.target.value)} />
          </label>
          <div className="wfd-row">
            Type: {stepTypeLabel} (fixed after creation)
          </div>
          <label>
            Goal
            <textarea value={goal} onChange={(e) => setGoal(e.target.value)} />
          </label>
          {!isExecute ? (
            <label>
              Harness
              <select
                aria-label="Step harness"
                value={harness ?? ""}
                onChange={(event) =>
                  setHarness((event.target.value || null) as StepHarness | null)
                }
              >
                {Object.entries(STEP_HARNESS_LABELS).map(([value, label]) => (
                  <option key={value} value={value}>
                    {label}
                  </option>
                ))}
              </select>
            </label>
          ) : null}
          {isInference ? (
            <>
              <label>
                Prompt
                <PanelCode
                  label="Prompt"
                  language="liquid"
                  source={prompt}
                  onChange={setPrompt}
                  error={fieldError("prompt")}
                />
              </label>
              <label>
                Agents{" "}
                <span className="wfd-help">comma or newline separated</span>
                <input
                  value={agentsText}
                  onChange={(e) => setAgentsText(e.target.value)}
                />
              </label>
              <label>
                Skills{" "}
                <span className="wfd-help">comma or newline separated</span>
                <input
                  value={skillsText}
                  onChange={(e) => setSkillsText(e.target.value)}
                />
              </label>
              {harness === "acp" ? (
                <AcpStepProviderFields
                  provider={acpProvider}
                  model={modelValue}
                  onProvider={(id) => {
                    setAcpProvider(id);
                    setModelValue("");
                  }}
                  onModel={setModelValue}
                />
              ) : (
                <label>
                  Model
                  <input
                    value={modelValue}
                    onChange={(e) => setModelValue(e.target.value)}
                  />
                </label>
              )}
              <StepReasoningEffortField
                harness={harness}
                value={reasoningEffort}
                onChange={setReasoningEffort}
              />
            </>
          ) : null}
          {isStructured ? (
            <StructuredInferenceQuestions
              value={structured}
              onChange={setStructured}
              error={error}
            />
          ) : null}
          {isExecute ? (
            <>
              <label>
                Rhai script
                <PanelCode
                  label="Rhai script"
                  language="rhai"
                  source={script}
                  onChange={setScript}
                  error={fieldError("script")}
                />
              </label>
              <label>
                Output schema
                <PanelCode
                  label="Output schema"
                  language="json"
                  source={outputSchema}
                  onChange={setOutputSchema}
                  error={fieldError("output schema")}
                />
              </label>
            </>
          ) : null}
          <label>
            Transitions{" "}
            <span className="wfd-help">stop requires exactly one</span>
            <input
              value={transitionsTo}
              onChange={(e) => setTransitionsTo(e.target.value)}
            />
          </label>
          {outputConfig ? (
            <label>
              Output schema
              <PanelCode
                label="Output schema"
                language="json"
                source={outputSchema}
                onChange={setOutputSchema}
                error={fieldError("output schema")}
              />
            </label>
          ) : null}
          {cfg?.step_type === "route" ? (
            <label>
              Route config
              <PanelCode
                label="Route config"
                language="json"
                source={routeConfig}
                onChange={setRouteConfig}
                error={fieldError("route config")}
              />
            </label>
          ) : null}
          <label>
            Persistence options
            <PanelCode
              label="Persistence options"
              language="json"
              source={persistenceOptions}
              onChange={setPersistenceOptions}
              error={fieldError("persistence")}
            />
          </label>
          {error ? (
            <div id="step-editor-error" className="wfd-error">
              {error}
            </div>
          ) : null}
          <button
            className="wfd-save"
            disabled={saving || !name.trim()}
            onClick={save}
            type="button"
          >
            {saving ? "Saving…" : "Save step"}
          </button>
        </section>
      ) : null}

      <div className="wfd-body">
        <section className="wfd-sec">
          <div className="wfd-lbl">Goal</div>
          {cfg?.goal ? (
            <div className="wfd-text">{cfg.goal}</div>
          ) : (
            <div className="wfd-placeholder">
              {isLoading ? "Loading…" : "No goal set"}
            </div>
          )}
        </section>

        {!isExecute ? (
          <section className="wfd-sec" data-testid="step-harness-section">
            <div className="wfd-lbl">Harness</div>
            <div className="wfd-text" data-testid="step-harness-value">
              {cfg?.harness ?? "Sacrum default"}
            </div>
          </section>
        ) : null}

        {isStructured ? (
          <section className="wfd-sec" data-testid="structured-state-section">
            <div className="wfd-lbl">State</div>
            {structuredState === null ? (
              <div className="wfd-placeholder">
                {isLoading ? "Loading…" : "No state"}
              </div>
            ) : (
              <div>
                {typeof structuredState === "string" ? (
                  <LiquidHighlight source={structuredState} />
                ) : (
                  <PanelCode
                    source={JSON.stringify(structuredState, null, 2)}
                    language="json"
                    label="State"
                  />
                )}
              </div>
            )}
          </section>
        ) : isExecute ? (
          <section className="wfd-sec" data-testid="execute-script-section">
            <div className="wfd-lbl">Rhai script</div>
            {executeConfig?.script ? (
              <div data-testid="execute-script-value">
                <RhaiScript source={executeConfig.script} />
              </div>
            ) : (
              <div className="wfd-placeholder">
                {isLoading ? "Loading…" : "No script configured"}
              </div>
            )}
          </section>
        ) : (
          <section className="wfd-sec">
            <div className="wfd-lbl">Prompt</div>
            {inference?.prompt ? (
              <LiquidHighlight source={inference.prompt} />
            ) : (
              <div className="wfd-placeholder">
                {isLoading
                  ? "Loading…"
                  : isFinish
                    ? "No prompt — completes task immediately"
                    : isStop
                      ? "No prompt — run boundary is not dispatched"
                      : "No prompt"}
              </div>
            )}
          </section>
        )}

        <section className="wfd-sec">
          <div className="wfd-lbl">Overview</div>
          <div className="wfd-rows">
            <div className="wfd-row">
              <span className="rk">Type</span>
              <span
                data-testid="step-type-badge"
                className={"wfd-tag " + kindCls}
              >
                {stepTypeLabel}
              </span>
            </div>
            <div className="wfd-row">
              <span className="rk">Order</span>
              <span className="wfd-pill">{step.order}</span>
            </div>
            <div className="wfd-row">
              <span className="rk">Tasks parked</span>
              <span className="wfd-pill">{step.total}</span>
            </div>
            <div className="wfd-row">
              <span className="rk">Running</span>
              {step.running > 0 ? (
                <span className="wfd-status live">
                  <span className="pulse" />
                  {step.running}
                </span>
              ) : (
                <span className="wfd-pill">0</span>
              )}
            </div>
          </div>
        </section>

        {!isExecute ? (
          <section className="wfd-sec">
            <div className="wfd-lbl">
              Agents <span className="n">{agents.length}</span>
            </div>
            {agents.length ? (
              <div className="wfd-chiprow">
                {agents.map((a) => (
                  <span key={a} className="wfd-chip">
                    {a}
                  </span>
                ))}
              </div>
            ) : (
              <div className="wfd-placeholder">No agents</div>
            )}
          </section>
        ) : null}

        {!isExecute ? (
          <section className="wfd-sec">
            <div className="wfd-lbl">
              Skills <span className="n">{skills.length}</span>
            </div>
            {skills.length ? (
              <div className="wfd-chiprow">
                {skills.map((s) => (
                  <span key={s} className="wfd-chip">
                    {s}
                  </span>
                ))}
              </div>
            ) : (
              <div className="wfd-placeholder">No skills</div>
            )}
          </section>
        ) : null}

        <section className="wfd-sec">
          <div className="wfd-lbl">
            Transitions <span className="n">{transitions.length}</span>
          </div>
          {transitions.length ? (
            <div className="wfd-chiprow">
              {transitions.map((tr) => (
                <button
                  key={tr.key}
                  className={"wfd-trans" + (tr.loop ? " loop" : "")}
                  onClick={tr.onClick}
                  type="button"
                >
                  <span className="arr">→</span>
                  {tr.label}
                  {tr.session ? (
                    <span
                      data-testid="step-transition-session"
                      className={"wfd-tag wfd-session " + tr.session.mode}
                    >
                      {tr.session.mode}
                      {tr.session.source ? <> · {tr.session.source}</> : null}
                    </span>
                  ) : null}
                </button>
              ))}
            </div>
          ) : (
            <div className="wfd-placeholder">Terminal — no transitions</div>
          )}
        </section>

        {!isExecute ? (
          <section className="wfd-sec">
            <div className="wfd-lbl">Model</div>
            {isStructured ? (
              <div className="wfd-row">
                <span className="rk">Provider</span>
                {structuredConfig?.provider ? (
                  <span className="wfd-pill">{structuredConfig.provider}</span>
                ) : (
                  <span className="wfd-placeholder">none</span>
                )}
              </div>
            ) : null}
            <div className="wfd-row">
              <span className="rk">Primary</span>
              {model_ ? (
                <span className="wfd-pill">{model_}</span>
              ) : (
                <span className="wfd-placeholder">none</span>
              )}
            </div>
          </section>
        ) : null}

        {isStructured ? (
          <section
            className="wfd-sec"
            data-testid="structured-questions-section"
          >
            <div className="wfd-lbl">Questions</div>
            {structuredConfig?.questions ? (
              <PanelCode
                source={JSON.stringify(structuredConfig.questions, null, 2)}
                language="json"
                label="Questions"
              />
            ) : (
              <div className="wfd-placeholder">
                {isLoading ? "Loading…" : "No questions configured"}
              </div>
            )}
          </section>
        ) : null}

        {cfg?.step_type === "llm_inference" ||
        cfg?.step_type === "wait_children" ||
        isExecute ? (
          <section className="wfd-sec">
            <div className="wfd-lbl">Output schema</div>
            {(outputConfig?.output_schema ?? executeConfig?.output_schema) ? (
              <SchemaTree
                schema={
                  (outputConfig?.output_schema ??
                    executeConfig?.output_schema) as Record<string, unknown>
                }
              />
            ) : (
              <div className="wfd-placeholder">
                {isLoading ? "Loading…" : "No output schema"}
              </div>
            )}
          </section>
        ) : null}

        <section className="wfd-sec">
          <div className="wfd-lbl">Persistence</div>
          {cfg?.persistence_options ? (
            <PanelCode
              source={JSON.stringify(cfg.persistence_options, null, 2)}
              language="json"
              label="Persistence options"
            />
          ) : (
            <div className="wfd-placeholder">
              {isLoading ? "Loading…" : "No persistence configured"}
            </div>
          )}
        </section>

        {isInference ? (
          <section className="wfd-sec" data-testid="step-conversation-section">
            <div className="wfd-lbl">
              Conversation <span className="n">{sessionEntries.length}</span>
            </div>
            {sessionEntries.length ? (
              <div className="wfd-rows">
                {sessionEntries.map((entry) => (
                  <div
                    key={entry.key}
                    className="wfd-row"
                    data-testid="step-conversation-entry"
                  >
                    <button
                      className="wfd-trans loop"
                      onClick={() => selectStep(entry.fromStepId)}
                      type="button"
                    >
                      {stepName(entry.fromStepId)} · {entry.decision.label}
                    </button>
                    {entry.role === "destination" ? (
                      sessionTag(entry.decision, "step-conversation-mode")
                    ) : (
                      <span
                        data-testid="step-conversation-mode"
                        className={
                          "wfd-tag wfd-session " + entry.decision.session?.mode
                        }
                      >
                        {entry.decision.session?.mode} →{" "}
                        {entry.decision.targetStepId
                          ? stepName(entry.decision.targetStepId)
                          : entry.decision.targetWorkflowId
                            ? (wfById.get(entry.decision.targetWorkflowId)
                                ?.name ?? entry.decision.targetWorkflowId)
                            : entry.decision.label}
                      </span>
                    )}
                  </div>
                ))}
              </div>
            ) : (
              <div className="wfd-placeholder">
                No session directives — every entry starts a new conversation
              </div>
            )}
          </section>
        ) : null}

        {cfg?.step_type === "wait_children" ? (
          <section className="wfd-sec" data-testid="children-session-section">
            <div className="wfd-lbl">Children session</div>
            {childrenSession ? (
              <div className="wfd-rows">
                <div className="wfd-row">
                  <span
                    data-testid="children-session"
                    className={"wfd-tag wfd-session " + childrenSession.mode}
                  >
                    {childrenSession.mode}
                  </span>
                  {childrenSession.step_id ? (
                    <button
                      className="wfd-trans loop"
                      onClick={() => selectStep(childrenSession.step_id!)}
                      type="button"
                    >
                      {stepName(childrenSession.step_id)}
                    </button>
                  ) : null}
                </div>
              </div>
            ) : (
              <div className="wfd-placeholder">
                {isLoading ? "Loading…" : "Children start new conversations"}
              </div>
            )}
          </section>
        ) : null}

        {cfg?.step_type === "route" && hasRouteConfig ? (
          <section className="wfd-sec" data-testid="route-decisions-section">
            <div className="wfd-lbl">
              Decisions{" "}
              <span className="n">
                {routeDecisions(route?.route_config).length}
              </span>
            </div>
            <div className="wfd-rows">
              {routeDecisions(route?.route_config).map((entry) => (
                <div
                  key={entry.key}
                  className="wfd-row"
                  data-testid="route-decision"
                >
                  <span className="rk">{entry.label}</span>
                  {entry.targetStepId ? (
                    <button
                      className="wfd-trans"
                      onClick={() => selectStep(entry.targetStepId!)}
                      type="button"
                    >
                      <span className="arr">→</span>
                      {stepName(entry.targetStepId)}
                    </button>
                  ) : entry.targetWorkflowId ? (
                    <button
                      className="wfd-trans"
                      onClick={() =>
                        onSelect({
                          type: "workflow",
                          workflowId: entry.targetWorkflowId!,
                        })
                      }
                      type="button"
                    >
                      <span className="arr">→</span>
                      {wfById.get(entry.targetWorkflowId)?.name ??
                        entry.targetWorkflowId}
                    </button>
                  ) : null}
                  {sessionTag(entry, "route-decision-session")}
                </div>
              ))}
            </div>
          </section>
        ) : null}

        {cfg?.step_type === "route" ? (
          <section className="wfd-sec" data-testid="route-config-section">
            <div className="wfd-lbl">Route config</div>
            {isLoading ? (
              <div className="wfd-placeholder">Loading…</div>
            ) : hasRouteConfig ? (
              <div data-testid="route-config-value">
                <PanelCode
                  source={JSON.stringify(route?.route_config, null, 2)}
                  language="json"
                  label="Route config"
                />
              </div>
            ) : (
              <div
                data-testid="route-config-unconfigured"
                className="wfd-placeholder"
              >
                Unconfigured route draft
              </div>
            )}
          </section>
        ) : null}
      </div>
    </div>
  );
}
