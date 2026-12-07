import type { Signal } from "../../../../bindings";
import type { FilePatch } from "../../../thread/toolChange/diffLineMapper";
import type { ScopeSignals } from "../blockLabels";
import { useDigDeeper, type SignalScope } from "./digDeeper";
import { SignalChips } from "./SignalChip";

/**
 * Signals that one scope (a file, function, block or hunk) fires, whose Dig
 * deeper discusses that scope's lines in `file`.
 */
export function ScopedSignalChips({
  signals,
  scope,
  file,
  label,
}: {
  signals: readonly Signal[];
  scope: SignalScope;
  file: FilePatch | undefined;
  label: string;
}) {
  const digDeeper = useDigDeeper(file, scope);
  return (
    <SignalChips signals={signals} label={label} onDigDeeper={digDeeper} />
  );
}

const SCOPE_TITLES = { block: "Block", function: "Function" } as const;

/**
 * The signal rows of the blocks and functions whose first shown line is
 * `at`, each under that line.
 */
export function ScopeSignalRows({
  scopes = [],
  at,
  file,
}: {
  scopes: readonly ScopeSignals[] | undefined;
  at: { side: string; lineNumber: number };
  file: FilePatch | undefined;
}) {
  if (at.side !== "additions") return null;
  return scopes
    .filter((scope) => scope.anchor === at.lineNumber)
    .map((scope) => (
      <ScopeSignalRow
        key={scope.scope + ":" + scope.start}
        scope={scope}
        file={file}
      />
    ));
}

function ScopeSignalRow({
  scope,
  file,
}: {
  scope: ScopeSignals;
  file: FilePatch | undefined;
}) {
  const title = SCOPE_TITLES[scope.scope];
  return (
    <div className="signal-row" data-signal-scope={scope.scope}>
      <span>
        {title} {scope.start}–{scope.end}
      </span>
      <ScopedSignalChips
        signals={scope.signals}
        scope={scope}
        file={file}
        label={`${title} signals`}
      />
    </div>
  );
}
