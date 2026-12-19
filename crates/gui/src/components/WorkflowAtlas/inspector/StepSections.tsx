import type {
  ExecuteConfig,
  LlmInferenceConfig,
  RouteConfig,
  Step,
  StructuredInferenceConfig,
} from "../../../bindings";
import { PanelCode } from "../../shared/PanelCode";
import { LiquidHighlight } from "../../StepDetail/LiquidHighlight";
import { SchemaTree } from "../../StepDetail/SchemaTree";
import type { AtlasStep, AtlasWorkflow } from "../layout/types";
import { RhaiScript } from "./RhaiScript";
import { routeDecisions, type RouteDecision, type SessionEntry } from "./routeSessions";
import type { AtlasSelection } from "./selection";

export function SessionTag({
  entry, testId, stepName,
}: {
  entry: RouteDecision;
  testId: string;
  stepName: (id: string) => string;
}) {
  if (!entry.session) {
    return <span data-testid={testId} className="wfd-placeholder">{entry.targetStepId ? "new (implicit)" : "—"}</span>;
  }
  return (
    <span data-testid={testId} className={"wfd-tag wfd-session " + entry.session.mode}>
      {entry.session.mode}
      {entry.session.stepId && entry.session.stepId !== entry.targetStepId ? <> · {stepName(entry.session.stepId)}</> : null}
    </span>
  );
}

export function ChipListSection({ title, items, empty }: { title: string; items: string[]; empty: string }) {
  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">{title} <span className="n">{items.length}</span></div>
      {items.length ? (
        <div className="wfd-chiprow">
          {items.map((item) => <span key={item} className="wfd-chip">{item}</span>)}
        </div>
      ) : (
        <div className="wfd-placeholder">{empty}</div>
      )}
    </section>
  );
}

function emptyPromptText(kind: AtlasStep["kind"], isLoading: boolean): string {
  if (isLoading) return "Loading…";
  if (kind === "finish") return "No prompt — completes task immediately";
  if (kind === "stop") return "No prompt — run boundary is not dispatched";
  return "No prompt";
}

function StructuredStateSection({ state, isLoading }: { state: unknown; isLoading: boolean }) {
  return (
    <section className="wfd-sec" data-testid="structured-state-section">
      <div className="wfd-lbl">State</div>
      {state === null ? (
        <div className="wfd-placeholder">{isLoading ? "Loading…" : "No state"}</div>
      ) : (
        <div>
          {typeof state === "string" ? <LiquidHighlight source={state} /> : <PanelCode source={JSON.stringify(state, null, 2)} language="json" label="State" />}
        </div>
      )}
    </section>
  );
}

function ExecuteScriptSection({ script, isLoading }: { script: string | null | undefined; isLoading: boolean }) {
  return (
    <section className="wfd-sec" data-testid="execute-script-section">
      <div className="wfd-lbl">Rhai script</div>
      {script ? <div data-testid="execute-script-value"><RhaiScript source={script} /></div> : <div className="wfd-placeholder">{isLoading ? "Loading…" : "No script configured"}</div>}
    </section>
  );
}

function PromptSection({ cfg, step, isLoading }: { cfg: Step | null | undefined; step: AtlasStep; isLoading: boolean }) {
  const prompt = cfg?.step_type === "llm_inference" ? (cfg.config as LlmInferenceConfig | null)?.prompt : null;
  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">Prompt</div>
      {prompt ? <LiquidHighlight source={prompt} /> : <div className="wfd-placeholder">{emptyPromptText(step.kind, isLoading)}</div>}
    </section>
  );
}

export function StepBodyPrompt({ cfg, step, isLoading }: { cfg: Step | null | undefined; step: AtlasStep; isLoading: boolean }) {
  if (cfg?.step_type === "structured_inference") {
    return <StructuredStateSection state={(cfg.config as StructuredInferenceConfig | null)?.state ?? null} isLoading={isLoading} />;
  }
  if (cfg?.step_type === "execute") {
    return <ExecuteScriptSection script={(cfg.config as ExecuteConfig | null)?.script} isLoading={isLoading} />;
  }
  return <PromptSection cfg={cfg} step={step} isLoading={isLoading} />;
}

export function ChildrenSessionSection({
  cfg, isLoading, stepName, selectStep,
}: {
  cfg: Step | null | undefined;
  isLoading: boolean;
  stepName: (id: string) => string;
  selectStep: (id: string) => void;
}) {
  if (cfg?.step_type !== "wait_children") return null;
  const session = (cfg.config as { session?: { mode: string; step_id?: string | null } | null } | null)?.session ?? null;
  return (
    <section className="wfd-sec" data-testid="children-session-section">
      <div className="wfd-lbl">Children session</div>
      {session ? (
        <div className="wfd-rows">
          <div className="wfd-row">
            <span data-testid="children-session" className={"wfd-tag wfd-session " + session.mode}>{session.mode}</span>
            {session.step_id && (
              <button className="wfd-trans loop" onClick={() => { selectStep(session.step_id ?? ""); }} type="button">
                {stepName(session.step_id)}
              </button>
            )}
          </div>
        </div>
      ) : (
        <div className="wfd-placeholder">{isLoading ? "Loading…" : "Children start new conversations"}</div>
      )}
    </section>
  );
}

function PillOrNone({ value }: { value: string | null | undefined }) {
  return value ? <span className="wfd-pill">{value}</span> : <span className="wfd-placeholder">none</span>;
}

function modelInfo(cfg: Step | null | undefined): { provider: string | null | undefined; model: string | null } {
  if (!cfg?.config) return { provider: undefined, model: null };
  if (cfg.step_type === "llm_inference") {
    return { provider: undefined, model: (cfg.config as LlmInferenceConfig).agent_config?.model ?? null };
  }
  if (cfg.step_type === "structured_inference") {
    const s = cfg.config as StructuredInferenceConfig;
    return { provider: s.provider ?? null, model: s.model ?? null };
  }
  return { provider: undefined, model: null };
}

export function ModelSection({ cfg }: { cfg: Step | null | undefined }) {
  if (cfg?.step_type === "execute") return null;
  const info = modelInfo(cfg);
  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">Model</div>
      {cfg?.step_type === "structured_inference" && (
        <div className="wfd-row"><span className="rk">Provider</span><PillOrNone value={info.provider} /></div>
      )}
      <div className="wfd-row"><span className="rk">Primary</span><PillOrNone value={info.model} /></div>
    </section>
  );
}

function QuestionsSection({ cfg, isLoading }: { cfg: Step; isLoading: boolean }) {
  const questions = (cfg.config as StructuredInferenceConfig | null)?.questions;
  return (
    <section className="wfd-sec" data-testid="structured-questions-section">
      <div className="wfd-lbl">Questions</div>
      {questions ? (
        <PanelCode source={JSON.stringify(questions, null, 2)} language="json" label="Questions" />
      ) : (
        <div className="wfd-placeholder">{isLoading ? "Loading…" : "No questions configured"}</div>
      )}
    </section>
  );
}

function OutputSchemaSection({ outputSchema, isLoading }: { outputSchema: Record<string, unknown> | null; isLoading: boolean }) {
  return (
    <section className="wfd-sec">
      <div className="wfd-lbl">Output schema</div>
      {outputSchema ? <SchemaTree schema={outputSchema} /> : <div className="wfd-placeholder">{isLoading ? "Loading…" : "No output schema"}</div>}
    </section>
  );
}

export function SchemaAndQuestionsSections({
  cfg, isLoading, outputSchema,
}: {
  cfg: Step | null | undefined;
  isLoading: boolean;
  outputSchema: Record<string, unknown> | null;
}) {
  const t = cfg?.step_type;
  const showSchema = t === "llm_inference" || t === "wait_children" || t === "execute";
  return (
    <>
      {cfg && t === "structured_inference" && <QuestionsSection cfg={cfg} isLoading={isLoading} />}
      {showSchema && <OutputSchemaSection outputSchema={outputSchema} isLoading={isLoading} />}
    </>
  );
}

export function ConversationSection({
  entries, stepName, wfById, selectStep,
}: {
  entries: SessionEntry[];
  stepName: (id: string) => string;
  wfById: Map<string, AtlasWorkflow>;
  selectStep: (id: string) => void;
}) {
  const targetLabel = (d: RouteDecision): string =>
    d.targetStepId ? stepName(d.targetStepId) : d.targetWorkflowId ? (wfById.get(d.targetWorkflowId)?.name ?? d.targetWorkflowId) : d.label;

  return (
    <section className="wfd-sec" data-testid="step-conversation-section">
      <div className="wfd-lbl">Conversation <span className="n">{entries.length}</span></div>
      {entries.length ? (
        <div className="wfd-rows">
          {entries.map((entry) => (
            <div key={entry.key} className="wfd-row" data-testid="step-conversation-entry">
              <button className="wfd-trans loop" onClick={() => { selectStep(entry.fromStepId); }} type="button">
                {stepName(entry.fromStepId)} · {entry.decision.label}
              </button>
              {entry.role === "destination" ? (
                <SessionTag entry={entry.decision} testId="step-conversation-mode" stepName={stepName} />
              ) : (
                <span data-testid="step-conversation-mode" className={"wfd-tag wfd-session " + (entry.decision.session?.mode ?? "")}>
                  {entry.decision.session?.mode} → {targetLabel(entry.decision)}
                </span>
              )}
            </div>
          ))}
        </div>
      ) : (
        <div className="wfd-placeholder">No session directives — every entry starts a new conversation</div>
      )}
    </section>
  );
}

export function RouteSections({
  route, isLoading, stepName, wfById, selectStep, onSelect,
}: {
  route: RouteConfig | null;
  isLoading: boolean;
  stepName: (id: string) => string;
  wfById: Map<string, AtlasWorkflow>;
  selectStep: (id: string) => void;
  onSelect: (sel: AtlasSelection) => void;
}) {
  const hasRouteConfig = route?.route_config != null;
  const decisions = hasRouteConfig ? routeDecisions(route.route_config) : [];
  return (
    <>
      {hasRouteConfig && (
        <section className="wfd-sec" data-testid="route-decisions-section">
          <div className="wfd-lbl">Decisions <span className="n">{decisions.length}</span></div>
          <div className="wfd-rows">
            {decisions.map((entry) => {
              const sid = entry.targetStepId;
              const wid = entry.targetWorkflowId;
              return (
                <div key={entry.key} className="wfd-row" data-testid="route-decision">
                  <span className="rk">{entry.label}</span>
                  {sid ? (
                    <button className="wfd-trans" onClick={() => { selectStep(sid); }} type="button">
                      <span className="arr">→</span>{stepName(sid)}
                    </button>
                  ) : wid ? (
                    <button className="wfd-trans" onClick={() => { onSelect({ type: "workflow", workflowId: wid }); }} type="button">
                      <span className="arr">→</span>{wfById.get(wid)?.name ?? wid}
                    </button>
                  ) : null}
                  <SessionTag entry={entry} testId="route-decision-session" stepName={stepName} />
                </div>
              );
            })}
          </div>
        </section>
      )}
      <section className="wfd-sec" data-testid="route-config-section">
        <div className="wfd-lbl">Route config</div>
        {isLoading ? (
          <div className="wfd-placeholder">Loading…</div>
        ) : hasRouteConfig ? (
          <div data-testid="route-config-value">
            <PanelCode source={JSON.stringify(route.route_config, null, 2)} language="json" label="Route config" />
          </div>
        ) : (
          <div data-testid="route-config-unconfigured" className="wfd-placeholder">Unconfigured route draft</div>
        )}
      </section>
    </>
  );
}
