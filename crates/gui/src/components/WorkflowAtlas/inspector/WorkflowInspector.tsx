import { useEffect, useMemo, useState, type ReactNode } from "react";
import { commands } from "../../../bindings";
import { unwrapCommand } from "../../../query";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../../../query/projectTarget";
import { requireProjectScope } from "../../../stores/projectSelection";
import { CloseIcon, IconButton } from "../../panels";
import { IdChip } from "../../shared/HearthPrimitives";
import { splitRef } from "../layout/geometry";
import type { AtlasModel, AtlasWorkflow } from "../layout/types";
import { KIND_LABELS } from "../stepKinds";
import { AddStepForm } from "./AddStepForm";
import { kindClass, type AtlasSelection } from "./selection";

export interface WorkflowInspectorProps {
  model: AtlasModel;
  workflowId: string;
  target?: ProjectTarget;
  onSelect: (sel: AtlasSelection) => void;
  onClose: () => void;
  onHoverEdge?: (edgeId: string | null) => void;
}

interface FlowEdge {
  id: string;
  fromStep: string;
  toStep: string;
  fromWorkflow: string;
  toWorkflow: string;
  label: string | null;
}

function FactoryNameSection({
  wf,
  scope,
}: {
  wf: AtlasWorkflow;
  scope: ReturnType<typeof useProjectQueryTarget>["scope"];
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(wf.factoryName ?? "");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setDraft(wf.factoryName ?? "");
    setEditing(false);
    setError(null);
  }, [wf.id, wf.factoryName]);

  const save = async () => {
    const factoryName = draft.trim();
    setBusy(true);
    setError(null);
    try {
      await unwrapCommand(
        commands.updateWorkflow(requireProjectScope(scope), {
          workflow_id: wf.id,
          name: null,
          description: null,
          order: null,
          is_default: null,
          kanban_column: null,
          factory_name: factoryName || null,
          clear_factory_name: factoryName.length === 0,
        }),
      );
      setEditing(false);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="wfd-sec">
      <div className="wfd-lbl wfd-lbl-actions">
        <span>Factory name</span>
        <button
          className="wfd-action"
          data-testid="factory-name-edit"
          onClick={() => {
            setError(null);
            setDraft(wf.factoryName ?? "");
            setEditing((v) => !v);
          }}
          type="button"
        >
          {editing ? "Cancel" : "Edit"}
        </button>
      </div>
      {editing ? (
        <div className="wfd-editor" data-testid="factory-name-editor">
          <label>
            Factory name
            <input
              aria-label="Factory name"
              value={draft}
              onChange={(e) => { setDraft(e.target.value); }}
              placeholder="Optional factory name"
            />
          </label>
          {error && <div className="wfd-error">{error}</div>}
          <div className="wfd-editor-actions">
            <button className="wfd-action" data-testid="factory-name-clear" onClick={() => { setDraft(""); }} type="button">Clear</button>
            <button className="wfd-save" data-testid="factory-name-save" disabled={busy} onClick={() => { void save(); }} type="button">
              {busy ? "Saving…" : "Save factory name"}
            </button>
          </div>
        </div>
      ) : (
        <div className="wfd-text" data-testid="factory-name-value">{wf.factoryName ?? "None"}</div>
      )}
    </section>
  );
}

function FlowRow({
  variant, label, onClick, children, edgeId, onHoverEdge,
}: {
  variant: "out" | "in" | "loop";
  label: string | null;
  onClick: () => void;
  children: ReactNode;
  edgeId?: string;
  onHoverEdge?: ((edgeId: string | null) => void) | undefined;
}) {
  return (
    <button
      className={"wfd-tr " + variant}
      onClick={onClick}
      onMouseEnter={onHoverEdge && edgeId ? () => { onHoverEdge(edgeId); } : undefined}
      onMouseLeave={onHoverEdge ? () => { onHoverEdge(null); } : undefined}
      type="button"
    >
      <span className="ldot" />
      <span className="ep">{children}</span>
      {label ? <span className="lab">{label}</span> : null}
    </button>
  );
}

function partitionWorkflowEdges(model: AtlasModel, wfId: string | undefined) {
  const res = { out: [] as FlowEdge[], inb: [] as FlowEdge[], loops: [] as FlowEdge[] };
  if (!wfId) return res;
  for (const e of model.edges) {
    const [fw, fs] = splitRef(e.from);
    const [tw, ts] = splitRef(e.to);
    const edge: FlowEdge = { id: e.id, fromStep: fs, toStep: ts, fromWorkflow: fw, toWorkflow: tw, label: e.label };
    if (fw === wfId && tw === wfId) {
      if (e.kind === "loop") res.loops.push(edge);
    } else if (fw === wfId) res.out.push(edge);
    else if (tw === wfId) res.inb.push(edge);
  }
  return res;
}

function WorkflowHeader({
  wf, outCount, inCount, loopCount, onClose,
}: {
  wf: AtlasWorkflow;
  outCount: number;
  inCount: number;
  loopCount: number;
  onClose: () => void;
}) {
  return (
    <div className="wfd-hd pane-head">
      <div className="wfd-hd-top">
        <span className="wfd-eyebrow"><span className="dot" />Workflow details · {wf.phase}</span>
        {wf.isDefault ? <span className="wfd-badge">Default</span> : null}
        <span className={"wfd-status" + (wf.running > 0 ? " live" : "")}>
          {wf.running > 0 ? <span className="pulse" /> : null}
          {wf.running > 0 ? `${String(wf.running)} running` : "idle"}
        </span>
        <span className="wfd-close"><IconButton onClick={onClose} ariaLabel="Close panel"><CloseIcon /></IconButton></span>
      </div>
      <div className="wfd-title">{wf.name}</div>
      <IdChip id={wf.id} kind="workflow" testId="workflow-detail-id" />
      <div className="wfd-sub">
        <span>{wf.stepIds.length} steps</span><span className="sep">·</span>
        <span>{outCount} out</span><span className="sep">·</span>
        <span>{inCount} in</span>
        {loopCount > 0 && <><span className="sep">·</span><span>{loopCount} loop-back{loopCount > 1 ? "s" : ""}</span></>}
      </div>
    </div>
  );
}

export function WorkflowInspector({
  model, workflowId, target = SELECTED_PROJECT_TARGET, onSelect, onClose, onHoverEdge,
}: WorkflowInspectorProps) {
  const { scope } = useProjectQueryTarget(target);
  const wfById = useMemo(() => new Map(model.workflows.map((w) => [w.id, w])), [model.workflows]);
  const wf = wfById.get(workflowId);
  const [adding, setAdding] = useState(false);

  const { out, inb, loops } = useMemo(() => partitionWorkflowEdges(model, wf?.id), [model, wf?.id]);
  const steps = useMemo(() => {
    if (!wf) return [];
    return wf.stepIds
      .map((sid) => model.steps.find((s) => s.id === `${wf.id}.${sid}`))
      .filter((s): s is NonNullable<typeof s> => Boolean(s));
  }, [model.steps, wf]);

  const stepName = useMemo(() => {
    const byId = new Map(steps.map((s) => [s.stepId, s.name]));
    return (sid: string) => byId.get(sid) ?? sid;
  }, [steps]);

  if (!wf) return null;

  const selectWf = (id: string) => () => { onSelect({ type: "workflow", workflowId: id }); };
  const selectStep = (stepId: string) => () => { onSelect({ type: "step", workflowId: wf.id, stepId }); };

  return (
    <div className="wfd kindspine" data-no-pan>
      <WorkflowHeader wf={wf} outCount={out.length} inCount={inb.length} loopCount={loops.length} onClose={onClose} />

      <div className="wfd-body">
        {wf.description && <section className="wfd-sec"><div className="wfd-text">{wf.description}</div></section>}
        <FactoryNameSection wf={wf} scope={scope} />
        <section className="wfd-sec">
          <div className="wfd-stats">
            <div className="wfd-stat"><div className="k">Phase</div><div className="v sm">{wf.phase}</div></div>
            <div className="wfd-stat"><div className="k">Steps</div><div className="v">{wf.stepIds.length}</div></div>
            <div className="wfd-stat"><div className="k">Tasks · running</div><div className="v sm">{wf.total} · {wf.running}</div></div>
            <div className="wfd-stat"><div className="k">Out · in</div><div className="v sm">{out.length} · {inb.length}</div></div>
            <div className="wfd-stat"><div className="k">Loop-backs</div><div className="v">{loops.length}</div></div>
          </div>
        </section>

        <section className="wfd-sec">
          <div className="wfd-lbl wfd-lbl-actions">
            <span>Steps <span className="n">{steps.length}</span></span>
            <button className="wfd-action" onClick={() => { setAdding((v) => !v); }} type="button">{adding ? "Cancel" : "Add step"}</button>
          </div>
          {adding && (
            <AddStepForm
              wf={wf}
              scope={scope}
              onCreated={(stepId) => {
                setAdding(false);
                if (stepId) onSelect({ type: "step", workflowId: wf.id, stepId });
              }}
            />
          )}
          <div className="wfd-steps">
            {steps.map((s, i) => (
              <button key={s.id} className={"wfd-step " + kindClass(s.kind)} onClick={selectStep(s.stepId)} type="button">
                <span className="num">{i + 1}</span>
                <span className="nm">{s.name}</span>
                <span className="kd">{KIND_LABELS[s.kind]}</span>
                <span className="arr">›</span>
              </button>
            ))}
          </div>
        </section>

        {loops.length > 0 && (
          <section className="wfd-sec">
            <div className="wfd-lbl">Loop-backs <span className="n">{loops.length}</span></div>
            <div className="wfd-flow">
              {loops.map((e) => (
                <FlowRow key={e.id} variant="loop" label={e.label} onClick={selectStep(e.toStep)} edgeId={e.id} onHoverEdge={onHoverEdge}>
                  <span>{stepName(e.fromStep)}</span><span className="arr">→</span><span className="tgt">{stepName(e.toStep)}</span>
                </FlowRow>
              ))}
            </div>
          </section>
        )}

        <section className="wfd-sec">
          <div className="wfd-lbl">Routes out <span className="n">{out.length}</span></div>
          {out.length ? (
            <div className="wfd-flow">
              {out.map((e) => (
                <FlowRow key={e.id} variant="out" label={e.label} onClick={selectWf(e.toWorkflow)} edgeId={e.id} onHoverEdge={onHoverEdge}>
                  <span className="tgt">{wfById.get(e.toWorkflow)?.name ?? e.toWorkflow}</span>
                </FlowRow>
              ))}
            </div>
          ) : (
            <div className="wfd-empty">terminal — no outgoing routes</div>
          )}
        </section>

        <section className="wfd-sec">
          <div className="wfd-lbl">Routes in <span className="n">{inb.length}</span></div>
          {inb.length ? (
            <div className="wfd-flow">
              {inb.map((e) => (
                <FlowRow key={e.id} variant="in" label={e.label} onClick={selectWf(e.fromWorkflow)} edgeId={e.id} onHoverEdge={onHoverEdge}>
                  <span className="tgt">{wfById.get(e.fromWorkflow)?.name ?? e.fromWorkflow}</span>
                </FlowRow>
              ))}
            </div>
          ) : (
            <div className="wfd-empty">no inbound routes</div>
          )}
        </section>
      </div>
    </div>
  );
}
