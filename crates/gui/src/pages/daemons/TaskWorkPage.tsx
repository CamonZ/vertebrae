import { useLocation, useNavigate, useParams, useSearchParams } from "react-router-dom";
import type {
  DaemonErrorKind,
  TaskPlacement,
  WorkspaceReadOperation,
  WorkspaceReadOutcome,
  WorkspaceReadRefusal,
  WorkspaceReadTarget,
} from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { EmptyState } from "../../components/molecules/EmptyState";
import { SegmentedControl } from "../../components/molecules/SegmentedControl";
import { IdChip } from "../../components/shared/HearthPrimitives";
import { Spinner } from "../../components/Spinner";
import { useRemoteWorkspace, type RemoteWorkspaceRead } from "../../hooks/useRemoteWorkspace";
import { useTaskPlacements } from "../../hooks/useTaskPlacements";
import { formatAgo } from "../../utils/formatRelative";
import { openedFrom, workPageState } from "../../utils/workReturn";
import { RemoteChanges } from "./RemoteChanges";
import { RemoteConversations } from "./RemoteConversations";

const VIEWS = [
  { value: "changes", label: "Changes" },
  { value: "conversation", label: "Conversations" },
] as const;

const REFUSALS: Record<WorkspaceReadRefusal, { title: string; description: string }> = {
  out_of_scope: {
    title: "Not this location's task",
    description: "The location does not hold this task, or its project is no longer enabled there.",
  },
  no_worktree: {
    title: "No worktree",
    description: "The task has no worktree at this location yet, or it was removed.",
  },
  unreadable: {
    title: "The location could not read it",
    description: "Its daemon log says why. Nothing was changed there.",
  },
};

function failureText(kind: DaemonErrorKind | null, message: string, location: string): string {
  if (kind === "location_unavailable") return `${location} is offline, or no longer holds this task.`;
  if (kind === "location_timed_out") return `${location} did not answer in time.`;
  return message;
}

function locationName(placement: TaskPlacement | undefined, locationId: string): string {
  const candidate = placement?.candidates.find(({ location_id }) => location_id === locationId);
  return candidate?.name ?? `Location ${locationId.slice(0, 8)}`;
}

function Outcome({ outcome }: { outcome: WorkspaceReadOutcome }) {
  switch (outcome.kind) {
    case "changes":
      return <RemoteChanges changes={outcome.value} />;
    case "conversations":
      return <RemoteConversations chats={outcome.value} />;
    case "refused":
      return <EmptyState {...REFUSALS[outcome.value]} />;
  }
}

function Content({
  target,
  view,
  location,
}: {
  target: WorkspaceReadTarget;
  view: WorkspaceReadOperation;
  location: string;
}) {
  const read = useRemoteWorkspace(target, view);
  const failure = read.error === null ? null : failureText(read.errorKind, read.error, location);

  // Earlier content outlives a failed refresh, an earlier refusal does not.
  const hasOutcome = failure === null || read.data?.outcome.kind !== "refused";
  if (read.data && hasOutcome) {
    return <Answered read={read.data} isRefreshing={read.isRefreshing} failure={failure} onRefresh={read.refetch} />;
  }
  if (failure !== null && !read.isRefreshing) {
    return (
      <div role="alert">
        <EmptyState
          title="Nothing to show"
          description={failure}
          action={<Button size="sm" onClick={read.refetch}>Try again</Button>}
        />
      </div>
    );
  }
  return (
    <div role="status" className="task-work-loading">
      <Spinner />
      <span className="task-work-meta">Reading from {location}…</span>
    </div>
  );
}

function Answered({
  read,
  isRefreshing,
  failure,
  onRefresh,
}: {
  read: RemoteWorkspaceRead;
  isRefreshing: boolean;
  failure: string | null;
  onRefresh: () => void;
}) {
  return (
    <>
      <div className="task-work-freshness">
        <span role="status" className="task-work-meta">
          {isRefreshing ? "Reading again…" : `Read ${formatAgo(read.readAt)}`}
        </span>
        <Button size="sm" variant="ghost" disabled={isRefreshing} onClick={onRefresh}>Refresh</Button>
      </div>
      {failure !== null && (
        <p role="alert" className="task-work-warning">{failure} This is what it answered before.</p>
      )}
      <Outcome outcome={read.outcome} />
    </>
  );
}

/** A task's changes and conversations, read-only, from the location that has them. */
export function TaskWorkPage() {
  const { locationId = "", projectId = "", taskId = "" } = useParams();
  const [search, setSearch] = useSearchParams();
  const navigate = useNavigate();
  const entry = useLocation();
  const placement = useTaskPlacements([taskId]).data?.find(({ task_id }) => task_id === taskId);

  const view: WorkspaceReadOperation = search.get("view") === "conversation" ? "conversation" : "changes";
  const location = locationName(placement, locationId);
  const goBack = () => {
    // The first page of a session has nothing behind it.
    if (entry.key === "default") void navigate("/daemons");
    else void navigate(-1);
  };

  return (
    <main className="task-work-page" aria-label="Work at another location">
      <header className="task-work-head">
        <Button size="sm" variant="ghost" onClick={goBack}>← Back</Button>
        <div className="task-work-heading">
          <h1>Work at {location}</h1>
          <div className="task-work-task">
            <IdChip id={taskId} taskKey={placement?.key ?? null} />
            {placement && <span>{placement.title}</span>}
          </div>
        </div>
        <SegmentedControl
          ariaLabel="What to show"
          options={VIEWS}
          value={view}
          onChange={(value) => { setSearch({ view: value }, { replace: true, state: workPageState(openedFrom(entry.state)) }); }}
        />
      </header>
      <div className="task-work-body">
        <Content
          target={{ location_id: locationId, project_id: projectId, task_id: taskId }}
          view={view}
          location={location}
        />
      </div>
    </main>
  );
}
