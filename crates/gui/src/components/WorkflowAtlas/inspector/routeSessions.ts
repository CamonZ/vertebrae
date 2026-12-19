import type { JsonValue, SessionDirective as TransitionSession } from "../../../bindings";

export type SessionMode = "new" | "resume" | "fork";

export interface SessionDirective {
  mode: SessionMode;
  stepId: string | null;
}

export interface RouteDecision {
  key: string;
  label: string;
  targetStepId: string | null;
  targetWorkflowId: string | null;
  session: SessionDirective | null;
}

export interface SessionEntry {
  key: string;
  fromStepId: string;
  decision: RouteDecision;
  role: "destination" | "source";
}

type JsonObject = { [key: string]: JsonValue | undefined };
const asObj = (v: JsonValue | undefined): JsonObject | null =>
  v !== null && typeof v === "object" && !Array.isArray(v) ? (v as JsonObject) : null;
const asStr = (v: JsonValue | undefined): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

function sessionDirective(v: JsonValue | undefined): SessionDirective | null {
  const s = asObj(v);
  const mode = asStr(s?.mode);
  return mode === "new" || mode === "resume" || mode === "fork" ? { mode, stepId: asStr(s?.step_id) } : null;
}

function decision(v: JsonValue | undefined, key: string, label: string): RouteDecision | null {
  const obj = asObj(v);
  if (!obj) return null;
  const tr = asObj(obj.transition);
  const type = asStr(tr?.type);
  return {
    key, label,
    targetStepId: type === "intra_workflow" ? asStr(tr?.step_id) : null,
    targetWorkflowId: type === "inter_workflow" ? asStr(tr?.workflow_id) : null,
    session: sessionDirective(obj.session),
  };
}

export function routeDecisions(routeConfig: JsonValue | null | undefined): RouteDecision[] {
  const cfg = asObj(routeConfig ?? undefined);
  if (!cfg) return [];
  const rules = Array.isArray(cfg.rules) ? cfg.rules : [];
  const out = rules.map((r, i) => decision(r, `rule-${String(i)}`, asStr(asObj(r)?.id) ?? `#${String(i)}`));
  out.push(decision(cfg.default, "default", "default"));
  return out.filter((e): e is RouteDecision => e !== null);
}

export function sessionSourceStepId(entry: RouteDecision): string | null {
  return entry.session?.stepId ?? entry.targetStepId;
}

function pushEntry(entries: SessionEntry[], stepId: string, fromStepId: string, d: RouteDecision): void {
  if (d.targetStepId === stepId) {
    entries.push({ key: `${fromStepId}:${d.key}:destination`, fromStepId, decision: d, role: "destination" });
  } else if (d.session?.stepId === stepId) {
    entries.push({ key: `${fromStepId}:${d.key}:source`, fromStepId, decision: d, role: "source" });
  }
}

export function sessionEntriesFor(
  stepId: string,
  routes: { routeStepId: string; routeConfig: JsonValue | null | undefined }[],
): SessionEntry[] {
  const entries: SessionEntry[] = [];
  for (const { routeStepId, routeConfig } of routes) {
    for (const d of routeDecisions(routeConfig)) pushEntry(entries, stepId, routeStepId, d);
  }
  return entries;
}

export function transitionSessionEntriesFor(
  stepId: string,
  steps: { stepId: string; transitionSessions: Partial<Record<string, TransitionSession>> }[],
): SessionEntry[] {
  const entries: SessionEntry[] = [];
  for (const { stepId: fromStepId, transitionSessions } of steps) {
    for (const [target, s] of Object.entries(transitionSessions)) {
      if (!s) continue;
      pushEntry(entries, stepId, fromStepId, {
        key: `transition-${target}`, label: "transition", targetStepId: target, targetWorkflowId: null,
        session: { mode: s.mode, stepId: s.step_id ?? null },
      });
    }
  }
  return entries;
}

export function childSessionEntriesFor(
  stepId: string,
  waits: { waitStepId: string; session: TransitionSession | null }[],
): SessionEntry[] {
  return waits.flatMap(({ waitStepId, session }) =>
    session?.step_id === stepId
      ? [{
          key: `${waitStepId}:children:source`, fromStepId: waitStepId, role: "source" as const,
          decision: {
            key: "children", label: "children", targetStepId: null, targetWorkflowId: null,
            session: { mode: session.mode, stepId: session.step_id ?? null },
          },
        }]
      : [],
  );
}

export function routeTransitionLabels(routeConfig: JsonValue | null | undefined): Map<string, string> {
  const byTarget = new Map<string, string[]>();
  for (const e of routeDecisions(routeConfig)) {
    if (!e.targetStepId) continue;
    byTarget.set(e.targetStepId, [...(byTarget.get(e.targetStepId) ?? []), `${e.label} · ${e.session?.mode ?? "new"}`]);
  }
  return new Map([...byTarget].map(([t, ls]) => [t, ls.join(", ")]));
}

export function transitionSessionLabels(
  sessions: Partial<Record<string, TransitionSession>> | null | undefined,
  stepName: (id: string) => string,
): Map<string, string> {
  const labels = new Map<string, string>();
  for (const [target, s] of Object.entries(sessions ?? {})) {
    if (s) labels.set(target, s.step_id && s.step_id !== target ? `${s.mode} · ${stepName(s.step_id)}` : s.mode);
  }
  return labels;
}
