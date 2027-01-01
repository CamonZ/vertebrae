import type { ReactNode } from "react";
import type {
  Evidence,
  StepEvidence,
  JsonValue,
  RoutingEvidence,
  SessionEvidence,
} from "../../../bindings";
import type { AutomatedConversation } from "../../../chat/conversation";
import { useStepEvidence, type StepVisit } from "../../../hooks/useRunHistory";
import { JsonTree } from "../../Artifacts/JsonTree";
import { KIND_LABELS } from "../../WorkflowAtlas/stepKinds";
import { IdChip } from "../../shared/HearthPrimitives";
import { stepKindFromStepType } from "../../thread/normalize";
import { isStillRunning, WrittenVersions } from "./StepArtifactsMenu";
import { toolCounts, type VisitTranscript } from "./runThreads";
import type { VisitName } from "./visitNames";

interface RunVisits {
  visits: readonly StepVisit[];
  names: ReadonlyMap<string, VisitName>;
  onVisit: (visitId: string) => void;
}

function VisitLink({ id, run }: { id: string; run: RunVisits }) {
  const name = run.names.get(id);
  if (!name) return <IdChip id={id} kind="step execution" />;

  return (
    <button type="button" className="run-steps-link" onClick={() => { run.onVisit(id); }}>
      {name.step}
      {name.repeat && ` (${name.repeat.toLowerCase()})`}
    </button>
  );
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="run-steps-fact">
      <dt>{label}</dt>
      <dd>{children}</dd>
    </div>
  );
}

/** A fact Sacrum recorded. Nothing for a kind of step that never has it. */
function EvidenceFact<T>({
  label,
  evidence,
  children,
}: {
  label: string;
  evidence: Evidence<T>;
  children: (value: T) => ReactNode;
}) {
  switch (evidence.state) {
    case "not_applicable":
      return null;
    case "not_recorded":
      return <Fact label={label}>Not recorded</Fact>;
    case "recorded":
      return <Fact label={label}>{children(evidence.value)}</Fact>;
  }
}

function SessionStart({
  session,
  run,
}: {
  session: SessionEvidence;
  run: RunVisits;
}) {
  if (session.forked_from_execution_id !== null)
    return (
      <>
        Forked from <VisitLink id={session.forked_from_execution_id} run={run} />
      </>
    );

  if (session.resume_session_id !== null)
    return (
      <>
        Continues from{" "}
        <VisitLink id={session.conversation_root_execution_id} run={run} />
      </>
    );

  return "New conversation";
}

function Destination({
  routing,
  visit,
  run,
}: {
  routing: RoutingEvidence;
  visit: StepVisit;
  run: RunVisits;
}) {
  const { destination } = routing;
  if (!destination) return "No destination";
  if (destination.kind === "workflow")
    return (
      <>
        Went to workflow <IdChip id={destination.workflow_id} kind="workflow" />
      </>
    );

  const { step_id } = destination;
  const next = run.visits
    .slice(run.visits.indexOf(visit) + 1)
    .find(({ execution }) => execution.step_id === step_id);

  return (
    <>
      Went to{" "}
      {next ? (
        <VisitLink id={next.execution.id} run={run} />
      ) : (
        <IdChip id={step_id} kind="step" />
      )}
    </>
  );
}

function routeReason({ matched_rule_id, used_default }: RoutingEvidence) {
  if (matched_rule_id !== null) return `Matched rule ${matched_rule_id}`;
  return used_default ? "No rule matched, so it took the default" : null;
}

function Decision({
  routing,
  visit,
  run,
}: {
  routing: RoutingEvidence;
  visit: StepVisit;
  run: RunVisits;
}) {
  const reason = routeReason(routing);
  const isOwnOutput = routing.source_execution_id === visit.execution.id;

  return (
    <>
      <div>
        <Destination routing={routing} visit={visit} run={run} />
      </div>
      {reason && <div>{reason}</div>}
      {!isOwnOutput && (
        <div>
          Based on <VisitLink id={routing.source_execution_id} run={run} />
        </div>
      )}
      {routing.context !== null && (
        <Recorded label="Values it read" value={routing.context} />
      )}
    </>
  );
}

function Recorded({ label, value }: { label: string; value: JsonValue }) {
  return (
    <details className="run-steps-record">
      <summary>{label}</summary>
      {typeof value === "string" ? <pre tabIndex={0}>{value}</pre> : <JsonTree value={value} />}
    </details>
  );
}

function Tools({ transcript }: { transcript: VisitTranscript }) {
  switch (transcript.status) {
    case "loading":
      return "Loading the transcript…";
    case "missing":
      return "This step recorded no transcript";
    case "shown": {
      const counts = [...toolCounts(transcript.thread)];
      return counts.length === 0
        ? "None used"
        : counts.map(([name, count]) => `${name} × ${String(count)}`).join(", ");
    }
  }
}

function lineCount(text: string) {
  const lines = text.trimEnd().split("\n").length;
  return `${String(lines)} ${lines === 1 ? "line" : "lines"}`;
}

/** What a step of this type calls its instructions. */
function promptLabel(stepType: string) {
  if (stepType === "execute") return "Script";
  return stepType === "human_input" ? "Question" : "Prompt";
}

interface StepVisitDetailsProps extends RunVisits {
  conversation: AutomatedConversation;
  visit: StepVisit;
  transcript: VisitTranscript;
}

function RecordedDetails({
  conversation: { scope, runId },
  evidence: { config, prompt, session, native_session_id, routing, artifacts, redacted },
  visit,
  transcript,
  ...run
}: StepVisitDetailsProps & { evidence: StepEvidence }) {
  const { execution } = visit;
  const instructions = promptLabel(execution.step_type);
  const usesTools = session.state !== "not_applicable" || transcript.status === "shown";

  return (
    <>
      <dl className="run-steps-facts">
        <Fact label="Step type">
          {KIND_LABELS[stepKindFromStepType(execution.step_type)]}
          {execution.model && <span className="run-steps-data"> {execution.model}</span>}
        </Fact>
        <EvidenceFact label="Decision" evidence={routing}>
          {(value) => <Decision routing={value} visit={visit} run={run} />}
        </EvidenceFact>
        <EvidenceFact label="Session" evidence={session}>
          {(value) => (
            <>
              <SessionStart session={value} run={run} />{" "}
              {native_session_id.state === "recorded" && (
                <IdChip id={native_session_id.value} kind="chat session" />
              )}
            </>
          )}
        </EvidenceFact>
        {usesTools && <Fact label="Tools"><Tools transcript={transcript} /></Fact>}
        {(artifacts.state === "recorded" || !isStillRunning(execution.status)) && (
          <EvidenceFact label="Artifacts" evidence={artifacts}>
            {(versions) => (
              <WrittenVersions scope={scope} runId={runId} executionId={execution.id} versions={versions} />
            )}
          </EvidenceFact>
        )}
        {prompt.state === "not_recorded" && <Fact label={instructions}>Not recorded</Fact>}
      </dl>
      {prompt.state === "recorded" && (
        <Recorded label={`${instructions} (${lineCount(prompt.value)})`} value={prompt.value} />
      )}
      {config.state === "recorded" && (
        <Recorded label="Step configuration" value={config.value} />
      )}
      {redacted && <p>Credentials are hidden.</p>}
    </>
  );
}

/** What one visit originally ran with, and how it joined the run. */
export function StepVisitDetails({ conversation, ...details }: StepVisitDetailsProps) {
  const evidence = useStepEvidence(conversation, details.visit.execution.id);

  if (evidence.status === "loading")
    return <p role="status">Loading what this step ran with…</p>;

  if (evidence.status === "failed")
    return (
      <p role="alert">
        Could not load what this step ran with: {evidence.message}{" "}
        <button type="button" className="run-steps-link" onClick={evidence.retry}>Retry</button>
      </p>
    );

  return (
    <>
      {evidence.staleReason && (
        <p role="alert">
          This may be out of date: {evidence.staleReason}{" "}
          <button type="button" className="run-steps-link" onClick={evidence.retry}>Retry</button>
        </p>
      )}
      <RecordedDetails conversation={conversation} evidence={evidence.data} {...details} />
    </>
  );
}
