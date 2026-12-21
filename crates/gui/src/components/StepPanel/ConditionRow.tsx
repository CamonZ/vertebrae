import { useId } from "react";
import { Chip } from "../atoms/Chip";
import { Input } from "../atoms/Input";
import { Select } from "../atoms/Select";
import { RowActions } from "./BuilderSection";
import { ErrorText } from "./ErrorText";
import { TokenList } from "./fields";
import {
  newCondition,
  OPERATOR_LABELS,
  operatorsFor,
  OUTPUT_PREFIX,
  takesList,
  withOperator,
  type Condition,
  type Operator,
  type Subject,
} from "./routeDraft";
import type { ValueType } from "./stepOutputs";

const OTHER_OUTPUT = "other";

const VALUE_TYPE_OPTIONS: { value: ValueType; label: string }[] = [
  { value: "string", label: "Text" },
  { value: "number", label: "Number" },
  { value: "boolean", label: "Yes / no" },
];

const BOOLEAN_OPTIONS = [
  { value: "true", label: "Yes" },
  { value: "false", label: "No" },
];

interface ConditionPartProps {
  name: string;
  condition: Condition;
  invalid: boolean;
  describedBy: string | undefined;
  onChange: (condition: Condition) => void;
}

function OptionChips({ options, condition, name, onChange }: ConditionPartProps & { options: string[] }) {
  const { values } = condition;
  const toggle = (option: string) => {
    onChange({ ...condition, values: values.includes(option) ? values.filter((value) => value !== option) : [...values, option] });
  };

  return (
    <div className="flex min-h-8 flex-wrap items-center gap-1" role="group" aria-label={`${name} values`}>
      {[...new Set([...options, ...values])].map((option) => (
        <Chip key={option} variant="filter" active={values.includes(option)} onClick={() => { toggle(option); }}>{option}</Chip>
      ))}
    </div>
  );
}

type ValueProps = ConditionPartProps & { options: string[] | null };

function ListValue({ options, ...props }: ValueProps) {
  const { name, condition, invalid, describedBy, onChange } = props;
  if (options) return <OptionChips {...props} options={options} />;

  return (
    <TokenList
      label={`${name} values`}
      invalid={invalid}
      describedBy={describedBy}
      value={condition.values}
      onChange={(values) => { onChange({ ...condition, values }); }}
      placeholder="Add, then press Enter"
    />
  );
}

function PickedValue({ choices, name, condition, invalid, describedBy, onChange }: ConditionPartProps & { choices: { value: string; label: string }[] }) {
  const value = condition.values[0] ?? "";
  const listed = value === "" || choices.some((choice) => choice.value === value);

  return (
    <Select
      aria-label={`${name} value`}
      {...(describedBy !== undefined && { "aria-describedby": describedBy })}
      invalid={invalid}
      placeholder="Pick a value"
      value={value}
      options={listed ? choices : [...choices, { value, label: value }]}
      onChange={(event) => { onChange({ ...condition, values: [event.target.value] }); }}
    />
  );
}

function ValueControl(props: ValueProps) {
  const { name, condition, invalid, describedBy, options, onChange } = props;
  if (takesList(condition.op)) return <ListValue {...props} />;

  const choices = condition.type === "boolean" ? BOOLEAN_OPTIONS : options?.map((option) => ({ value: option, label: option }));
  if (choices) return <PickedValue {...props} choices={choices} />;

  const numeric = condition.type === "number";

  return (
    <Input
      aria-label={`${name} value`}
      aria-describedby={describedBy}
      invalid={invalid}
      inputMode={numeric ? "decimal" : undefined}
      placeholder={numeric ? "0" : "Value"}
      value={condition.values[0] ?? ""}
      onChange={(event) => { onChange({ ...condition, values: [event.target.value] }); }}
    />
  );
}

function CustomOutput({ name, condition, invalid, onChange }: ConditionPartProps) {
  return (
    <div className="grid grid-cols-[minmax(0,1fr)_8rem] gap-1.5">
      <Input
        aria-label={`${name} output field`}
        mono
        invalid={invalid}
        placeholder="review.risk"
        value={condition.ref.slice(OUTPUT_PREFIX.length)}
        onChange={(event) => { onChange({ ...condition, ref: `${OUTPUT_PREFIX}${event.target.value}` }); }}
      />
      <Select
        aria-label={`${name} value type`}
        value={condition.type}
        options={VALUE_TYPE_OPTIONS}
        onChange={(event) => { onChange(newCondition({ ref: condition.ref, type: event.target.value as ValueType }, true)); }}
      />
    </div>
  );
}

interface ConditionRowProps {
  condition: Condition;
  subjects: readonly Subject[];
  index: number;
  count: number;
  error: string | undefined;
  onChange: (condition: Condition) => void;
  onRemove: () => void;
}

export function ConditionRow({ condition, subjects, index, count, error, onChange, onRemove }: ConditionRowProps) {
  const errorId = useId();
  const name = `Condition ${String(index + 1)}`;
  const subject = condition.custom ? undefined : subjects.find((candidate) => candidate.ref === condition.ref);
  const part: ConditionPartProps = { name, condition, invalid: Boolean(error), describedBy: error ? errorId : undefined, onChange };

  const subjectOptions = [
    ...subjects.map(({ ref, label }) => ({ value: ref, label })),
    { value: OTHER_OUTPUT, label: "Other output field" },
  ];

  const chooseSubject = (ref: string) => {
    const next = subjects.find((candidate) => candidate.ref === ref);
    onChange(next ? newCondition(next) : newCondition({ ref: OUTPUT_PREFIX, type: "string" }, true));
  };

  return (
    <div className="flex flex-col gap-1.5" role="group" aria-label={name}>
      <div className="flex items-center gap-1.5">
        <div className="min-w-0 flex-1">
          <Select aria-label={`${name} field`} value={subject?.ref ?? OTHER_OUTPUT} options={subjectOptions} onChange={(event) => { chooseSubject(event.target.value); }} />
        </div>
        <RowActions label={name.toLowerCase()} index={index} count={count} minimum={1} onRemove={onRemove} />
      </div>

      {!subject && <CustomOutput {...part} />}

      <div className="grid grid-cols-[minmax(0,2fr)_minmax(0,3fr)] items-start gap-1.5">
        <Select
          aria-label={`${name} comparison`}
          value={condition.op}
          options={operatorsFor(condition).map((op) => ({ value: op, label: OPERATOR_LABELS[op] }))}
          onChange={(event) => { onChange(withOperator(condition, event.target.value as Operator)); }}
        />
        <ValueControl {...part} options={subject?.options ?? null} />
      </div>

      {error && <ErrorText id={errorId}>{error}</ErrorText>}
    </div>
  );
}
