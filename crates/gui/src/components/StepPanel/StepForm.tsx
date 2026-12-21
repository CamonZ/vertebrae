import type { ReactNode } from "react";
import type { SessionDirective, StepHarness, StepType } from "../../bindings";
import { Toggle } from "../Toggle";
import { STEP_HARNESS_LABELS } from "../WorkflowAtlas/inspector/stepHarnessOptions";
import { StepTransitionsPicker } from "../WorkflowAtlas/inspector/StepTransitionsPicker";
import { AgentConfigFields } from "./AgentConfigFields";
import { ErrorText } from "./ErrorText";
import { ChoiceField, CodeField, TextField, TokenListField } from "./fields";
import { QuestionBuilder } from "./QuestionBuilder";
import { RouteBuilder } from "./RouteBuilder";
import { connectTargets } from "./routeDraft";
import { SessionField } from "./SessionField";
import { harnessesFor, holdsTransitionSessions, isPersistable, STEP_TYPES, stepTypeLabel, usesHarness, draftProviderId, withProvider, withType, type FieldErrors, type StepDraft } from "./stepDraft";
import { holdsConversation, sourceOptions, stepById, type StepGraph } from "./stepGraph";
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

const NEXT_STEPS_HELP: Partial<Record<StepType, string>> = {
  route: "Where the rules may go; picking a destination above adds it here",
  stop: "A stop step needs exactly one next step",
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
  graph: StepGraph;
}

interface OutputSchemaFieldProps extends Pick<SectionProps, "draft" | "errors" | "patch"> {
  help?: string;
}

function OutputSchemaField({ draft, errors, patch, help = "Optional JSON Schema the output must match" }: OutputSchemaFieldProps) {
  return (
    <CodeField
      label="Output schema"
      lines={8}
      language="json"
      value={draft.outputSchema}
      onChange={(outputSchema) => { patch({ outputSchema }); }}
      help={help}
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
        <OutputSchemaField draft={draft} errors={errors} patch={patch} />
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
      <OutputSchemaField draft={draft} errors={errors} patch={patch} help="JSON Schema the script's result must match" />
      <CodeField label="Context" language="json" value={draft.context} onChange={(context) => { patch({ context }); }} help="Optional JSON object the script reads as inputs; inputs passed at dispatch win" error={errors.context} />
    </Group>
  );
}

function RouteFields({ draft, errors, patch, graph }: SectionProps) {
  return (
    <Group title="Routing">
      <RouteBuilder
        value={draft.route}
        graph={graph}
        errors={errors}
        onChange={(route) => { patch({ route, transitions: connectTargets(draft.transitions, draft.route, route) }); }}
      />
    </Group>
  );
}

function WaitFields({ draft, errors, patch, graph }: SectionProps) {
  const forks = sourceOptions(graph, null, draft.childrenFork).map(({ value, label }) => ({ value, label: `Fork of ${label}` }));

  return (
    <>
      <Group title="Children">
        <ChoiceField
          label="Children's conversation"
          value={draft.childrenFork}
          options={[{ value: "", label: "New conversation" }, ...forks]}
          onChange={(childrenFork) => { patch({ childrenFork }); }}
          help={draft.childrenFork ? "Each child run starts from a copy of that step's conversation" : "Each child run starts without earlier messages"}
          error={errors.session}
          testId="step-children-session"
        />
      </Group>

      <Group title="Output">
        <OutputSchemaField draft={draft} errors={errors} patch={patch} />
      </Group>
    </>
  );
}

function GateFields({ draft, errors, patch }: SectionProps) {
  return (
    <>
      <Group title="What to ask">
        <CodeField label="Question" language="liquid" value={draft.question} onChange={(question) => { patch({ question }); }} help="What the person must answer and why; {{ task.title }} and friends are filled in at run time" error={errors.question} />
        <TextField label="Role" multiline value={draft.role} onChange={(role) => { patch({ role }); }} help="Optional; how the agent that helps answer should behave" error={errors.role} />
      </Group>

      <Group title="Answer">
        <TextField label="Answer artifact" mono value={draft.artifact} onChange={(artifact) => { patch({ artifact }); }} placeholder="e.g. release_decision" help="Optional; attaching an artifact with this name to the waiting run answers the step" error={errors.artifact} />
        <OutputSchemaField draft={draft} errors={errors} patch={patch} help="Optional JSON Schema the answer must match; each property's description is the question for that field" />
      </Group>
    </>
  );
}

const TYPE_FIELDS: Partial<Record<StepType, (props: SectionProps) => ReactNode>> = {
  llm_inference: LlmFields,
  structured_inference: StructuredFields,
  execute: ExecuteFields,
  route: RouteFields,
  wait_children: WaitFields,
  human_input: GateFields,
};

function TypeFields(props: SectionProps) {
  const Fields = TYPE_FIELDS[props.draft.type];
  return Fields ? <Fields {...props} /> : null;
}

function PersistenceFields({ draft, errors, patch }: Pick<SectionProps, "draft" | "errors" | "patch">) {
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
      {!draft.persist && errors.persistence && <ErrorText>{errors.persistence}</ErrorText>}
    </Group>
  );
}

interface StepFormProps {
  draft: StepDraft;
  errors: FieldErrors;
  graph: StepGraph;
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

function NextSteps({ draft, errors, patch, graph }: Omit<SectionProps, "provider">) {
  const isStop = draft.type === "stop";
  const destinations = holdsTransitionSessions(draft.type) ? draft.transitions.filter((id) => holdsConversation(graph, id)) : [];

  const setSession = (target: string, session: SessionDirective | null) => {
    const others = Object.fromEntries(Object.entries(draft.sessions).filter(([id]) => id !== target));
    patch({ sessions: session ? { ...others, [target]: session } : others });
  };

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-col gap-1">
        <StepTransitionsPicker
          label="Next steps"
          help={NEXT_STEPS_HELP[draft.type] ?? "Optional; defaults to the step after it"}
          {...(isStop && { limit: 1 })}
          steps={graph.steps}
          selfId={graph.selfId}
          value={draft.transitions}
          onChange={(transitions) => { patch({ transitions }); }}
        />
        {errors.transitions && <ErrorText>{errors.transitions}</ErrorText>}
      </div>

      {destinations.map((id) => (
        <SessionField
          key={id}
          label={`Conversation in ${stepById(graph, id)?.name ?? id}`}
          destinationId={id}
          session={draft.sessions[id] ?? null}
          graph={graph}
          error={errors[`transition_sessions.${id}`]}
          onChange={(session) => { setSession(id, session); }}
        />
      ))}
    </div>
  );
}

export function StepForm({ draft, errors, graph, typeEditable, onChange }: StepFormProps) {
  const patch = (next: Partial<StepDraft>) => { onChange({ ...draft, ...next }); };
  const providers = useStepProviders(draft.type);
  const provider = selectedProvider(providers, draftProviderId(draft), draft.harness);

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-col gap-2">
        <input
          autoFocus={graph.selfId === null}
          aria-label="Step name"
          placeholder="Step name"
          aria-invalid={Boolean(errors.name)}
          data-focus-halo="none"
          value={draft.name}
          onChange={(event) => { patch({ name: event.target.value }); }}
          className={`${BARE_FIELD} font-sans text-lg font-semibold leading-snug`}
        />
        {errors.name && <ErrorText role="alert">{errors.name}</ErrorText>}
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

      <TypeFields draft={draft} errors={errors} patch={patch} provider={provider} graph={graph} />

      <NextSteps draft={draft} errors={errors} patch={patch} graph={graph} />

      <PersistenceFields draft={draft} errors={errors} patch={patch} />
    </div>
  );
}
