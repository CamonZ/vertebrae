import type {
  commands,
  ExecuteConfig,
  JsonValue,
  LlmInferenceConfig,
  RouteConfig,
  SessionMode,
  Step,
  StepHarness,
  StructuredInferenceConfig,
} from "../../../bindings";
import {
  EMPTY_STRUCTURED_INPUT,
  structuredInferenceConfig,
  structuredInferenceInput,
  type StructuredInferenceInput,
} from "../../../utils/stepConfig";
import { splitRef } from "../layout/geometry";
import type { AtlasModel, AtlasStep, AtlasWorkflow } from "../layout/types";
import type { AtlasSelection } from "./selection";
import { stepReasoningEffort } from "./stepHarnessOptions";

export type UpdateStepPayload = Parameters<typeof commands.updateStep>[0];

export interface StepDraft {
  name: string;
  goal: string;
  harness: StepHarness | null;
  prompt: string;
  script: string;
  agentsText: string;
  skillsText: string;
  transitionsTo: string;
  seededTransitionsTo: string;
  acpProvider: string;
  modelValue: string;
  reasoningEffort: string;
  outputSchema: string;
  routeConfig: string;
  persistenceOptions: string;
  structured: StructuredInferenceInput;
}

export const EMPTY_STEP_DRAFT: StepDraft = {
  name: "", goal: "", harness: null, prompt: "", script: "", agentsText: "", skillsText: "",
  transitionsTo: "", seededTransitionsTo: "", acpProvider: "", modelValue: "", reasoningEffort: "",
  outputSchema: "", routeConfig: "", persistenceOptions: "", structured: EMPTY_STRUCTURED_INPUT,
};

export interface StepTransition {
  key: string;
  label: string;
  loop: boolean;
  session: { mode: SessionMode; source: string | null } | null;
  onClick: () => void;
}

const BACKEND_TYPES: Record<string, string> = {
  human: "human_input", structured: "structured_inference", execute: "execute",
  wait: "wait_children", route: "route", finish: "finish", stop: "stop",
};

export const backendTypeForKind = (kind: string): string => BACKEND_TYPES[kind] ?? "llm_inference";

export function stepTypeLabelFor(value: unknown): string | null {
  if (typeof value === "string" && value.length > 0) return value;
  if (value !== null && typeof value === "object" && "unsupported" in value) {
    const raw = (value as { unsupported?: unknown }).unsupported;
    return typeof raw === "string" && raw.length > 0 ? raw : null;
  }
  return null;
}

const isPlainObject = (v: unknown): v is Record<string, JsonValue> =>
  v !== null && typeof v === "object" && !Array.isArray(v);

const parseJson = (raw: string, label: string): { ok: true; value: JsonValue } | { ok: false; error: string } => {
  try {
    return { ok: true, value: JSON.parse(raw) as JsonValue };
  } catch {
    return { ok: false, error: `${label} must be valid JSON.` };
  }
};

const prettyJson = (v: JsonValue | null | undefined): string => (v ? JSON.stringify(v, null, 2) : "");

export const listValue = (value: string): string[] =>
  value.split(/[\n,]/).map((s) => s.trim()).filter(Boolean);

function agentConfigDraft(ac: LlmInferenceConfig["agent_config"]) {
  return {
    acpProvider: ac?.provider ?? "",
    modelValue: ac?.model ?? "",
    reasoningEffort: ac?.reasoning_effort ?? "",
  };
}

function inferenceDraft(inf: LlmInferenceConfig | null) {
  return {
    ...agentConfigDraft(inf?.agent_config),
    prompt: inf?.prompt ?? "",
    agentsText: (inf?.agents ?? []).join(", "),
    skillsText: (inf?.skills ?? []).join(", "),
  };
}

function stepSpecificDraft(cfg: Step) {
  const rawSchema = cfg.config && "output_schema" in cfg.config ? cfg.config.output_schema : null;
  return {
    script: cfg.step_type === "execute" ? ((cfg.config as ExecuteConfig | null)?.script ?? "") : "",
    outputSchema: prettyJson(rawSchema),
    routeConfig: prettyJson(cfg.step_type === "route" ? (cfg.config as RouteConfig | null)?.route_config : null),
    structured: structuredInferenceInput(cfg.step_type === "structured_inference" ? (cfg.config as StructuredInferenceConfig | null) : null),
  };
}

export function draftFromStep(cfg: Step): StepDraft {
  const seeded = cfg.transitions_to.join(", ");
  const inf = cfg.step_type === "llm_inference" ? (cfg.config as LlmInferenceConfig | null) : null;
  return {
    ...inferenceDraft(inf),
    ...stepSpecificDraft(cfg),
    name: cfg.name,
    goal: cfg.goal ?? "",
    harness: cfg.harness ?? null,
    transitionsTo: seeded,
    seededTransitionsTo: seeded,
    persistenceOptions: prettyJson(cfg.persistence_options),
  };
}

function isValidArtifactPersistence(val: Record<string, JsonValue>): boolean {
  const artifact = val.artifact;
  if (Object.keys(val).length !== 1 || !isPlainObject(artifact) || Object.keys(artifact).length !== 1) return false;
  return typeof artifact.logical_name === "string" && artifact.logical_name.trim().length > 0;
}

function validatePersistence(
  draft: StepDraft,
  stepType: Step["step_type"] | undefined,
): { ok: true; value: JsonValue | null; clear: boolean } | { ok: false; error: string } {
  if (!draft.persistenceOptions.trim()) return { ok: true, value: null, clear: true };
  const parsed = parseJson(draft.persistenceOptions, "Persistence options");
  if (!parsed.ok) return parsed;
  if (!isPlainObject(parsed.value)) return { ok: false, error: "Persistence options must be an artifact configuration object." };
  if (!isValidArtifactPersistence(parsed.value)) return { ok: false, error: 'Persistence options must match {"artifact":{"logical_name":"..."}}.' };
  const isStructured = stepType === "structured_inference";
  if (isStructured ? !draft.structured.questions.trim() : !draft.outputSchema.trim()) {
    return { ok: false, error: "Artifact persistence requires an output schema." };
  }
  if (stepType !== "llm_inference" && stepType !== "wait_children" && !isStructured) {
    return { ok: false, error: "Finish and stop steps cannot persist artifacts." };
  }
  return { ok: true, value: parsed.value, clear: false };
}

function buildInferenceConfig(draft: StepDraft, cfg: Step, schema: JsonValue | null): Record<string, JsonValue> {
  const inf = cfg.config as LlmInferenceConfig | null;
  const providerPatch = draft.harness === "acp" ? { provider: draft.acpProvider.trim() } : cfg.harness === "acp" ? { provider: null } : {};
  const reasoningPatch = draft.harness ? { reasoning_effort: stepReasoningEffort(draft.harness, draft.reasoningEffort) } : {};
  return {
    prompt: draft.prompt || null,
    agents: listValue(draft.agentsText),
    skills: listValue(draft.skillsText),
    agent_config: { ...inf?.agent_config, ...providerPatch, ...reasoningPatch, model: draft.modelValue || null },
    output_schema: schema,
  };
}

function parseOutputSchemaConfig(
  draft: StepDraft,
  cfg: Step,
): { ok: true; config: Record<string, JsonValue> } | { ok: false; error: string } {
  let schema: JsonValue | null = null;
  if (draft.outputSchema.trim()) {
    const res = parseJson(draft.outputSchema, "Output schema");
    if (!res.ok) return res;
    schema = res.value;
  }
  if (cfg.step_type === "execute") {
    if (!isPlainObject(schema)) return { ok: false, error: "Execute steps require a valid output schema." };
    const version = (cfg.config as ExecuteConfig | null)?.version ?? 1;
    return { ok: true, config: { version, script: draft.script, context: null, output_schema: schema } };
  }
  if (cfg.step_type === "wait_children") return { ok: true, config: { output_schema: schema } };
  return { ok: true, config: buildInferenceConfig(draft, cfg, schema) };
}

function parseRouteConfig(draft: StepDraft): { ok: true; config: Record<string, JsonValue> } | { ok: false; error: string } {
  if (!draft.routeConfig.trim()) return { ok: true, config: { route_config: null } };
  const res = parseJson(draft.routeConfig, "Route config");
  return res.ok ? { ok: true, config: { route_config: res.value } } : res;
}

function parseStepConfig(
  draft: StepDraft,
  cfg: Step | null | undefined,
): { ok: true; config: Record<string, JsonValue> | undefined } | { ok: false; error: string } {
  if (!cfg) return { ok: true, config: undefined };
  if (cfg.step_type === "structured_inference") {
    const res = structuredInferenceConfig(draft.structured);
    return "error" in res ? { ok: false, error: res.error } : { ok: true, config: res.config };
  }
  if (cfg.step_type === "route") return parseRouteConfig(draft);
  if (cfg.step_type === "llm_inference" || cfg.step_type === "wait_children" || cfg.step_type === "execute") {
    return parseOutputSchemaConfig(draft, cfg);
  }
  return { ok: true, config: undefined };
}

function validateStepTransitionAndAcp(
  draft: StepDraft,
  stepType: Step["step_type"] | undefined,
  nextTransitions: string[],
): string | null {
  if (stepType === "stop" && nextTransitions.length !== 1) return "Stop steps require exactly one outgoing transition.";
  if (stepType === "llm_inference" && draft.harness === "acp" && !draft.acpProvider.trim()) return "Enter a configured ACP provider ID.";
  return null;
}

export function buildStepUpdate(
  draft: StepDraft,
  cfg: Step | null | undefined,
  step: AtlasStep,
): { ok: true; input: UpdateStepPayload } | { ok: false; error: string } {
  const nextTransitions = listValue(draft.transitionsTo);
  const transitionsChanged = nextTransitions.join("\n") !== listValue(draft.seededTransitionsTo).join("\n");
  const preErr = validateStepTransitionAndAcp(draft, cfg?.step_type, nextTransitions);
  if (preErr) return { ok: false, error: preErr };
  const cfgRes = parseStepConfig(draft, cfg);
  if (!cfgRes.ok) return cfgRes;
  const persistence = validatePersistence(draft, cfg?.step_type);
  if (!persistence.ok) return persistence;
  return {
    ok: true,
    input: {
      step_id: step.stepId,
      name: draft.name,
      goal: draft.goal,
      harness: cfg?.step_type === "execute" ? null : draft.harness,
      ...(cfgRes.config !== undefined ? { config: cfgRes.config } : {}),
      persistence_options: persistence.value,
      clear_persistence_options: persistence.clear,
      order: step.order,
      transitions_to: transitionsChanged ? nextTransitions : null,
    },
  };
}

function addStopTransitions(
  list: StepTransition[],
  ref: string,
  wfId: string,
  step: AtlasStep,
  nameOf: (id: string) => string,
  sessionTo: (id: string) => StepTransition["session"],
  selectStep: (id: string) => () => void,
): void {
  if (step.kind !== "stop") return;
  for (const tid of step.transitionsTo) {
    const key = `${ref}->${wfId}.${tid}`;
    if (!list.some((t) => t.key === key)) {
      list.push({ key, label: nameOf(tid), loop: false, session: sessionTo(tid), onClick: selectStep(tid) });
    }
  }
}

function explicitTransitions(
  model: AtlasModel,
  wf: AtlasWorkflow,
  ref: string,
  wfById: Map<string, AtlasWorkflow>,
  nameOf: (id: string) => string,
  sessionTo: (id: string) => StepTransition["session"],
  onSelect: (sel: AtlasSelection) => void,
): StepTransition[] {
  const out: StepTransition[] = [];
  for (const e of model.edges) {
    if (e.from !== ref) continue;
    const [tw, ts] = splitRef(e.to);
    const intra = tw === wf.id;
    out.push({
      key: e.id,
      label: intra ? nameOf(ts) : (wfById.get(tw)?.name ?? tw),
      loop: e.kind === "loop",
      session: intra ? sessionTo(ts) : null,
      onClick: () => {
        onSelect(intra ? { type: "step", workflowId: wf.id, stepId: ts } : { type: "workflow", workflowId: tw });
      },
    });
  }
  return out;
}

export function resolveStepTransitions(
  model: AtlasModel,
  wf: AtlasWorkflow,
  step: AtlasStep,
  idx: number,
  wfById: Map<string, AtlasWorkflow>,
  onSelect: (sel: AtlasSelection) => void,
): StepTransition[] {
  const ref = `${wf.id}.${step.stepId}`;
  const nameOf = (id: string) => model.steps.find((s) => s.id === `${wf.id}.${id}`)?.name ?? id;
  const selectStep = (id: string) => () => { onSelect({ type: "step", workflowId: wf.id, stepId: id }); };
  const sessionTo = (targetId: string): StepTransition["session"] => {
    const s = step.transitionSessions[targetId];
    return s ? { mode: s.mode, source: s.step_id && s.step_id !== targetId ? nameOf(s.step_id) : null } : null;
  };
  const list: StepTransition[] = [];
  const nextStepId = idx >= 0 && idx < wf.stepIds.length - 1 ? wf.stepIds[idx + 1] : undefined;
  if (nextStepId && step.kind !== "finish" && step.kind !== "stop") {
    list.push({ key: "next", label: nameOf(nextStepId), loop: false, session: sessionTo(nextStepId), onClick: selectStep(nextStepId) });
  }
  list.push(...explicitTransitions(model, wf, ref, wfById, nameOf, sessionTo, onSelect));
  addStopTransitions(list, ref, wf.id, step, nameOf, sessionTo, selectStep);
  return list;
}

export function extractOutputSchema(cfg: Step | null | undefined): Record<string, unknown> | null {
  if (!cfg || !cfg.config || !("output_schema" in cfg.config)) return null;
  if (cfg.step_type !== "llm_inference" && cfg.step_type !== "wait_children" && cfg.step_type !== "execute") return null;
  return (cfg.config.output_schema as Record<string, unknown> | null) ?? null;
}
