import type {
  Daemon,
  EnrolledLocation,
  ProjectLocations,
  ReportedRevision,
  TargetObservation,
} from "../../bindings";
import { daemonErrorKind } from "../../daemons/errors";
import {
  AVAILABILITY,
  locationOfDaemon,
  projectLocationErrorMessage,
  projectsAt,
  type ProjectHere,
} from "../../daemons/projectLocations";
import {
  describeFreshness,
  reportedRevisions,
  shortRevision,
} from "../../daemons/revisionFreshness";
import type { DaemonReadResult } from "../../daemons/useDaemonQuery";
import { useSetProjectLocation } from "../../hooks/useProjectLocations";
import { useRevisionFreshness } from "../../hooks/useRevisionFreshness";
import { useNow } from "../../hooks/useWorktreePr";
import { errorMessage } from "../../query";
import { formatAgo } from "../../utils/formatRelative";
import { Badge } from "../atoms/Badge";
import { Button } from "../atoms/Button";
import { Toggle } from "../Toggle";

const AGE_REFRESH_MS = 15_000;

function Commit({
  revision,
  label,
  at,
  now,
}: {
  revision: string;
  label: string;
  at: string;
  now: number;
}) {
  return (
    <span>
      <code title={revision}>{shortRevision(revision)}</code> {label}{" "}
      <time dateTime={at} title={new Date(at).toLocaleString()}>
        {formatAgo(at, new Date(now))}
      </time>
    </span>
  );
}

/** How current the commit is, whether or not the location is ready. */
function Freshness({
  reported,
  isOffline,
  target,
  now,
}: {
  reported: ReportedRevision;
  isOffline: boolean;
  target: TargetObservation | null;
  now: number;
}) {
  return (
    <div className="daemon-project-note daemon-project-freshness">
      <p>
        {isOffline && "Last known commit: "}
        {describeFreshness(target, reported.revision)}
      </p>
      <p className="daemon-project-commits">
        <Commit
          revision={reported.revision}
          label="reported"
          at={reported.at}
          now={now}
        />
        {target?.state === "fetched" && (
          <Commit
            revision={target.revision}
            label={`on ${target.branch}, fetched`}
            at={target.fetched_at}
            now={now}
          />
        )}
      </p>
    </div>
  );
}

function ProjectRow({
  project,
  target,
  now,
  location,
  connectionId,
}: {
  project: ProjectHere;
  target: TargetObservation | null;
  now: number;
  location: EnrolledLocation;
  connectionId: string;
}) {
  const change = useSetProjectLocation(connectionId, project.id, location.id);
  const availability = project.state && AVAILABILITY[project.state];
  const notes = [
    availability?.explanation,
    project.elsewhere.length > 0 && `Also at ${project.elsewhere.join(", ")}.`,
  ].filter(Boolean);

  return (
    <li className="daemon-project" data-testid={`daemon-project-${project.id}`}>
      <span className="daemon-project-name" title={project.name}>
        {project.name}
      </span>
      <span className="daemon-project-state" role="status">
        {change.isPending ? (
          <Badge>{change.variables ? "Enabling…" : "Disabling…"}</Badge>
        ) : (
          availability && (
            <Badge intent={availability.intent} dot>
              {availability.label}
            </Badge>
          )
        )}
      </span>
      <Toggle
        checked={project.state !== null}
        label={`${project.name} at ${location.name}`}
        onChange={(enabled) => {
          if (!change.isPending) change.mutate(enabled);
        }}
      />
      {project.reported && (
        <Freshness
          reported={project.reported}
          isOffline={project.state === "offline"}
          target={target}
          now={now}
        />
      )}
      {notes.length > 0 && (
        <p className="daemon-project-note">{notes.join(" ")}</p>
      )}
      {change.error && (
        <p className="daemon-project-note daemon-project-error" role="alert">
          {projectLocationErrorMessage(
            daemonErrorKind(change.error),
            errorMessage(change.error)
          )}
        </p>
      )}
    </li>
  );
}

function ProjectList({
  daemonId,
  known,
  connectionId,
}: {
  daemonId: string;
  known: ProjectLocations;
  connectionId: string;
}) {
  const location = locationOfDaemon(known, daemonId);
  const projects = location ? projectsAt(known, location.id) : [];
  const targetOf = useRevisionFreshness(
    connectionId,
    reportedRevisions(projects)
  );
  const now = useNow(AGE_REFRESH_MS);

  if (!location) {
    return (
      <p className="daemon-projects-hint">
        This daemon has no location yet. Update Vertebrae on its machine to
        choose projects here.
      </p>
    );
  }
  if (known.projects.length === 0) {
    return (
      <p className="daemon-projects-hint">This account has no projects yet.</p>
    );
  }

  return (
    <>
      <ul className="daemon-project-list">
        {projects.map((project) => (
          <ProjectRow
            key={`${location.id}/${project.id}`}
            project={project}
            target={targetOf(project.id)}
            now={now}
            location={location}
            connectionId={connectionId}
          />
        ))}
      </ul>
      <p className="daemon-projects-hint">
        Disabling a project stops new work here. Its files stay on the machine.
      </p>
    </>
  );
}

/** The projects of the account, and which of them this daemon's location has. */
export function DaemonProjects({
  daemon,
  read,
}: {
  daemon: Daemon;
  read: DaemonReadResult<ProjectLocations>;
}) {
  return (
    <section
      aria-labelledby="daemon-projects-heading"
      data-testid="daemon-projects"
    >
      <h2
        id="daemon-projects-heading"
        className="mb-2 t-label text-[var(--color-fg-mute)]"
      >
        Projects
      </h2>
      {read.isLoading && <p className="daemon-projects-hint">Loading projects…</p>}
      {read.errorKind === "locations_unsupported" && (
        <p className="daemon-projects-hint">
          This Sacrum does not support project locations yet. Update it to
          choose projects here.
        </p>
      )}
      {read.error && read.errorKind !== "locations_unsupported" && (
        <div className="daemon-projects-read-error" role="alert">
          <span>
            {read.errorKind === "unavailable"
              ? "Sacrum could not be reached."
              : read.error}
            {read.data && " Showing the last known state."}
          </span>
          <Button variant="ghost" size="sm" onClick={read.refetch}>
            Retry
          </Button>
        </div>
      )}
      {read.data && read.connectionId && (
        <ProjectList
          daemonId={daemon.id}
          known={read.data}
          connectionId={read.connectionId}
        />
      )}
    </section>
  );
}
