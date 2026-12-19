import { Fragment, useContext, useId, useState, type ReactNode } from "react";
import { ChatSessionContext } from "../toolChange/ChatSessionContext";
import { messageMatches, useThreadFindQuery } from "../find";
import type { ToolMessage } from "../types";
import { activityNames } from "./classification";
import { activitySummary } from "./grouping";
import { useDecisionActivities } from "./useDecisionActivities";
import { useActivities } from "./useActivities";
import { TurnLiveContext } from "./TurnLiveContext";
import { fallbackAnalysis, type ActivityAnalysis } from "./types";

function Chevron({ open }: { open: boolean }) {
  return (
    <svg className={`tool-activity-chevron${open ? " is-open" : ""}`} viewBox="0 0 16 16" width="14" height="14" fill="none" aria-hidden="true">
      <path d="m6 4 4 4-4 4" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function callState(call: ToolMessage, turnLive: boolean) {
  if (call.error || call.status === "err") return { tone: "error", label: "Recorded error" };
  if (call.status === "pending" && turnLive) return { tone: "pending", label: "Awaiting result" };
  return null;
}

function RecordedData({ kind, content }: { kind: "Arguments" | "Recorded result"; content?: ReactNode }) {
  const isArgs = kind === "Arguments";
  return (
    <section className="tool-activity-raw-panel" aria-label={kind}>
      <div className="tool-activity-raw-heading">
        {isArgs ? "Arguments" : "Result"}
        <span>{content === undefined ? "not yet recorded" : "as recorded"}</span>
      </div>
      {typeof content === "string" ? (
        <pre tabIndex={0} aria-label={isArgs ? "Raw arguments" : "Raw recorded result"}>{content}</pre>
      ) : content != null ? (
        <div className="tool-activity-recorded-body">{content}</div>
      ) : (
        <div className="tool-activity-empty">No result recorded</div>
      )}
    </section>
  );
}

function deriveCallLabel(call: ToolMessage, analysis: ActivityAnalysis): string {
  if (call.reportedSummary) return call.reportedSummary;
  if (analysis.analysisState === "loading") return "Analyzing…";
  if (analysis.analysisState === "unavailable") return "Analysis unavailable";
  const labels = [...new Set(analysis.operations.flatMap((op) => op.activities.map((l) => activityNames.get(l) ?? l)))];
  if (!labels.length) return "Unclassified";
  return labels.slice(0, 2).join(" · ") + (labels.length > 2 ? ` · +${String(labels.length - 2)} more` : "");
}

function CallRawDetails({ call, analysis, toolName, rawId }: { call: ToolMessage; analysis: ActivityAnalysis; toolName: string | undefined; rawId: string }) {
  const ops = analysis.operations;
  const targets = [...new Set(ops.flatMap((op) => op.targets ?? []))];
  const relationships = [...new Set(ops.flatMap((op) => op.relationships))].filter((r) => r !== "shell wrapper (requested)");
  const unresolved = [...new Set(ops.flatMap((op) => (op.unresolved ? [op.unresolved] : [])))];
  return (
    <div className="tool-activity-raw" id={rawId}>
      <div className="tool-activity-note">Requested activity <span>Individual execution is unconfirmed</span></div>
      <div className="tool-activity-provider">Tool: <span>{toolName ?? "Shell call"}</span></div>
      {targets.length > 0 && (
        <div className="tool-activity-detail-targets">
          {targets.map((t) => <code className="tool-activity-target" key={t}>{t}</code>)}
        </div>
      )}
      {relationships.length > 0 && (
        <div className="tool-activity-call-relationships tool-activity-relationships">
          {relationships.map((r) => <span key={r}>{r}</span>)}
        </div>
      )}
      {unresolved.map((reason) => <div className="tool-activity-unresolved" key={reason}>{reason}</div>)}
      {call.activityInput ? (
        <RecordedData kind="Arguments" content={call.rawInput ?? JSON.stringify(call.activityInput.input, null, 2)} />
      ) : call.args ? (
        <RecordedData kind="Arguments" content={call.args} />
      ) : null}
      <RecordedData kind="Recorded result" content={call.recordedResult ?? call.body} />
    </div>
  );
}

function CallDisclosure({
  call, analysis, onSelect, selected, rawOpen, onToggleRaw,
}: {
  call: ToolMessage;
  analysis: ActivityAnalysis;
  onSelect?: (() => void) | undefined;
  selected?: boolean;
  rawOpen: boolean;
  onToggleRaw: () => void;
}) {
  const findMatch = messageMatches(call, useThreadFindQuery());
  const open = (call.onToggle ? call.collapsed === false : rawOpen) || findMatch;
  const rawId = useId();
  const state = callState(call, useContext(TurnLiveContext));
  const label = deriveCallLabel(call, analysis);
  const toolName = call.activityInput?.name ?? call.name;
  const input = call.activityInput?.input;
  const hasShell = (typeof input?.CommandLine === "string" && Boolean(input.CommandLine.trim())) ||
    (toolName === "Bash" && typeof input?.command === "string" && Boolean(input.command.trim()));
  const showToolName = Boolean(call.reportedSummary && toolName && toolName !== label && !hasShell);

  return (
    <li className={`tool-activity-call${selected ? " sel" : ""}`} data-evt={call.evt} data-find-match={findMatch ? "" : undefined}>
      <button
        type="button"
        className="tool-activity-call-toggle"
        aria-label={`${label}${showToolName && toolName ? ` (${toolName})` : ""} — Raw arguments and recorded result`}
        aria-expanded={open}
        aria-controls={open ? rawId : undefined}
        onClick={() => { onSelect?.(); (call.onToggle ?? onToggleRaw)(); }}
      >
        <Chevron open={open} />
        <span className="tool-activity-call-label">{label}</span>
        {showToolName && <code className="tool-activity-call-name">{toolName}</code>}
        {analysis.operations.some((op) => op.inferredActivities?.length) ? (
          <span className="tool-activity-inferred" title="Activity inferred by the decision model">inferred</span>
        ) : null}
        {state ? (
          <span className={`tool-activity-status is-${state.tone}`} title={state.label}>
            <span className="tool-activity-status-dot" aria-hidden="true" />
            <span className="sr-only">{state.label}</span>
          </span>
        ) : null}
      </button>
      {open ? <CallRawDetails call={call} analysis={analysis} toolName={toolName} rawId={rawId} /> : null}
    </li>
  );
}

function ActivityGroup({
  calls, renderChanges, selectedEvt, onSelect,
}: {
  calls: ToolMessage[];
  selectedEvt?: string | null;
  onSelect?: (evt: string) => void;
  renderChanges?: (call: ToolMessage) => ReactNode;
}) {
  const [userOpen, setOpen] = useState(() => calls.some((c) => c.onToggle && c.collapsed === false));
  const findQuery = useThreadFindQuery();
  const open = userOpen || calls.some((c) => messageMatches(c, findQuery));
  const [rawExpanded, setRawExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const id = useId();
  const [retryToken, setRetryToken] = useState(0);
  const sessionId = useContext(ChatSessionContext);
  const rows = useDecisionActivities(useActivities(calls, retryToken), sessionId, open);
  const summary = activitySummary(rows);
  const singleSummary = calls.length === 1 ? calls.at(0)?.reportedSummary : undefined;
  const turnLive = useContext(TurnLiveContext);
  const pending = turnLive ? calls.filter((c) => c.status === "pending").length : 0;
  const errors = calls.filter((c) => c.error || c.status === "err").length;

  return (
    <>
      <div className={`tool-activity-group${open ? " is-open" : ""}`}>
        <button type="button" className="tool-activity-summary" aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => { setOpen((v) => !v); }}>
          <Chevron open={open} />
          <span className="tool-activity-count">{calls.length} {calls.length === 1 ? "call" : "calls"}</span>
          {" for "}
          <span className="tool-activity-label">{singleSummary || summary.labels.join(", ") || "tool activity"}</span>
          {!singleSummary && summary.overflow ? <span className="tool-activity-overflow"> +{summary.overflow} more</span> : null}
          {pending || errors ? (
            <span className="tool-activity-summary-status">
              {pending ? <span>{pending} awaiting results</span> : null}
              {errors ? <span className="is-error">{errors} recorded errors</span> : null}
            </span>
          ) : null}
        </button>
        {open ? (
          <div className="tool-activity-details" id={id}>
            {rows.some((r) => r.analysisState === "unavailable") ? (
              <button type="button" className="tool-activity-retry" onClick={() => { setRetryToken((v) => v + 1); }}>Retry analysis</button>
            ) : null}
            <ol className="tool-activity-calls">
              {calls.map((call, i) => (
                <CallDisclosure
                  key={call.evt}
                  call={call}
                  analysis={rows.at(i) ?? fallbackAnalysis}
                  selected={selectedEvt === call.evt}
                  onSelect={onSelect ? () => { onSelect(call.evt); } : undefined}
                  rawOpen={rawExpanded.has(call.evt)}
                  onToggleRaw={() => {
                    setRawExpanded((cur) => {
                      const next = new Set(cur);
                      if (!next.delete(call.evt)) next.add(call.evt);
                      return next;
                    });
                  }}
                />
              ))}
            </ol>
          </div>
        ) : null}
      </div>
      {renderChanges ? calls.map((call) => <Fragment key={call.evt}>{renderChanges(call)}</Fragment>) : null}
    </>
  );
}

export function ToolActivityGroup(props: {
  calls: ToolMessage[];
  renderChanges?: (call: ToolMessage) => ReactNode;
  selectedEvt?: string | null;
  onSelect?: (evt: string) => void;
}) {
  const sessionId = useContext(ChatSessionContext);
  return <ActivityGroup key={sessionId ?? "trace"} {...props} />;
}
