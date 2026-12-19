import type { GateDraft, GateField, JsonValue } from "../bindings";
import type { ChatMessage } from "../stores/chatStore";
import { safeMs } from "./timeUtils";
import { isHiddenTurn } from "./gateChat";

export interface GateSteeringThresholds {
  soft: number;
  form: number;
  escape: number;
}

export const DEFAULT_GATE_STEERING_THRESHOLDS: GateSteeringThresholds = {
  soft: 3,
  form: 6,
  escape: 9,
};

export type GateSteeringTier = "none" | "soft" | "form" | "escape";
export type GateDraftValues = Record<string, JsonValue>;

export function draftValues(draft: GateDraft | null | undefined): GateDraftValues {
  const values = draft?.values;
  return values && typeof values === "object" && !Array.isArray(values) ? (values as GateDraftValues) : {};
}

export function stallBaselineMs(...instants: (string | number | null | undefined)[]): number | null {
  let baseline: number | null = null;
  for (const instant of instants) {
    const ms = typeof instant === "number" ? instant : instant ? safeMs(instant) : null;
    if (ms !== null && (baseline === null || ms > baseline)) baseline = ms;
  }
  return baseline;
}

export function stalledUserTurns(
  messages: readonly ChatMessage[],
  sinceMs: number | null,
  turnInProgress: boolean
): number {
  const stalled = messages.filter((m) => {
    if (m.kind !== "user" || isHiddenTurn(m.text)) return false;
    if (sinceMs === null) return true;
    const ms = safeMs(m.timestamp);
    return ms !== null && ms > sinceMs;
  }).length;
  return Math.max(0, stalled - (turnInProgress && stalled > 0 ? 1 : 0));
}

export function steeringTier(stalledTurns: number, thresholds: GateSteeringThresholds): GateSteeringTier {
  if (stalledTurns >= thresholds.escape) return "escape";
  if (stalledTurns >= thresholds.form) return "form";
  return stalledTurns >= thresholds.soft ? "soft" : "none";
}

export function remainingFields(fields: readonly GateField[], draft: GateDraft | null | undefined): GateField[] {
  if (!draft || draft.complete) return [];
  const invalid = new Set(draft.invalid.map((v) => fieldOfPath(v.path)));
  const missing = new Set(draft.missing);
  return fields.filter((f) => missing.has(f.name) || invalid.has(f.name));
}

export const fieldOfPath = (path: string): string => path.replace(/^\//, "").split("/")[0] ?? "";

const describeField = (field: GateField): string =>
  field.question ? `${field.name} (${field.question})` : field.name;

export const steeringHintText = (fields: readonly GateField[]): string =>
  `[Vertebrae steering] Still needed: ${fields.map(describeField).join("; ")}. Acknowledge what the user said, then steer back to these.`;

export function formAnsweredText(fields: readonly GateField[], values: GateDraftValues): string {
  const answered = fields
    .filter((f) => f.name in values)
    .map((f) => `${f.name}: ${JSON.stringify(values[f.name])}`);
  return `[Vertebrae form] The user answered: ${answered.join("; ")}.`;
}

export type GateFieldControl = "choice" | "multi" | "boolean" | "number" | "integer" | "text" | "unsupported";

export function fieldControl(field: GateField): GateFieldControl {
  if (field.multiple) return "multi";
  if (field.choices && field.choices.length > 0) return "choice";
  if (field.value_type === "boolean") return "boolean";
  if (field.value_type === "number") return "number";
  if (field.value_type === "integer") return "integer";
  return field.value_type === "string" || field.value_type === null ? "text" : "unsupported";
}

export type GateFormInput = string | string[] | boolean | null;

export function initialFormInput(field: GateField, value: JsonValue | undefined): GateFormInput {
  const control = fieldControl(field);
  if (control === "multi") return Array.isArray(value) ? value.filter((i): i is string => typeof i === "string") : [];
  if (control === "boolean") return typeof value === "boolean" ? value : null;
  if (control === "number" || control === "integer") return typeof value === "number" ? String(value) : "";
  return typeof value === "string" ? value : "";
}

export type GateFormParse =
  | { kind: "answered"; value: JsonValue }
  | { kind: "unanswered" }
  | { kind: "error"; message: string };

function parseNumericInput(input: GateFormInput, integerOnly: boolean): GateFormParse {
  const text = typeof input === "string" ? input.trim() : "";
  if (!text) return { kind: "unanswered" };
  const num = Number(text);
  if (!Number.isFinite(num)) return { kind: "error", message: "Enter a number." };
  if (integerOnly && !Number.isInteger(num)) return { kind: "error", message: "Enter a whole number." };
  return { kind: "answered", value: num };
}

export function parseFormInput(field: GateField, input: GateFormInput): GateFormParse {
  const control = fieldControl(field);
  if (control === "multi") {
    return Array.isArray(input) && input.length > 0 ? { kind: "answered", value: input } : { kind: "unanswered" };
  }
  if (control === "boolean") {
    return typeof input === "boolean" ? { kind: "answered", value: input } : { kind: "unanswered" };
  }
  if (control === "number" || control === "integer") {
    return parseNumericInput(input, control === "integer");
  }
  const text = typeof input === "string" ? input : "";
  return text.trim() ? { kind: "answered", value: text } : { kind: "unanswered" };
}

export function formatDraftValue(value: JsonValue): string {
  if (typeof value === "boolean") return value ? "Yes" : "No";
  if (typeof value === "string") return value;
  if (Array.isArray(value)) return value.map(formatDraftValue).join(", ");
  return JSON.stringify(value);
}
