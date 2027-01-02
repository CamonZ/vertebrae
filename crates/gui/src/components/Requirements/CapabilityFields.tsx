import type { CapabilityKind, PlacementAlternative, PlacementRequirement } from "../../bindings";
import { Button } from "../atoms/Button";
import { Input } from "../atoms/Input";
import { Select } from "../atoms/Select";
import { NEW_ALTERNATIVE, VERBATIM, hasVersions, isNamed, withKind } from "./requirements";

const MOST_ALTERNATIVES = 8;

const KINDS: { value: CapabilityKind; label: string; example: string }[] = [
  { value: "tool", label: "Tool", example: "e.g. rust" },
  { value: "service", label: "Service", example: "e.g. docker" },
  { value: "os", label: "System", example: "e.g. linux" },
  { value: "provider", label: "Provider", example: "e.g. anthropic" },
  { value: "harness", label: "Harness", example: "e.g. codex" },
];

interface AlternativeRowProps {
  label: string;
  alternative: PlacementAlternative;
  disabled: boolean;
  showGaps: boolean;
  onChange: (alternative: PlacementAlternative) => void;
  onRemove: () => void;
}

function AlternativeRow({ label, alternative, disabled, showGaps, onChange, onRemove }: AlternativeRowProps) {
  const { kind, name } = alternative;
  const version = (bound: "minimum_version" | "below_version", shown: string) => (
    <label className="flex items-center gap-1.5 text-secondary text-[var(--color-fg-mute)]">
      {shown}
      <span className="w-16">
        <Input
          aria-label={`${label}: ${shown === "from" ? "lowest version" : "below version"}`}
          value={alternative[bound] ?? ""}
          placeholder="any"
          {...VERBATIM}
          disabled={disabled}
          onChange={(event) => { onChange({ ...alternative, [bound]: event.target.value.trim() || null }); }}
        />
      </span>
    </label>
  );

  return (
    <div className="flex items-center gap-2">
      <span className="w-28 shrink-0">
        <Select
          aria-label={`${label}: kind`}
          value={kind}
          options={KINDS}
          disabled={disabled}
          onChange={(event) => { onChange(withKind(alternative, event.target.value as CapabilityKind)); }}
        />
      </span>
      <span className="min-w-0 flex-1">
        <Input
          aria-label={`${label}: name`}
          value={name}
          placeholder={KINDS.find(({ value }) => value === kind)?.example}
          invalid={showGaps && !isNamed(name)}
          disabled={disabled}
          {...VERBATIM}
          onChange={(event) => { onChange({ ...alternative, name: event.target.value }); }}
        />
      </span>
      {hasVersions(kind) && version("minimum_version", "from")}
      {hasVersions(kind) && version("below_version", "below")}
      <Button size="sm" variant="ghost" aria-label={`Remove ${label}`} disabled={disabled} onClick={onRemove}>
        Remove
      </Button>
    </div>
  );
}

interface CapabilityFieldsProps {
  requirements: readonly PlacementRequirement[];
  disabled: boolean;
  showGaps: boolean;
  onChange: (requirements: PlacementRequirement[]) => void;
}

/** Every requirement must be met, each by any one of its alternatives. */
export function CapabilityFields({ requirements, disabled, showGaps, onChange }: CapabilityFieldsProps) {
  const setAlternatives = (index: number, any_of: PlacementAlternative[]) => {
    const changed = requirements.map((each, at) => (at === index ? { any_of } : each));
    onChange(changed.filter((each) => each.any_of.length > 0));
  };

  return (
    <div className="space-y-2">
      {requirements.map(({ any_of }, index) => {
        const title = `Requirement ${String(index + 1)}`;

        return (
          <fieldset key={index} className="space-y-2 rounded-[var(--radius-md)] border border-[var(--color-line)] p-2">
            <legend className="sr-only">{title}</legend>
            {any_of.map((alternative, at) => (
              <div key={at} className="space-y-2">
                {at > 0 && <p className="text-secondary text-[var(--color-fg-mute)]">or</p>}
                <AlternativeRow
                  label={at === 0 ? title : `${title}, alternative ${String(at + 1)}`}
                  alternative={alternative}
                  disabled={disabled}
                  showGaps={showGaps}
                  onChange={(changed) => { setAlternatives(index, any_of.map((each, other) => (other === at ? changed : each))); }}
                  onRemove={() => { setAlternatives(index, any_of.filter((_, other) => other !== at)); }}
                />
              </div>
            ))}
            {any_of.length < MOST_ALTERNATIVES && (
              <Button
                size="sm"
                variant="ghost"
                aria-label={`Add an alternative to ${title}`}
                disabled={disabled}
                onClick={() => { setAlternatives(index, [...any_of, NEW_ALTERNATIVE]); }}
              >
                Or something else…
              </Button>
            )}
          </fieldset>
        );
      })}
      <Button size="sm" disabled={disabled} onClick={() => { onChange([...requirements, { any_of: [NEW_ALTERNATIVE] }]); }}>
        Add a requirement
      </Button>
    </div>
  );
}
