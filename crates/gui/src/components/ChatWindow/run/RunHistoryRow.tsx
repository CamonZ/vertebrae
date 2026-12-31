import { listRow, rowTargetMark } from "../../../panes/rows";
import type { LocalChatRunRow } from "../../../utils/localChatSessionGroups";
import { formatRelative } from "../../../utils/formatRelative";
import { isActiveRunStatus, runStatusLabel } from "../../../utils/runState";

interface RunHistoryRowProps {
  row: LocalChatRunRow;
  isActive: boolean;
  onSelect: (row: LocalChatRunRow) => void;
}

function age(updatedAt: string): string {
  const relative = formatRelative(updatedAt);
  return relative === "Just now" ? "now" : relative.replace(/ ago$/, "");
}

/** A TaskRun row in the chat history panel. */
export function RunHistoryRow({
  row,
  isActive,
  onSelect,
}: RunHistoryRowProps) {
  const { run } = row;
  const shortId = run.id.slice(0, 8);
  const place = row.location ? ` on ${row.location.label}` : "";
  const title = `${row.label} ${shortId}${place}`;
  const working = isActiveRunStatus(run.status);

  return (
    <div
      {...listRow(run.id)}
      className="hc-mini-history-row"
      data-kind="run"
      data-run-id={run.id}
      data-active={isActive || undefined}
      data-completed={row.completed || undefined}
      data-activity={working ? "thinking" : undefined}
    >
      <div className="hc-mini-history-entry">
        <button
          type="button"
          {...rowTargetMark}
          className="hc-mini-history-open"
          onClick={() => { onSelect(row); }}
          title={`Open run ${run.id}${place}`}
          aria-label={`Open run ${title}`}
          aria-current={isActive ? "true" : undefined}
        >
          <span className="label">{row.label}</span>
          {row.location && <span className="hc-mini-history-run-location">on {row.location.label}</span>}
        </button>
        <div className="hc-mini-history-secondary">
          <div className="hc-mini-history-row-actions">
            <span
              className="hc-mini-history-run-status"
              data-status={run.status}
              title={`Run ${run.status}`}
            >
              {runStatusLabel(run.status)}
            </span>
            <span className="meta" title={run.id}>
              {shortId}
            </span>
          </div>
          <time
            className="meta"
            dateTime={row.updatedAt}
            title={row.updatedAt}
          >
            {age(row.updatedAt)}
          </time>
        </div>
      </div>
    </div>
  );
}
