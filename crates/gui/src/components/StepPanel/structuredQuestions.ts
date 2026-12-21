import type { JsonValue } from "../../bindings";

export const QUESTION_TYPES = ["noul", "choice", "score"] as const;

export type QuestionType = (typeof QUESTION_TYPES)[number];

export const QUESTION_TYPE_LABELS: Record<QuestionType, string> = {
  noul: "Yes / no",
  choice: "Choice",
  score: "Score",
};

export const SCORE_LEVELS = { min: 2, max: 10 } as const;

export interface ChoiceOption {
  key: string;
  description: string;
}

export interface Question {
  id: string;
  type: QuestionType;
  instructions: string;
  yes: string;
  no: string;
  options: ChoiceOption[];
  levels: string[];
}

export interface QuestionsDraft {
  mode: "builder" | "raw";
  list: Question[];
  raw: string;
}

export const newQuestion = (id: string): Question => ({
  id,
  type: "noul",
  instructions: "",
  yes: "",
  no: "",
  options: [{ key: "", description: "" }],
  levels: ["", ""],
});

export const EMPTY_QUESTIONS: QuestionsDraft = { mode: "builder", list: [], raw: "" };

type JsonObject = Record<string, JsonValue>;

const isObject = (value: JsonValue | undefined): value is JsonObject =>
  value !== null && value !== undefined && typeof value === "object" && !Array.isArray(value);

const isString = (value: JsonValue | undefined): value is string => typeof value === "string";

function criteriaOf(question: Question): JsonValue | undefined {
  if (question.type === "choice") {
    return Object.fromEntries(question.options.map((option) => [option.key, option.description === "" ? null : option.description]));
  }

  if (question.type === "score") return question.levels;

  const entries: [string, string][] = [["true", question.yes], ["false", question.no]];
  const noul: JsonObject = Object.fromEntries(entries.filter(([, text]) => text !== ""));
  return Object.keys(noul).length > 0 ? noul : undefined;
}

export function questionsJson(list: readonly Question[]): JsonObject {
  return Object.fromEntries(
    list.map((question) => {
      const criteria = criteriaOf(question);
      const body: JsonObject = { type: question.type, instructions: question.instructions };
      return [question.id, criteria === undefined ? body : { ...body, criteria }];
    }),
  );
}

export const questionsText = (list: readonly Question[]): string => JSON.stringify(questionsJson(list), null, 2);

const isText = (value: JsonValue | undefined): value is string => isString(value) && value !== "";

type CriteriaReader = (base: Question, criteria: JsonValue | undefined) => Question | null;

const CRITERIA_READERS: Record<QuestionType, CriteriaReader> = {
  noul: (base, criteria) => {
    if (criteria === undefined) return base;
    if (!isObject(criteria) || Object.keys(criteria).some((key) => key !== "true" && key !== "false")) return null;

    const yes = criteria.true as JsonValue | undefined;
    const no = criteria.false as JsonValue | undefined;
    if (![yes, no].every((text) => text === undefined || isText(text))) return null;
    return { ...base, yes: isString(yes) ? yes : "", no: isString(no) ? no : "" };
  },
  choice: (base, criteria) => {
    if (!isObject(criteria)) return null;

    const entries = Object.entries(criteria);
    if (!entries.every(([, text]) => text === null || isText(text))) return null;
    return { ...base, options: entries.map(([key, text]) => ({ key, description: isString(text) ? text : "" })) };
  },
  score: (base, criteria) => (Array.isArray(criteria) && criteria.every(isString) ? { ...base, levels: criteria } : null),
};

const isQuestionType = (value: JsonValue | undefined): value is QuestionType =>
  isString(value) && (QUESTION_TYPES as readonly string[]).includes(value);

function questionFrom(id: string, value: JsonValue | undefined): Question | null {
  if (!isObject(value) || !isString(value.instructions) || !isQuestionType(value.type)) return null;
  if (Object.keys(value).some((key) => !["type", "instructions", "criteria"].includes(key))) return null;

  const base = { ...newQuestion(id), type: value.type, instructions: value.instructions };
  return CRITERIA_READERS[value.type](base, value.criteria);
}

export function parseQuestions(raw: string): { list: Question[] } | { error: string } {
  let parsed: JsonValue;
  try {
    parsed = JSON.parse(raw) as JsonValue;
  } catch {
    return { error: "Questions must be valid JSON" };
  }

  if (!isObject(parsed)) return { error: "Questions must be a JSON object keyed by question id" };

  const list = Object.entries(parsed).map(([id, value]) => questionFrom(id, value));
  if (list.some((question) => question === null)) {
    return { error: "These questions use structured instructions or criteria; keep editing them as JSON" };
  }

  return { list: list as Question[] };
}

const unique = (values: readonly string[]): boolean => new Set(values).size === values.length;

function criteriaError(question: Question): string | null {
  if (question.type === "choice") {
    const keys = question.options.map((option) => option.key.trim());
    if (keys.length === 0 || keys.includes("")) return `“${question.id}” needs named options`;
    return unique(keys) ? null : `“${question.id}” has duplicate options`;
  }

  if (question.type === "score") {
    const { levels } = question;
    if (levels.length < SCORE_LEVELS.min || levels.length > SCORE_LEVELS.max) return `“${question.id}” needs 2 to 10 levels`;
    return levels.some((level) => level.trim() === "") ? `“${question.id}” has an empty level` : null;
  }

  return null;
}

export function questionErrors(list: readonly Question[]): string | null {
  if (list.length === 0) return "Add at least one question";

  const ids = list.map((question) => question.id.trim());
  if (ids.includes("")) return "Every question needs an id";
  if (!unique(ids)) return "Question ids must be unique";
  if (list.some((question) => question.instructions.trim() === "")) return "Every question needs instructions";

  return list.map(criteriaError).find((error) => error !== null) ?? null;
}

export function questionsValue(draft: QuestionsDraft): { value: JsonObject } | { error: string } {
  if (draft.mode === "builder") {
    const error = questionErrors(draft.list);
    return error ? { error } : { value: questionsJson(draft.list) };
  }

  if (draft.raw.trim() === "") return { error: "Add at least one question" };

  try {
    const parsed = JSON.parse(draft.raw) as JsonValue;
    return isObject(parsed) ? { value: parsed } : { error: "Questions must be a JSON object keyed by question id" };
  } catch {
    return { error: "Questions must be valid JSON" };
  }
}

export function questionsDraft(value: JsonValue | null | undefined): QuestionsDraft {
  if (value === null || value === undefined) return EMPTY_QUESTIONS;

  const raw = JSON.stringify(value, null, 2);
  const parsed = parseQuestions(raw);
  return "list" in parsed ? { mode: "builder", list: parsed.list, raw } : { mode: "raw", list: [], raw };
}

export function switchQuestionsMode(draft: QuestionsDraft): QuestionsDraft | { error: string } {
  if (draft.mode === "builder") return { ...draft, mode: "raw", raw: draft.list.length > 0 ? questionsText(draft.list) : "" };
  if (draft.raw.trim() === "") return { ...draft, mode: "builder", list: [] };

  const parsed = parseQuestions(draft.raw);
  return "list" in parsed ? { ...draft, mode: "builder", list: parsed.list } : parsed;
}

export function nextQuestionId(list: readonly Question[]): string {
  const ids = new Set(list.map((question) => question.id));
  let index = list.length + 1;
  while (ids.has(`question_${String(index)}`)) index += 1;
  return `question_${String(index)}`;
}
