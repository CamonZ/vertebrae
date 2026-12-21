import { useState } from "react";
import { Button } from "../atoms/Button";
import { Select } from "../atoms/Select";
import { BuilderSection, RowActions } from "./BuilderSection";
import { ConditionRow } from "./ConditionRow";
import { ErrorText } from "./ErrorText";
import { ChoiceField, CodeField, TextField } from "./fields";
import { removeAt, replaceAt } from "./listItems";
import { switchRouteMode } from "./routeConfig";
import {
  conditionPath,
  conditionSubjects,
  firstCondition,
  newDecision,
  newRule,
  rulePath,
  withConditions,
  withTarget,
  type Decision,
  type DecisionPath,
  type RouteDraft,
  type RouteErrors,
  type RouteRule,
  type RouteTarget,
} from "./routeDraft";
import { SessionField } from "./SessionField";
import { holdsConversation, stepById, type StepGraph } from "./stepGraph";

const MATCH_OPTIONS = [
  { value: "all", label: "all conditions match" },
  { value: "any", label: "any condition matches" },
];

const CARD = "flex flex-col gap-3 rounded-[var(--radius-md)] border border-[var(--color-line)] p-3";

const targetValue = ({ kind, id }: RouteTarget): string => `${kind}:${id}`;

function targetFrom(value: string): RouteTarget {
  const [kind, id] = value.split(/:(.*)/s) as [RouteTarget["kind"], string];
  return { kind, id };
}

function targetOptions(graph: StepGraph, current: RouteTarget | null) {
  const targets: { target: RouteTarget; label: string }[] = [
    ...graph.steps.filter((step) => step.id !== graph.selfId).map((step) => ({ target: { kind: "step" as const, id: step.id }, label: step.name })),
    ...graph.workflows.map((workflow) => ({ target: { kind: "workflow" as const, id: workflow.id }, label: `Workflow: ${workflow.name}` })),
  ];
  const options = targets.map(({ target, label }) => ({ value: targetValue(target), label }));

  if (!current) return [{ value: "", label: "Pick a destination", disabled: true }, ...options];
  if (options.some((option) => option.value === targetValue(current))) return options;

  return [...options, { value: targetValue(current), label: stepById(graph, current.id)?.name ?? current.id }];
}

interface DecisionFieldsProps<D extends Decision> {
  decision: D;
  path: DecisionPath;
  graph: StepGraph;
  errors: RouteErrors;
  onChange: (decision: D) => void;
}

function DecisionFields<D extends Decision>({ decision, path, graph, errors, onChange }: DecisionFieldsProps<D>) {
  const [addingHandoff, setAddingHandoff] = useState(false);
  const { target, handoff } = decision;
  const entersConversation = target !== null && (target.kind === "workflow" || holdsConversation(graph, target.id));

  return (
    <>
      <ChoiceField
        label="Go to"
        value={target ? targetValue(target) : ""}
        options={targetOptions(graph, target)}
        onChange={(value) => { if (value !== "") onChange(withTarget(decision, targetFrom(value), graph)); }}
        error={errors[`${path}.target`]}
      />

      {entersConversation && (
        <SessionField
          destinationId={target.kind === "step" ? target.id : null}
          session={decision.session}
          graph={graph}
          error={errors[`${path}.session`]}
          onChange={(session) => { onChange({ ...decision, session }); }}
        />
      )}

      {addingHandoff || handoff !== "" ? (
        <CodeField
          label="Handoff"
          language="json"
          lines={4}
          value={handoff}
          onChange={(next) => { onChange({ ...decision, handoff: next }); }}
          help="Optional JSON object passed on; values can use {{ dotted.path }} templates"
          error={errors[`${path}.handoff`]}
        />
      ) : (
        <Button className="self-start" size="sm" variant="ghost" onClick={() => { setAddingHandoff(true); }}>Add handoff</Button>
      )}
    </>
  );
}

interface RuleCardProps {
  rule: RouteRule;
  index: number;
  graph: StepGraph;
  errors: RouteErrors;
  onChange: (rule: RouteRule) => void;
  onRemove: () => void;
}

function RuleConditions({ rule, index, graph, errors, onChange }: Omit<RuleCardProps, "onRemove">) {
  const { conditions } = rule;
  const subjects = conditionSubjects(graph);
  const error = errors[rulePath(index)];
  const setConditions = (next: RouteRule["conditions"]) => { onChange(withConditions(rule, next)); };

  const addCondition = () => { setConditions([...conditions, firstCondition(graph)]); };

  return (
    <fieldset className="flex flex-col gap-3">
      <legend className="mb-1 text-secondary text-[var(--color-fg-mute)]">When</legend>

      {conditions.length > 1 && (
        <Select
          aria-label="Conditions to match"
          value={rule.match ?? "all"}
          options={MATCH_OPTIONS}
          onChange={(event) => { onChange({ ...rule, match: event.target.value as "all" | "any" }); }}
        />
      )}

      {conditions.map((condition, at) => (
        <ConditionRow
          key={at}
          condition={condition}
          subjects={subjects}
          index={at}
          count={conditions.length}
          error={errors[conditionPath(index, at)]}
          onChange={(next) => { setConditions(replaceAt(conditions, at, next)); }}
          onRemove={() => { setConditions(removeAt(conditions, at)); }}
        />
      ))}

      {error && <ErrorText>{error}</ErrorText>}
      <Button className="self-start" size="sm" variant="ghost" onClick={addCondition}>Add condition</Button>
    </fieldset>
  );
}

function RuleCard({ rule, index, graph, errors, onChange, onRemove }: RuleCardProps) {
  const name = rule.id || `rule ${String(index + 1)}`;

  return (
    <li className={CARD} data-testid="route-rule">
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <TextField label="Rule name" mono value={rule.id} onChange={(id) => { onChange({ ...rule, id }); }} error={errors[`${rulePath(index)}.id`]} />
        </div>
        <RowActions label={name} index={index} count={1} onRemove={onRemove} />
      </div>

      <RuleConditions rule={rule} index={index} graph={graph} errors={errors} onChange={onChange} />
      <DecisionFields decision={rule} path={rulePath(index)} graph={graph} errors={errors} onChange={onChange} />
    </li>
  );
}

interface RouteBuilderProps {
  value: RouteDraft;
  graph: StepGraph;
  errors: RouteErrors;
  onChange: (value: RouteDraft) => void;
}

function FallbackCard({ value, graph, errors, onChange }: RouteBuilderProps) {
  const { fallback } = value;
  if (!fallback) return null;

  return (
    <section className={CARD} aria-label="Fallback" data-testid="route-fallback">
      <div className="flex items-center justify-between gap-2">
        <span className="text-secondary font-medium text-[var(--color-fg-soft)]">When no rule matches</span>
        <RowActions label="fallback" index={0} count={1} onRemove={() => { onChange({ ...value, fallback: null }); }} />
      </div>
      <DecisionFields decision={fallback} path="route.default" graph={graph} errors={errors} onChange={(next) => { onChange({ ...value, fallback: next }); }} />
    </section>
  );
}

function RuleList({ value, graph, errors, onChange }: RouteBuilderProps) {
  const { rules, fallback } = value;
  const setRules = (next: RouteRule[]) => { onChange({ ...value, rules: next }); };

  return (
    <>
      <p className="text-meta text-[var(--color-fg-faint)]">
        {rules.length === 0 ? "No rules yet. The step saves as a draft and can't run until it has one." : "Exactly one rule must match, so their conditions can't overlap."}
      </p>

      <ol className="flex flex-col gap-2" aria-label="Rules">
        {rules.map((rule, index) => (
          <RuleCard
            key={index}
            rule={rule}
            index={index}
            graph={graph}
            errors={errors}
            onChange={(next) => { setRules(replaceAt(rules, index, next)); }}
            onRemove={() => { setRules(removeAt(rules, index)); }}
          />
        ))}
      </ol>

      <FallbackCard value={value} graph={graph} errors={errors} onChange={onChange} />

      {errors.route_config && <ErrorText>{errors.route_config}</ErrorText>}
      {!fallback && errors["route.default"] && <ErrorText>{errors["route.default"]}</ErrorText>}

      <div className="flex gap-2">
        <Button size="sm" variant="secondary" onClick={() => { setRules([...rules, newRule(rules, graph)]); }}>Add rule</Button>
        {!fallback && rules.length > 0 && <Button size="sm" variant="ghost" onClick={() => { onChange({ ...value, fallback: newDecision() }); }}>Add fallback</Button>}
      </div>
    </>
  );
}

export function RouteBuilder(props: RouteBuilderProps) {
  const { value, errors, onChange } = props;

  return (
    <BuilderSection label="Rules" value={value} switchMode={switchRouteMode} onChange={onChange} testId="route-builder">
      {value.mode === "raw" ? (
        <CodeField label="Route config" lines={12} language="json" value={value.raw} onChange={(raw) => { onChange({ ...value, raw }); }} help="Leave empty to save an unconfigured route" error={errors.route_config} />
      ) : (
        <RuleList {...props} />
      )}
    </BuilderSection>
  );
}
