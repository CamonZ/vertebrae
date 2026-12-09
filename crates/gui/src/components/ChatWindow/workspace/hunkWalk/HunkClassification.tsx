import type { ConfidenceBand } from "../../../../bindings";
import {
  IMPORTANCE,
  type HunkDoingRead,
  type HunkImportanceRead,
} from "./hunkClass";

const BAND_WORDS: Record<ConfidenceBand, string> = {
  moderate: "likely",
  strong: "very likely",
};

function sentenceCase(text: string): string {
  return text ? text.charAt(0).toUpperCase() + text.slice(1) : text;
}

export function HunkDoing({
  doing,
  explained = false,
}: {
  doing: HunkDoingRead;
  explained?: boolean;
}) {
  const band = BAND_WORDS[doing.band];

  return (
    <span
      className="hunk-read-doing"
      data-band={doing.band}
      title={explained ? undefined : `${sentenceCase(band)}: ${doing.meaning}`}
    >
      {sentenceCase(doing.label)}
      <span className={explained ? "hunk-read-band" : "sr-only"}>
        {explained ? band : `, ${band}`}
      </span>
      {explained && <span className="hunk-read-meaning">{doing.meaning}</span>}
    </span>
  );
}

export function HunkImportance({
  importance,
}: {
  importance: HunkImportanceRead;
}) {
  return (
    <span
      className="hunk-read-importance"
      data-importance={importance.id}
      title={importance.meaning}
    >
      <span className="hunk-read-importance-label">Importance</span>
      <span className="hunk-read-dots" role="img" aria-label={importance.label}>
        {"●".repeat(importance.filled)}
        {"○".repeat(IMPORTANCE.length - importance.filled)}
      </span>
    </span>
  );
}
