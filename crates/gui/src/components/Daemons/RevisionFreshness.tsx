import type { ReportedRevision, TargetObservation } from "../../bindings";
import { describeFreshness, shortRevision } from "../../daemons/revisionFreshness";
import { formatAgo } from "../../utils/formatRelative";

function Commit({
  revision,
  label,
  at,
  now,
}: {
  revision: string;
  label: string;
  at: string;
  now: Date;
}) {
  return (
    <span>
      <code title={revision}>{shortRevision(revision)}</code> {label}{" "}
      <time dateTime={at} title={new Date(at).toLocaleString()}>
        {formatAgo(at, now)}
      </time>
    </span>
  );
}

/** How current the commit is, whether or not the location is ready. */
export function RevisionFreshness({
  reported,
  isOffline,
  target,
  now,
}: {
  reported: ReportedRevision;
  isOffline: boolean;
  target: TargetObservation | null;
  now: Date;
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
