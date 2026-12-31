import type { RunLocation } from "../../hooks/useRunLocations";
import { Icon } from "../atoms/Icon";
import type { OverflowMenuItem } from "../molecules/OverflowMenu";

/** One checkable row per location, offered once there is a choice to make. */
export function runLocationItems(
  locations: readonly RunLocation[],
  chosen: RunLocation | null,
  onChoose: (location: RunLocation | null) => void
): OverflowMenuItem[] {
  if (locations.length < 2 && !chosen) return [];

  return locations.map((location, index) => {
    const checked = location.id === chosen?.id;
    return {
      key: `location-${location.id}`,
      label: `Runs on ${location.label}`,
      checked,
      separatorBefore: index === 0,
      onSelect: () => { onChoose(checked ? null : location); },
    };
  });
}

export function RunLocationBar({ location, onClear }: { location: RunLocation; onClear: () => void }) {
  return (
    <div className="hc-mini-history-location" data-mini-history-toggle>
      <span title={location.label}>Runs on {location.label}</span>
      <button type="button" className="hc-ctrl" aria-label="Show all locations" title="Show all locations" onClick={onClear}>
        <Icon size="xs" strokeWidth={2}>
          <path d="M6 6l12 12M18 6 6 18" />
        </Icon>
      </button>
    </div>
  );
}

export function NoRunsAtLocation({
  location,
  hasMore,
  onShowCompleted,
}: {
  location: RunLocation;
  hasMore: boolean;
  onShowCompleted?: (() => void) | undefined;
}) {
  const kind = onShowCompleted ? "active runs" : "runs";
  return (
    <div role="status" className="hc-mini-history-empty" data-testid="local-chat-history-no-location-runs">
      <span>
        No {kind} on {location.label}{hasMore ? " among the loaded runs" : ""}.{" "}
        {onShowCompleted && (
          <button type="button" data-mini-history-toggle onClick={onShowCompleted}>Show completed</button>
        )}
      </span>
    </div>
  );
}
