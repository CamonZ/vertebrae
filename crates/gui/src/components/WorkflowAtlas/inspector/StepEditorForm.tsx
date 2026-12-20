import { OverflowMenu } from "../../molecules/OverflowMenu";
import { CloseIcon, IconButton } from "../../panels";
import { IdChip } from "../../shared/HearthPrimitives";
import type { AtlasStep } from "../layout/types";
import type { PipelineStep, Step, StepHarness } from "../../../bindings";
import { PanelCode } from "../../shared/PanelCode";
import { AcpStepProviderFields } from "./AcpStepProviderFields";
import { StepReasoningEffortField } from "./StepReasoningEffortField";
import { StepTransitionsPicker } from "./StepTransitionsPicker";
import { StructuredInferenceQuestions } from "./StructuredInferenceQuestions";
import { STEP_HARNESS_LABELS } from "./stepHarnessOptions";
import type { StepDraft } from "./stepDraft";

export function StepHeader({
  step, idx, kindCls, workflowName, editing, canEdit, onOpenWorkflow, onToggleEdit, onDelete, onClose,
}: {
  step: AtlasStep;
  idx: number;
  kindCls: string;
  workflowName: string;
  editing: boolean;
  onOpenWorkflow: () => void;
  canEdit: boolean;
  onToggleEdit: () => void;
  onDelete: () => void;
  onClose: () => void;
}) {
  return (
    <div className="wfd-hd pane-head">
      <div className="wfd-hd-top">
        <button type="button" className="wfd-eyebrow wfd-crumb" title={`Open workflow ${workflowName}`} onClick={onOpenWorkflow}>
          <span className="dot" />{workflowName} <span aria-hidden="true">›</span> Step
        </button>
        <button className="wfd-action" disabled={!canEdit} onClick={onToggleEdit} type="button">
          {editing ? "Cancel" : "Edit"}
        </button>
        <OverflowMenu
          label="More step actions"
          triggerClassName="wfd-action wfd-more"
          testId="step-overflow-menu"
          items={[{ key: "delete", label: "Delete step", danger: true, onSelect: onDelete }]}
        />
        <span className="wfd-close"><IconButton onClick={onClose} ariaLabel="Close panel"><CloseIcon /></IconButton></span>
      </div>
      <div className="wfd-step-id">
        <span className={"wfd-num " + kindCls}>{idx + 1}</span>
        <div className="wfd-step-name">
          <div className="wfd-title">{step.name}</div>
          <IdChip id={step.stepId} kind="step" testId="step-detail-id" />
        </div>
      </div>
    </div>
  );
}

interface StepEditorFormProps {
  stepId: string;
  workflowSteps: readonly Pick<PipelineStep, "id" | "name">[];
  draft: StepDraft;
  stepType: Step["step_type"] | undefined;
  stepTypeLabel: string;
  saving: boolean;
  error: string | null;
  onChange: (patch: Partial<StepDraft>) => void;
  onSave: () => void;
}

function CodeField({
  label, language, source, onChange, error,
}: {
  label: string;
  language: "liquid" | "rhai" | "json";
  source: string;
  onChange: (value: string) => void;
  error: string | undefined;
}) {
  return (
    <label>
      {label}
      <PanelCode label={label} language={language} source={source} onChange={onChange} {...(error !== undefined ? { error } : {})} />
    </label>
  );
}

function InferenceEditorFields({
  draft,
  fieldError,
  onChange,
}: {
  draft: StepDraft;
  fieldError: (needle: string) => string | undefined;
  onChange: (patch: Partial<StepDraft>) => void;
}) {
  return (
    <>
      <CodeField label="Prompt" language="liquid" source={draft.prompt} onChange={(prompt) => { onChange({ prompt }); }} error={fieldError("prompt")} />
      <label>
        Agents <span className="wfd-help">comma or newline separated</span>
        <input value={draft.agentsText} onChange={(e) => { onChange({ agentsText: e.target.value }); }} />
      </label>
      <label>
        Skills <span className="wfd-help">comma or newline separated</span>
        <input value={draft.skillsText} onChange={(e) => { onChange({ skillsText: e.target.value }); }} />
      </label>
      {draft.harness === "acp" ? (
        <AcpStepProviderFields
          provider={draft.acpProvider}
          model={draft.modelValue}
          onProvider={(acpProvider) => { onChange({ acpProvider, modelValue: "" }); }}
          onModel={(modelValue) => { onChange({ modelValue }); }}
        />
      ) : (
        <label>
          Model
          <input value={draft.modelValue} onChange={(e) => { onChange({ modelValue: e.target.value }); }} />
        </label>
      )}
      <StepReasoningEffortField
        harness={draft.harness}
        value={draft.reasoningEffort}
        onChange={(reasoningEffort) => { onChange({ reasoningEffort }); }}
      />
    </>
  );
}

function StepTypeSpecificFields({
  stepType, draft, error, fieldError, onChange,
}: {
  stepType: Step["step_type"] | undefined;
  draft: StepDraft;
  error: string | null;
  fieldError: (needle: string) => string | undefined;
  onChange: (patch: Partial<StepDraft>) => void;
}) {
  if (stepType === "llm_inference") return <InferenceEditorFields draft={draft} fieldError={fieldError} onChange={onChange} />;
  if (stepType === "structured_inference") {
    return <StructuredInferenceQuestions value={draft.structured} onChange={(structured) => { onChange({ structured }); }} error={error} />;
  }
  if (stepType === "execute") {
    return (
      <>
        <CodeField label="Rhai script" language="rhai" source={draft.script} onChange={(script) => { onChange({ script }); }} error={fieldError("script")} />
        <CodeField label="Output schema" language="json" source={draft.outputSchema} onChange={(outputSchema) => { onChange({ outputSchema }); }} error={fieldError("output schema")} />
      </>
    );
  }
  return null;
}

export function StepEditorForm({
  stepId, workflowSteps, draft, stepType, stepTypeLabel, saving, error, onChange, onSave,
}: StepEditorFormProps) {
  const isExecute = stepType === "execute";
  const hasOutputConfig = stepType === "llm_inference" || stepType === "wait_children";
  const fieldError = (needle: string): string | undefined =>
    error?.toLowerCase().includes(needle) ? error : undefined;

  return (
    <section className="wfd-sec wfd-editor" data-testid="step-editor">
      <div className="wfd-lbl">Edit step</div>
      <label>
        Name
        <input value={draft.name} onChange={(e) => { onChange({ name: e.target.value }); }} />
      </label>
      <div className="wfd-row">Type: {stepTypeLabel} (fixed after creation)</div>
      <label>
        Goal
        <textarea value={draft.goal} onChange={(e) => { onChange({ goal: e.target.value }); }} />
      </label>
      {!isExecute && (
        <label>
          Harness
          <select
            aria-label="Step harness"
            value={draft.harness ?? ""}
            onChange={(e) => { onChange({ harness: (e.target.value || null) as StepHarness | null }); }}
          >
            {Object.entries(STEP_HARNESS_LABELS).map(([value, label]) => (
              <option key={value} value={value}>{label}</option>
            ))}
          </select>
        </label>
      )}
      <StepTypeSpecificFields stepType={stepType} draft={draft} error={error} fieldError={fieldError} onChange={onChange} />
      <StepTransitionsPicker
        label="Next steps"
        {...(stepType === "stop" ? { help: "stop requires exactly one", limit: 1 } : {})}
        steps={workflowSteps}
        selfId={stepId}
        value={draft.transitionsTo}
        onChange={(transitionsTo) => { onChange({ transitionsTo }); }}
      />
      {hasOutputConfig && (
        <CodeField label="Output schema" language="json" source={draft.outputSchema} onChange={(outputSchema) => { onChange({ outputSchema }); }} error={fieldError("output schema")} />
      )}
      {stepType === "route" && (
        <CodeField label="Route config" language="json" source={draft.routeConfig} onChange={(routeConfig) => { onChange({ routeConfig }); }} error={fieldError("route config")} />
      )}
      <CodeField label="Persistence options" language="json" source={draft.persistenceOptions} onChange={(persistenceOptions) => { onChange({ persistenceOptions }); }} error={fieldError("persistence")} />
      {error && <div id="step-editor-error" className="wfd-error">{error}</div>}
      <button className="wfd-save" disabled={saving || !draft.name.trim()} onClick={onSave} type="button">
        {saving ? "Saving…" : "Save step"}
      </button>
    </section>
  );
}
