import type { SessionDirective, SessionMode } from "../../bindings";
import { ChoiceField } from "./fields";
import { sourceOptions, stepById, type StepGraph } from "./stepGraph";

const MODE_LABELS: Record<SessionMode, string> = {
  new: "New conversation",
  resume: "Resume a conversation",
  fork: "Fork a conversation",
};

const MODE_HELP: Record<SessionMode, string> = {
  new: "Starts without earlier messages",
  resume: "Continues the same conversation",
  fork: "Continues a copy; the original stays as it was",
};

const MODE_OPTIONS = Object.entries(MODE_LABELS).map(([value, label]) => ({ value, label }));

interface SessionFieldProps {
  label?: string;
  destinationId: string | null;
  session: SessionDirective | null;
  graph: StepGraph;
  error: string | undefined;
  onChange: (session: SessionDirective | null) => void;
}

function SourceField({ destinationId, session, graph, error, onChange }: Omit<SessionFieldProps, "label" | "session"> & { session: SessionDirective }) {
  const source = session.step_id === destinationId ? "" : session.step_id ?? "";
  const own = destinationId === null ? "Pick a step" : `${stepById(graph, destinationId)?.name ?? "This step"}'s own`;

  return (
    <ChoiceField
      label="From"
      value={source}
      options={[{ value: "", label: own }, ...sourceOptions(graph, destinationId, source)]}
      onChange={(id) => { onChange({ mode: session.mode, ...(id !== "" && { step_id: id }) }); }}
      error={error}
    />
  );
}

export function SessionField({ label = "Conversation", session, error, ...source }: SessionFieldProps) {
  const mode = session?.mode ?? "new";
  const continued = session && mode !== "new" ? session : null;

  const chooseMode = (next: string) => {
    source.onChange(next === "new" ? null : { ...session, mode: next as SessionMode });
  };

  return (
    <div className="grid grid-cols-2 gap-3">
      <ChoiceField label={label} value={mode} options={MODE_OPTIONS} onChange={chooseMode} help={MODE_HELP[mode]} error={continued ? undefined : error} />
      {continued && <SourceField {...source} session={continued} error={error} />}
    </div>
  );
}
