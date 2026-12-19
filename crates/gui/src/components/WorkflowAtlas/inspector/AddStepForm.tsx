import { useState } from "react";
import {
  commands,
  type JsonValue,
  type StepHarness,
  type StepType,
} from "../../../bindings";
import { unwrapCommand } from "../../../query";
import type { useProjectQueryTarget } from "../../../query/projectTarget";
import { requireProjectScope } from "../../../stores/projectSelection";
import {
  EMPTY_STRUCTURED_INPUT,
  structuredInferenceConfig,
  type StructuredInferenceInput,
} from "../../../utils/stepConfig";
import type { AtlasWorkflow } from "../layout/types";
import { AcpStepProviderFields } from "./AcpStepProviderFields";
import { STEP_HARNESS_LABELS, stepReasoningEffort } from "./stepHarnessOptions";
import { StepReasoningEffortField } from "./StepReasoningEffortField";
import { StructuredInferenceQuestions } from "./StructuredInferenceQuestions";

interface NewStepDraft {
  name: string;
  type: StepType;
  harness: StepHarness | null;
  acpProvider: string;
  acpModel: string;
  reasoningEffort: string;
  transition: string;
  structured: StructuredInferenceInput;
}

const EMPTY_NEW_STEP: NewStepDraft = {
  name: "",
  type: "llm_inference",
  harness: null,
  acpProvider: "",
  acpModel: "",
  reasoningEffort: "",
  transition: "",
  structured: EMPTY_STRUCTURED_INPUT,
};

const STEP_TYPE_OPTIONS = [
  "llm_inference",
  "structured_inference",
  "route",
  "wait_children",
  "human_input",
  "stop",
  "finish",
] as const;

function buildInferenceCreateConfig(
  draft: NewStepDraft,
): { ok: true; config: Record<string, JsonValue> } | { ok: false; error: string } {
  const acp = draft.harness === "acp";
  const reasoning = draft.harness ? stepReasoningEffort(draft.harness, draft.reasoningEffort) : null;
  if (acp && !draft.acpProvider.trim()) return { ok: false, error: "Enter a configured ACP provider ID." };
  if (!acp && !reasoning) return { ok: true, config: {} };
  const acpFields = acp ? { provider: draft.acpProvider.trim(), model: draft.acpModel.trim() || null } : {};
  return { ok: true, config: { agent_config: { ...acpFields, reasoning_effort: reasoning } } };
}

function buildCreateStepConfig(
  draft: NewStepDraft,
): { ok: true; config: Record<string, JsonValue> | null } | { ok: false; error: string } {
  if (draft.type === "llm_inference") return buildInferenceCreateConfig(draft);
  if (draft.type === "structured_inference") {
    const res = structuredInferenceConfig(draft.structured);
    return "error" in res ? { ok: false, error: res.error } : { ok: true, config: res.config };
  }
  if (draft.type === "route" || draft.type === "wait_children") return { ok: true, config: {} };
  return { ok: true, config: null };
}

function AddStepTypeFields({ draft, patch }: { draft: NewStepDraft; patch: (p: Partial<NewStepDraft>) => void }) {
  if (draft.type === "structured_inference") {
    return <StructuredInferenceQuestions value={draft.structured} onChange={(structured) => { patch({ structured }); }} />;
  }
  if (draft.type !== "llm_inference") return null;
  return (
    <>
      {draft.harness === "acp" && (
        <AcpStepProviderFields
          provider={draft.acpProvider}
          model={draft.acpModel}
          onProvider={(acpProvider) => { patch({ acpProvider, acpModel: "" }); }}
          onModel={(acpModel) => { patch({ acpModel }); }}
        />
      )}
      <StepReasoningEffortField
        harness={draft.harness}
        value={draft.reasoningEffort}
        onChange={(reasoningEffort) => { patch({ reasoningEffort }); }}
      />
    </>
  );
}

export function AddStepForm({
  wf,
  scope,
  onCreated,
}: {
  wf: AtlasWorkflow;
  scope: ReturnType<typeof useProjectQueryTarget>["scope"];
  onCreated: (stepId: string | null) => void;
}) {
  const [draft, setDraft] = useState<NewStepDraft>(EMPTY_NEW_STEP);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const patch = (p: Partial<NewStepDraft>) => { setDraft((prev) => ({ ...prev, ...p })); };

  const submit = async () => {
    const transition = draft.transition.trim();
    if (!draft.name.trim()) { setError("Step name is required."); return; }
    if (draft.type === "stop" && !transition) { setError("Stop steps require exactly one outgoing transition."); return; }
    const cfgRes = buildCreateStepConfig(draft);
    if (!cfgRes.ok) { setError(cfgRes.error); return; }

    setBusy(true);
    setError(null);
    try {
      const created = await unwrapCommand(
        commands.createStep(
          {
            workflow_id: wf.id,
            name: draft.name.trim(),
            goal: null,
            config: cfgRes.config,
            order: wf.stepIds.length,
            transitions_to: transition ? [transition] : [],
            step_type: draft.type,
            harness: draft.harness,
          },
          requireProjectScope(scope),
        ),
      );
      setDraft(EMPTY_NEW_STEP);
      onCreated(created.id || null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="wfd-editor" data-testid="step-create-editor">
      <label>
        Name
        <input value={draft.name} onChange={(e) => { patch({ name: e.target.value }); }} placeholder="Step name" />
      </label>
      <label>
        Type
        <select
          value={typeof draft.type === "string" ? draft.type : "llm_inference"}
          onChange={(e) => { patch({ type: e.target.value as StepType }); }}
        >
          {STEP_TYPE_OPTIONS.map((t) => <option key={t} value={t}>{t}</option>)}
        </select>
      </label>
      <label>
        Harness
        <select
          aria-label="Step harness"
          value={draft.harness ?? ""}
          onChange={(e) => { patch({ harness: (e.target.value || null) as StepHarness | null }); }}
        >
          <option value="">Use Sacrum default</option>
          {Object.entries(STEP_HARNESS_LABELS).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
        </select>
      </label>
      <AddStepTypeFields draft={draft} patch={patch} />
      <label>
        Transition target
        <input
          value={draft.transition}
          onChange={(e) => { patch({ transition: e.target.value }); }}
          placeholder={draft.type === "stop" ? "Required step id" : "Optional step id"}
        />
      </label>
      {error && <div className="wfd-error">{error}</div>}
      <button className="wfd-save" disabled={busy || !draft.name.trim()} onClick={() => { void submit(); }} type="button">
        {busy ? "Creating…" : "Create step"}
      </button>
    </div>
  );
}
