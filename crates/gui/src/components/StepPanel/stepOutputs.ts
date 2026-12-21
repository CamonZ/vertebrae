import type { JsonValue, Step, StructuredInferenceConfig } from "../../bindings";
import { isObject, isString, type JsonObject } from "./jsonObjects";
import { parseQuestions, type Question } from "./structuredQuestions";

export type ValueType = "string" | "number" | "boolean";

export interface OutputField {
  path: string;
  type: ValueType;
  options: string[] | null;
  required: boolean;
}

const VALUE_TYPES: Partial<Record<string, ValueType>> = {
  string: "string",
  number: "number",
  integer: "number",
  boolean: "boolean",
};

function fieldsOf(schema: JsonObject, prefix: string, parentRequired: boolean): OutputField[] {
  if (!isObject(schema.properties)) return [];

  const requiredKeys = Array.isArray(schema.required) ? schema.required : [];

  return Object.entries(schema.properties).flatMap(([key, property]) => {
    if (!isObject(property)) return [];

    const path = `${prefix}${key}`;
    const required = parentRequired && requiredKeys.includes(key);
    if (property.type === "object") return fieldsOf(property, `${path}.`, required);

    const type = isString(property.type) ? VALUE_TYPES[property.type] : undefined;
    const options = Array.isArray(property.enum) && property.enum.every(isString) ? property.enum : null;
    return type ? [{ path, type, options, required }] : [];
  });
}

const numberField = (path: string): OutputField => ({ path, type: "number", options: null, required: true });

function answerFields(question: Question): OutputField[] {
  const { id, type } = question;
  if (type === "noul") return [numberField(`${id}.noul`)];

  const keys = type === "choice" ? question.options.map((option) => option.key) : question.levels.map((_, level) => String(level));
  const answer: OutputField = type === "choice" ? { path: `${id}.choice`, type: "string", options: keys, required: true } : numberField(`${id}.score`);

  return [answer, numberField(`${id}.confidence`), ...keys.map((key) => numberField(`${id}.probabilities.${key}`))];
}

function questionFields(questions: JsonValue | null | undefined): OutputField[] {
  if (!questions) return [];

  const parsed = parseQuestions(JSON.stringify(questions));
  return "list" in parsed ? parsed.list.flatMap(answerFields) : [];
}

const ROUTABLE_PATH = /^[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)*$/;

export const isOutputPath = (path: string): boolean => ROUTABLE_PATH.test(path);

export function outputFields(step: Pick<Step, "step_type" | "config">): OutputField[] {
  const schema = (step.config as { output_schema?: JsonValue } | null | undefined)?.output_schema;

  const fields = step.step_type === "structured_inference"
    ? questionFields((step.config as StructuredInferenceConfig | null)?.questions)
    : isObject(schema) ? fieldsOf(schema, "", true) : [];

  return fields.filter((field) => isOutputPath(field.path));
}

export function sharedOutputFields(steps: readonly Pick<Step, "step_type" | "config">[]): OutputField[] {
  const [first = [], ...others] = steps.map(outputFields);
  const declaredBy = (fields: readonly OutputField[], field: OutputField) => fields.some((other) => other.path === field.path && other.type === field.type);

  return first.filter((field) => others.every((fields) => declaredBy(fields, field)));
}
