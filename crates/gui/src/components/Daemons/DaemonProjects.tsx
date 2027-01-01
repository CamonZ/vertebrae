import { useState } from "react";
import type {
  Daemon,
  EnrolledLocation,
  ProjectLocations,
  TargetObservation,
} from "../../bindings";
import { daemonErrorKind } from "../../daemons/errors";
import {
  NO_CLONING,
  STANDING,
  checkoutAges,
  explainReport,
  explainStanding,
  locationOfDaemon,
  projectLocationErrorMessage,
  projectsAt,
  type ProjectGroups,
  type ProjectHere,
} from "../../daemons/projectLocations";
import { reportedRevisions } from "../../daemons/revisionFreshness";
import type { DaemonReadResult } from "../../daemons/useDaemonQuery";
import { useSetProjectLocation } from "../../hooks/useProjectLocations";
import { useRevisionFreshness } from "../../hooks/useRevisionFreshness";
import { useNow } from "../../hooks/useWorktreePr";
import { errorMessage } from "../../query";
import { Badge } from "../atoms/Badge";
import { Button } from "../atoms/Button";
import { RevisionFreshness } from "./RevisionFreshness";

const AGE_REFRESH_MS = 15_000;

function ProjectState({ project, changingTo }: { project: ProjectHere; changingTo: boolean | null }) {
  if (changingTo !== null) return <Badge>{changingTo ? "Allowing…" : "Blocking…"}</Badge>;
  if (!project.checkout) return null;

  const { label, intent } = STANDING[project.checkout.standing];
  return <Badge intent={intent} dot>{label}</Badge>;
}

function ProjectNotes({
  project,
  target,
  isOffline,
  now,
}: {
  project: ProjectHere;
  target: TargetObservation | null;
  isOffline: boolean;
  now: Date;
}) {
  const explanation = explainStanding(project);
  const facts = [
    checkoutAges(project, now),
    project.elsewhere.length > 0 && `Also at ${project.elsewhere.join(", ")}.`,
  ].filter(Boolean);

  return (
    <>
      {project.reported && (
        <RevisionFreshness
          reported={project.reported}
          isOffline={isOffline}
          target={target}
          now={now}
        />
      )}
      {explanation && <p className="daemon-project-note">{explanation}</p>}
      {facts.length > 0 && <p className="daemon-project-note">{facts.join(" ")}</p>}
    </>
  );
}

function ProjectRow({
  project,
  target,
  location,
  connectionId,
  now,
}: {
  project: ProjectHere;
  target: TargetObservation | null;
  location: EnrolledLocation;
  connectionId: string;
  now: Date;
}) {
  const change = useSetProjectLocation(connectionId, project.id, location.id);
  const allows = project.checkout?.policy !== "allowed";
  const action = allows ? "Allow" : "Block";

  return (
    <li className="daemon-project" data-testid={`daemon-project-${project.id}`}>
      <span className="daemon-project-name" title={project.name}>
        {project.name}
      </span>
      <span className="daemon-project-state" role="status">
        <ProjectState project={project} changingTo={change.isPending ? change.variables : null} />
      </span>
      <Button
        size="sm"
        variant={project.checkout?.standing === "needs_approval" ? "secondary" : "ghost"}
        aria-label={`${action} ${project.name} at ${location.name}`}
        aria-disabled={change.isPending}
        onClick={() => {
          if (!change.isPending) change.mutate(allows);
        }}
      >
        {action}
      </Button>
      <ProjectNotes
        project={project}
        target={target}
        isOffline={!location.online}
        now={now}
      />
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

/**
 * One list for all groups, so that a project keeps its row, and the keyboard
 * its place, when a change moves it to another group.
 */
function ProjectGroupList({
  groups,
  location,
  connectionId,
}: {
  groups: ProjectGroups;
  location: EnrolledLocation;
  connectionId: string;
}) {
  const [showsAbsent, setShowsAbsent] = useState(false);
  const now = new Date(useNow(AGE_REFRESH_MS));
  const { found, blocked, absent } = groups;
  // Only an allowed project has a reported commit, and those are never blocked.
  const targetOf = useRevisionFreshness(connectionId, reportedRevisions(found));

  const rows = (projects: readonly ProjectHere[]) =>
    projects.map((project) => (
      <ProjectRow
        key={project.id}
        project={project}
        target={targetOf(project.id)}
        location={location}
        connectionId={connectionId}
        now={now}
      />
    ));

  return (
    <>
      <p className="daemon-projects-hint">{explainReport(location, now)}</p>
      <ul className="daemon-project-list">
        {[
          ...rows(found),
          found.length === 0 && (
            <li key="none-found" className="daemon-project-note">
              No project has been found at this location yet.
            </li>
          ),
          blocked.length > 0 && (
            <li key="blocked" className="daemon-project-group">
              <h3>Blocked by you</h3>
            </li>
          ),
          ...rows(blocked),
          absent.length > 0 && (
            <li key="absent" className="daemon-project-group">
              <h3>
                <button
                  type="button"
                  className="daemon-group-head"
                  aria-expanded={showsAbsent}
                  onClick={() => { setShowsAbsent(!showsAbsent); }}
                >
                  <svg aria-hidden="true" viewBox="0 0 24 24" className="daemon-group-chev" fill="none" stroke="currentColor" strokeWidth={2.2} strokeLinecap="round" strokeLinejoin="round">
                    <path d="m9 6 6 6-6 6" />
                  </svg>
                  No checkout reported
                  <span className="daemon-group-count">{absent.length}</span>
                </button>
              </h3>
              {showsAbsent && <p className="daemon-project-note">{NO_CLONING}</p>}
            </li>
          ),
          ...rows(showsAbsent ? absent : []),
        ]}
      </ul>
      <p className="daemon-projects-hint">
        Blocking a project stops new work here where the project only runs at
        allowed locations. Its files stay on the machine.
      </p>
    </>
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
  if (!location) {
    return (
      <p className="daemon-projects-hint">
        This daemon has no location yet. Update Vertebrae on its machine to
        see its projects here.
      </p>
    );
  }
  if (known.projects.length === 0) {
    return (
      <p className="daemon-projects-hint">This account has no projects yet.</p>
    );
  }

  return (
    <ProjectGroupList
      key={location.id}
      groups={projectsAt(known, location.id)}
      location={location}
      connectionId={connectionId}
    />
  );
}

/** The projects that this daemon's location has, and why work can or cannot start there. */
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
          see its projects here.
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
