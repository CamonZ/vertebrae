import type { ReactNode } from "react";
import type { Signal } from "../../../../bindings";
import type { FilePatch } from "../../../thread/toolChange/diffLineMapper";
import type { CodeEntity } from "../../codeEntity";
import { scopeEntity, type ScopeSignals } from "../scopeSignals";
import { useDigDeeper } from "./digDeeper";
import { SignalChips } from "./SignalChip";

/**
 * Signals that one entity (a file, its change, a function, block or hunk)
 * fires, whose Dig deeper opens that entity's one discussion.
 */
export function ScopedSignalChips({
  signals,
  entity,
  file,
  label,
  tag,
  moderateVisible,
}: {
  signals: readonly Signal[];
  entity: CodeEntity;
  file: FilePatch | undefined;
  label: string;
  /** Visible name of the scope the signals apply to. */
  tag?: ReactNode;
  /** How many moderate signals get a chip; the rest are listed from a count. */
  moderateVisible?: number;
}) {
  const digDeeper = useDigDeeper(file, entity, signals);
  return (
    <SignalChips
      signals={signals}
      label={label}
      tag={tag}
      moderateVisible={moderateVisible}
      onDigDeeper={digDeeper}
    />
  );
}

const SCOPE_TITLES = { block: "Block", function: "Function" } as const;

export function ScopeSignalRow({
  scope,
  file,
}: {
  scope: ScopeSignals;
  file: FilePatch | undefined;
}) {
  const title = SCOPE_TITLES[scope.scope];
  return (
    <div className="signal-row" data-signal-scope={scope.scope}>
      <ScopedSignalChips
        signals={scope.signals}
        entity={scopeEntity(scope)}
        file={file}
        label={`${title} signals`}
        tag={
          scope.name ? (
            <>
              {title} <code>{scope.name}</code>
            </>
          ) : (
            `${title} ${String(scope.start)}–${String(scope.end)}`
          )
        }
      />
    </div>
  );
}
