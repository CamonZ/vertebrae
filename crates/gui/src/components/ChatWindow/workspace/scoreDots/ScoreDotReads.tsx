import type { KeyboardEvent, ReactNode, Ref } from "react";
import type { ComparisonScore } from "../../../../bindings";
import type { FilePatch } from "../../../thread/toolChange/diffLineMapper";
import { HunkDoing, HunkImportance } from "../hunkWalk/HunkClassification";
import { ScopeSignalRow, ScopedSignalChips } from "../signals/ScopeSignals";
import { scoreDotAttributes } from "./scoreDot";
import { FILE_READ_LABEL, lineDotLabel, type LineDot } from "./scoreMarks";
import "./scoreDots.shadow.css";

function closeOnEscape(onClose: () => void) {
  return (event: KeyboardEvent) => {
    if (event.key !== "Escape") return;
    event.stopPropagation();
    onClose();
  };
}

export function ScoreDot({
  label,
  open,
  onToggle,
  onClose,
  buttonRef,
}: {
  label: string;
  open: boolean;
  onToggle: () => void;
  onClose: () => void;
  buttonRef?: Ref<HTMLButtonElement>;
}) {
  return (
    <button
      type="button"
      ref={buttonRef}
      {...scoreDotAttributes(label, open)}
      onClick={(event) => {
        event.currentTarget.focus({ preventScroll: true });
        onToggle();
      }}
      onKeyDown={open ? closeOnEscape(onClose) : undefined}
    />
  );
}

export function LineDotRead({
  dot,
  file,
  onClose,
}: {
  dot: LineDot;
  file: FilePatch | undefined;
  onClose: () => void;
}) {
  const { hunk, fn } = dot;

  return (
    <div
      role="region"
      aria-label={lineDotLabel(dot)}
      className="score-dot-read"
      onKeyDown={closeOnEscape(onClose)}
    >
      {hunk && (
        <div className="signal-row" data-signal-scope="hunk">
          <span className="signal-scope">This hunk</span>
          {hunk.doing && <HunkDoing doing={hunk.doing} explained />}
          {hunk.importance && <HunkImportance importance={hunk.importance} />}
        </div>
      )}
      {fn && <ScopeSignalRow scope={fn} file={file} />}
    </div>
  );
}

export function FileDotRead({
  score,
  file,
  onClose,
}: {
  score: ComparisonScore;
  file: FilePatch | undefined;
  onClose: () => void;
}): ReactNode {
  return (
    <div
      role="region"
      aria-label={FILE_READ_LABEL}
      className="score-dot-read score-dot-read--file"
      onKeyDown={closeOnEscape(onClose)}
    >
      <ScopedSignalChips
        signals={score.signals}
        entity={{ kind: "file", path: score.path }}
        file={file}
        label="Whole file signals"
        tag="Whole file"
        moderateVisible={0}
      />
    </div>
  );
}
