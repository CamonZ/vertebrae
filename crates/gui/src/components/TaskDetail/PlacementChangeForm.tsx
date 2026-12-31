import { useId } from "react";
import type { LocationCandidate, RequestedPlacement, TaskPlacement } from "../../bindings";
import { Input } from "../atoms/Input";
import { Select } from "../atoms/Select";
import {
  heldByWorktree,
  obstaclesAt,
  resolvedLabel,
  sharedRequirements,
  type PlacementDraft,
} from "./placement";
import { NOTE, WARNING, countTasks } from "./placementStyles";

const LEAVE_AS_IS = "leave";
const AUTOMATIC = "automatic";
const LABEL = "block text-secondary font-medium text-[var(--color-fg-soft)]";

function selectValue(requested: RequestedPlacement | null): string {
  if (!requested) return LEAVE_AS_IS;
  return requested.kind === "automatic" ? AUTOMATIC : requested.location_id;
}

function requestFrom(value: string): RequestedPlacement | null {
  if (value === LEAVE_AS_IS) return null;
  return value === AUTOMATIC ? { kind: "automatic" } : { kind: "pinned", location_id: value };
}

interface PlacementChangeFormProps {
  draft: PlacementDraft;
  /** The tasks that the change would apply to. */
  selected: readonly TaskPlacement[];
  locations: readonly LocationCandidate[];
  disabled: boolean;
  onChange: (draft: PlacementDraft) => void;
}

function LocationField({ draft, selected, locations, disabled, onChange }: PlacementChangeFormProps) {
  const value = selectValue(draft.requested);
  const pin = locations.find(({ location_id }) => location_id === value);
  const obstacles = pin ? obstaclesAt(value, selected, draft) : [];
  const pins = locations.flatMap(({ location_id, name }) =>
    location_id ? [{ value: location_id, label: `Only ${name}` }] : []
  );

  return (
    <div className="space-y-1">
      <span className={LABEL}>Location</span>
      <Select
        aria-label="Location"
        value={value}
        disabled={disabled}
        options={[
          { value: LEAVE_AS_IS, label: "Leave as is" },
          { value: AUTOMATIC, label: "Automatic (Sacrum picks a location that can run it)" },
          ...pins,
        ]}
        onChange={(event) => { onChange({ ...draft, requested: requestFrom(event.target.value) }); }}
      />
      {pin && obstacles.length > 0 && (
        <p className={WARNING}>
          Work cannot start at {pin.name} now: {obstacles.join(", ")}. Pinned tasks never run anywhere else.
        </p>
      )}
    </div>
  );
}

function RequirementsField({ draft, selected, disabled, onChange }: PlacementChangeFormProps) {
  const id = useId();
  const shared = sharedRequirements(selected);
  const requirements = draft.requirements ?? shared ?? "";
  const ignored = requirements !== "" && selected.some((placement) => !placement.requirements_enforced);

  return (
    <div className="space-y-1">
      <label htmlFor={id} className={LABEL}>Requirements</label>
      <Input
        id={id}
        value={requirements}
        disabled={disabled}
        placeholder={shared === null ? "Different per task; typing replaces them all" : "None"}
        aria-describedby={`${id}-note`}
        autoCorrect="off"
        autoCapitalize="none"
        spellCheck={false}
        onChange={(event) => { onChange({ ...draft, requirements: event.target.value }); }}
      />
      <p id={`${id}-note`} className={ignored ? WARNING : NOTE}>
        {ignored
          ? "This project does not enforce requirements, so Sacrum ignores them."
          : "Separated by commas, for example os:macos, tool:xcode or provider:anthropic."}
      </p>
    </div>
  );
}

function WorktreeField({ draft, selected, disabled, onChange }: PlacementChangeFormProps) {
  const held = heldByWorktree(selected, draft.requested);
  if (held.length === 0) return null;

  const places = held.map(
    (placement) => `${placement.key ?? placement.title} at ${resolvedLabel(placement) ?? "an unknown location"}`
  );
  const otherwise =
    draft.requested?.kind === "pinned"
      ? "Otherwise nothing changes for these tasks."
      : "Otherwise these tasks stay there.";

  return (
    <label className="flex cursor-pointer items-start gap-2">
      <input
        type="checkbox"
        className="mt-1 disabled:opacity-40"
        checked={draft.leaveWorktrees}
        disabled={disabled}
        onChange={(event) => { onChange({ ...draft, leaveWorktrees: event.target.checked }); }}
      />
      <span className="space-y-0.5">
        <span className="block text-content text-[var(--color-fg)]">
          Leave existing worktrees behind ({countTasks(held.length)})
        </span>
        <span className={`block ${NOTE}`}>
          {places.join(", ")}. The files stay there; the next run starts without them. {otherwise}
        </span>
      </span>
    </label>
  );
}

export function PlacementChangeForm(props: PlacementChangeFormProps) {
  return (
    <div className="space-y-4">
      <LocationField {...props} />
      <RequirementsField {...props} />
      <WorktreeField {...props} />
    </div>
  );
}
