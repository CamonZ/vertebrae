import { useEffect, useMemo, useState, type Ref } from "react";
import { AuroraWords, type AuroraClock } from "../../dictation/aurora/AuroraWords";
import type { AuroraOptions } from "../../dictation/aurora/scene";
import type { DictationPhase } from "../../dictation/dictation";
import type { DraftDictation } from "../../dictation/useDraftDictation";
import { voiceOf, type VoiceSource } from "../../dictation/voiceFeed";
import { PHASE_LABEL } from "./dictationLabels";

interface DictationStageProps {
  phase: DictationPhase;
  /** The words so far. */
  preview: string;
  /** Seconds recorded. */
  elapsed: number;
  /** The draft has no text yet, so the words can take its place. */
  draftEmpty: boolean;
  /** For an editor with little room. */
  compact?: boolean;
  voice: VoiceSource | null;
  onStop: () => void;
  onCancel: () => void;
  aurora?: AuroraOptions;
  clock?: Ref<AuroraClock>;
}

const clockText = (seconds: number) =>
  `${String(Math.floor(seconds / 60))}:${String(Math.floor(seconds % 60)).padStart(2, "0")}`;

/** What is being dictated, inside the composer below the draft. */
export function DictationStage(props: DictationStageProps) {
  const { phase, preview, elapsed, draftEmpty, compact, voice, onStop, onCancel, aurora, clock } = props;
  const transcribing = phase === "transcribing";
  return (
    // Escape cancels the dictation instead of closing the chat.
    <div
      className="hc-dictation-stage"
      data-phase={phase}
      data-over-draft={draftEmpty || undefined}
      data-compact={compact || undefined}
      data-escape-claim=""
      data-testid="dictation-notice"
    >
      <AuroraWords text={preview} hint={PHASE_LABEL[phase]} voice={voice} options={aurora} clock={clock} />
      <div className="hc-dictation-time">
        <span className="hc-dictation-dot" aria-hidden="true" />
        <span role="timer" aria-label="Recorded time" data-testid="dictation-time">{clockText(elapsed)}</span>
      </div>
      {/* The hint says so while there are no words. */}
      {transcribing && preview && <span className="hc-dictation-state" aria-hidden="true">{PHASE_LABEL.transcribing}</span>}
      <button
        type="button"
        className="hc-dictation-cancel"
        aria-label="Cancel dictation"
        aria-keyshortcuts="Escape"
        title="Cancel (Esc)"
        onMouseDown={keepFocus}
        onClick={onCancel}
      >
        <svg aria-hidden="true" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
        </svg>
      </button>
      <button
        type="button"
        className="hc-dictation-stop"
        aria-label="Stop dictation"
        title={transcribing ? PHASE_LABEL.transcribing : "Stop and insert the text"}
        disabled={transcribing}
        onMouseDown={keepFocus}
        onClick={onStop}
      >
        <span aria-hidden="true" />
      </button>
    </div>
  );
}

/** The caret marks where the text goes, so the message box keeps focus. */
const keepFocus = (event: { preventDefault: () => void }) => { event.preventDefault(); };

export function LiveDictationStage({ dictation, draftEmpty = false, compact = false }: {
  dictation: DraftDictation;
  draftEmpty?: boolean;
  compact?: boolean;
}) {
  const { sessionId, phase, preview, recorded, toggle, cancel, returnFocus } = dictation;
  const recording = phase === "recording";
  const voice = useMemo(() => (sessionId && recording ? voiceOf(sessionId) : null), [sessionId, recording]);
  const elapsed = useElapsed(recorded);
  if (!phase) return null;
  return (
    <DictationStage
      // Another dictation starts from nothing.
      key={sessionId}
      phase={phase}
      preview={preview}
      elapsed={elapsed}
      draftEmpty={draftEmpty}
      compact={compact}
      voice={voice}
      onStop={() => { returnFocus(); toggle(); }}
      onCancel={() => { returnFocus(); cancel(); }}
    />
  );
}

/** Whole seconds, counted until the recording ends. */
function useElapsed({ from, until }: DraftDictation["recorded"]) {
  const [, tick] = useState(0);
  useEffect(() => {
    if (from === null || until !== null) return;
    const timer = setInterval(() => { tick((ticks) => ticks + 1); }, 250);
    return () => { clearInterval(timer); };
  }, [from, until]);
  return from === null ? 0 : Math.floor(((until ?? Date.now()) - from) / 1000);
}
