import type { ReactNode } from "react";
import type { PipelineStep, StepHarness, StepType } from "../../bindings";
import { Toggle } from "../Toggle";
import { STEP_HARNESS_LABELS } from "../WorkflowAtlas/inspector/stepHarnessOptions";
import { StepTransitionsPicker } from "../WorkflowAtlas/inspector/StepTransitionsPicker";
import { AgentConfigFields } from "./AgentConfigFields";
import { ChoiceField, CodeField, TextField, TokenListField } from "./fields";
import { QuestionBuilder } from "./QuestionBuilder";
import { harnessesFor, isPersistable, STEP_TYPES, stepTypeLabel, usesHarness, draftProviderId, withProvider, withType, type FieldErrors, type StepDraft } from "./stepDraft";
import { isInference, modelOptions, providerHelp, providerOptions, selectedProvider, type StepProvider } from "./stepProviders";
import { useStepProviders } from "./useStepProviders";

const BARE_FIELD = "w-full bg-transparent p-0 text-[var(--color-fg)] placeholder:text-[var(--color-fg-faint)]";

const TYPE_HELP: Record<StepType, string> = {
  llm_inference: "An agent works on the task from a prompt, with tools.",
  structured_inference: "A System1 model answers typed questions about some state.",
  execute: "A Rhai script transforms data without a model.",
  route: "Picks the next step or workflow from the previous output.",
  wait_children: "Waits until the task's children finish.",
  human_input: "Pauses until a person answers.",
  stop: "Ends the run here; the task resumes at its next step.",
  finish: "Completes the task.",
};

const TYPE_OPTIONS = STEP_TYPES.map((type) => ({ value: type, label: stepTypeLabel(type) }));

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-3" aria-label={title}>
      <h4 className="text-secondary font-medium text-[var(--color-fg-soft)]">{title}</h4>
      {children}
    </section>
  );
}

interface SectionProps {
  draft: StepDraft;
  errors: FieldErrors;
  patch: (patch: Partial<StepDraft>) => void;
  provider: StepProvider;
}

function OutputSchemaField({ draft, errors, patch, required }: Omit<SectionProps, "provider"> & { required: boolean }) {
  return (
    <CodeField
      label="Output schema"
      lines={8}
      language="json"
      value={draft.outputSchema}
      onChange={(outputSchema) => { patch({ outputSchema }); }}
      help={required ? "JSON Schema the script's result must match" : "Optional JSON Schema the output must match"}
      error={errors.output_schema}
    />
  );
}

function LlmFields({ draft, errors, patch, provider }: SectionProps) {
  return (
    <>
      <Group title="Instructions">
        <CodeField label="Prompt" language="liquid" value={draft.prompt} onChange={(prompt) => { patch({ prompt }); }} help="Liquid template; {{ task.title }} and friends are filled in at run time" error={errors.prompt} />
        <TokenListField label="Agents" value={draft.agents} onChange={(agents) => { patch({ agents }); }} placeholder="Add an agent, then press Enter" />
        <TokenListField label="Skills" value={draft.skills} onChange={(skills) => { patch({ skills }); }} placeholder="Add a skill, then press Enter" />
      </Group>

      <Group title="Model and tools">
        <AgentConfigFields harness={draft.harness ?? "claude"} provider={provider} value={draft.agent} errors={errors} onChange={(agent) => { patch({ agent }); }} />
      </Group>

      <Group title="Output">
        <OutputSchemaField draft={draft} errors={errors} patch={patch} required={false} />
      </Group>
    </>
  );
}

function StructuredFields({ draft, errors, patch, provider }: SectionProps) {
  return (
    <>
      <Group title="Inference">
        <div className="grid grid-cols-2 gap-3">
          <ChoiceField label="Model" value={draft.model} options={modelOptions(provider, draft.model, draft.model ? null : "Pick a model")} onChange={(model) => { patch({ model }); }} error={errors.model} testId="step-model-select" />
        </div>
      </Group>

      <Group title="State and questions">
        <CodeField label="State" language={/[{][{%]/.test(draft.state) ? "liquid" : "json"} value={draft.state} onChange={(state) => { patch({ state }); }} help="JSON, or a {{ dotted.path }} template" error={errors.state} />
        <QuestionBuilder value={draft.questions} error={errors.questions} onChange={(questions) => { patch({ questions }); }} />
      </Group>
    </>
  );
}

function ExecuteFields({ draft, errors, patch }: SectionProps) {
  return (
    <Group title="Script">
      <CodeField label="Rhai script" lines={12} language="rhai" value={draft.script} onChange={(script) => { patch({ script }); }} error={errors.script} />
      <OutputSchemaField draft={draft} errors={errors} patch={patch} required />
      <CodeField label="Context" language="json" value={draft.context} onChange={(context) => { patch({ context }); }} help="Optional JSON object the script reads as inputs; inputs passed at dispatch win" error={errors.context} />
    </Group>
  );
}

function RouteFields({ draft, errors, patch }: SectionProps) {
  return (
    <Group title="Routing">
      <CodeField label="Route config" lines={8} language="json" value={draft.routeConfig} onChange={(routeConfig) => { patch({ routeConfig }); }} help="Leave empty to save an unconfigured route" error={errors.route_config} />
    </Group>
  );
}

function WaitFields(props: SectionProps) {
  return (
    <Group title="Output">
      <OutputSchemaField {...props} required={false} />
    </Group>
  );
}

const TYPE_FIELDS: Partial<Record<StepType, (props: SectionProps) => ReactNode>> = {
  llm_inference: LlmFields,
  structured_inference: StructuredFields,
  execute: ExecuteFields,
  route: RouteFields,
  wait_children: WaitFields,
};

function TypeFields(props: SectionProps) {
  const Fields = TYPE_FIELDS[props.draft.type];
  return Fields ? <Fields {...props} /> : null;
}

function PersistenceFields({ draft, errors, patch }: SectionProps) {
  if (!isPersistable(draft.type)) return null;

  return (
    <Group title="Save output">
      <div className="flex items-center gap-2">
        <Toggle checked={draft.persist} label="Save output as artifact" onChange={(persist) => { patch({ persist }); }} />
        <span className="text-secondary text-[var(--color-fg-soft)]">Save each run's output as an artifact</span>
      </div>
      {draft.persist && (
        <TextField label="Artifact name" mono value={draft.artifactName} onChange={(artifactName) => { patch({ artifactName }); }} placeholder="e.g. review_findings" help="Later runs replace the artifact with this name" error={errors.persistence} />
      )}
      {!draft.persist && errors.persistence && <p className="text-meta text-[var(--color-err)]">{errors.persistence}</p>}
    </Group>
  );
}

interface StepFormProps {
  draft: StepDraft;
  errors: FieldErrors;
  steps: readonly Pick<PipelineStep, "id" | "name">[];
  selfId: string | null;
  typeEditable: boolean;
  onChange: (draft: StepDraft) => void;
}

interface HarnessOrProviderProps {
  draft: StepDraft;
  errors: FieldErrors;
  providers: readonly StepProvider[];
  selected: StepProvider;
  onChange: (draft: StepDraft) => void;
}

function HarnessOrProvider({ draft, errors, providers, selected, onChange }: HarnessOrProviderProps) {
  if (isInference(draft.type)) {
    const choose = (id: string) => {
      const next = providers.find((provider) => provider.id === id);
      if (next) onChange(withProvider(draft, next));
    };

    return (
      <ChoiceField
        label="Provider"
        value={selected.id}
        options={providerOptions(providers, selected)}
        onChange={choose}
        help={providerHelp(selected)}
        error={errors.provider ?? errors["agent_config.provider"]}
        testId="step-provider-select"
      />
    );
  }

  if (!usesHarness(draft.type) || !draft.harness) return null;

  const options = harnessesFor(draft.type).map((harness) => ({ value: harness, label: STEP_HARNESS_LABELS[harness] }));
  return <ChoiceField label="Step harness" value={draft.harness} options={options} onChange={(harness) => { onChange({ ...draft, harness: harness as StepHarness }); }} testId="step-harness-select" />;
}

export function StepForm({ draft, errors, steps, selfId, typeEditable, onChange }: StepFormProps) {
  const patch = (next: Partial<StepDraft>) => { onChange({ ...draft, ...next }); };
  const providers = useStepProviders(draft.type);
  const provider = selectedProvider(providers, draftProviderId(draft), draft.harness);
  const isStop = draft.type === "stop";

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-col gap-2">
        <input
          autoFocus={selfId === null}
          aria-label="Step name"
          placeholder="Step name"
          aria-invalid={Boolean(errors.name)}
          data-focus-halo="none"
          value={draft.name}
          onChange={(event) => { patch({ name: event.target.value }); }}
          className={`${BARE_FIELD} font-sans text-lg font-semibold leading-snug`}
        />
        {errors.name && <p role="alert" className="text-meta text-[var(--color-err)]">{errors.name}</p>}
        <textarea
          aria-label="Goal"
          data-focus-halo="none"
          rows={2}
          value={draft.goal}
          placeholder="Add the goal this step works towards…"
          onChange={(event) => { patch({ goal: event.target.value }); }}
          className={`${BARE_FIELD} resize-none text-content leading-relaxed`}
        />
      </div>

      <div className="grid grid-cols-2 gap-3">
        {typeEditable ? (
          <ChoiceField label="Type" value={draft.type} options={TYPE_OPTIONS} onChange={(type) => { onChange(withType(draft, type as StepType)); }} help={TYPE_HELP[draft.type]} testId="step-type-select" />
        ) : (
          <div className="flex flex-col gap-1">
            <span className="text-secondary text-[var(--color-fg-mute)]">Type</span>
            <span className="flex h-8 items-center text-content text-[var(--color-fg)]">{stepTypeLabel(draft.type)}</span>
            <span className="text-meta text-[var(--color-fg-faint)]">Fixed after creation</span>
          </div>
        )}
        <HarnessOrProvider draft={draft} errors={errors} providers={providers} selected={provider} onChange={onChange} />
      </div>

      <TypeFields draft={draft} errors={errors} patch={patch} provider={provider} />

      <div className="flex flex-col gap-1">
        <StepTransitionsPicker
          label="Next steps"
          help={isStop ? "A stop step needs exactly one next step" : "Optional; defaults to the step after it"}
          {...(isStop && { limit: 1 })}
          steps={steps}
          selfId={selfId}
          value={draft.transitions}
          onChange={(transitions) => { patch({ transitions }); }}
        />
        {errors.transitions && <p className="text-meta text-[var(--color-err)]">{errors.transitions}</p>}
      </div>

      <PersistenceFields draft={draft} errors={errors} patch={patch} provider={provider} />
    </div>
  );
}
