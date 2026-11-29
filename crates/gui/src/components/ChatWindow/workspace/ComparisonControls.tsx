import type { RefObject } from "react";
import type { ComparisonEndpoint } from "../../../bindings";
import { ComparisonSelect } from "./ComparisonSelect";
import type { ComparisonChoices } from "./useComparisonChoices";

export type DiffStyle = "unified" | "split";

const shortRef = (name: string) => name.replace(/^refs\/(heads|remotes)\//, "");

/**
 * The worktree's base and target selects (each only reports a known
 * endpoint). The PR view compares the PR's own commits, so it shows none.
 * The source switch, diff layout and refresh are ⌘K commands.
 */
export function ComparisonControls({
  prShown,
  comparison,
  base,
  target,
  baseBranch,
  baseButton,
  targetButton,
  onBaseChange,
  onTargetChange,
}: {
  /** Whether the linked PR's changes are shown, not the worktree's. */
  prShown: boolean;
  comparison: ComparisonChoices;
  base: ComparisonEndpoint | null;
  target: ComparisonEndpoint;
  /** The default base's branch name, once a load has reported it. */
  baseBranch: string | null;
  baseButton: RefObject<HTMLButtonElement | null>;
  targetButton: RefObject<HTMLButtonElement | null>;
  /** null: the default branch. */
  onBaseChange(endpoint: ComparisonEndpoint | null): void;
  onTargetChange(endpoint: ComparisonEndpoint): void;
}) {
  if (prShown) return null;
  const { choices, selectedKey, endpointFor } = comparison;
  const choiceOptions = choices.map((choice) => ({
    value: JSON.stringify(choice.endpoint),
    label: shortRef(choice.label),
  }));
  return (
    <div className="changes-comparison-controls">
      <label>
        Base
        <ComparisonSelect
          label="Comparison base"
          buttonRef={baseButton}
          value={base ? selectedKey(base) : "auto"}
          onChange={(value) => {
            const endpoint = value === "auto" ? null : endpointFor(value);
            if (endpoint !== undefined) onBaseChange(endpoint);
          }}
          options={[
            {
              value: "auto",
              label: baseBranch
                ? `${shortRef(baseBranch)} (default)`
                : "Default branch",
            },
            { value: "head", label: "HEAD (current commit)" },
            ...choiceOptions,
          ]}
        />
      </label>
      <label>
        Compare
        <ComparisonSelect
          label="Comparison target"
          buttonRef={targetButton}
          value={selectedKey(target)}
          onChange={(value) => {
            const endpoint = endpointFor(value);
            if (endpoint) onTargetChange(endpoint);
          }}
          options={[
            { value: "working", label: "Working tree (current changes)" },
            { value: "head", label: "HEAD (current commit)" },
            ...choiceOptions,
          ]}
        />
      </label>
    </div>
  );
}
