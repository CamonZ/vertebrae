import type { DraftDictation } from "../../dictation/useDraftDictation";
import type { DictationPhase, DictationProblem } from "../../dictation/dictation";
import { ariaKeyShortcut, DICTATE_SHORTCUT, shortcutText } from "./chatShortcuts";
import { PHASE_LABEL } from "./dictationLabels";
import "./dictation.css";

const problemLabels = (draft: string): Record<DictationProblem, string> => ({
  microphone_denied:
    "Microphone access is off. Allow it for Vertebrae in the system's privacy settings, then try again.",
  microphone_unavailable: "No microphone found. Connect one, then try again.",
  microphone_lost: `The microphone was disconnected. Nothing was added to your ${draft}.`,
  recognizer_unavailable: "Dictation is not available because no speech model is installed.",
  recognizer_failed: `Your speech could not be transcribed. Nothing was added to your ${draft}.`,
  audio_overrun: `Transcription could not keep up with your speech. Nothing was added to your ${draft}.`,
  busy: "Another dictation is still finishing. Try again in a moment.",
  unavailable: `Dictation could not be started. Nothing was added to your ${draft}.`,
  no_speech: "No speech was heard.",
});

const buttonTitle = (phase: DictationPhase | null) => {
  if (phase === "transcribing") return PHASE_LABEL.transcribing;
  return phase ? "Stop and insert the text" : `Dictate · hold ${shortcutText(DICTATE_SHORTCUT)}`;
};

export function DictationButton({ dictation: { phase, toggle }, label = "Dictate", className = "hc-ctrl hc-dictate" }: {
  dictation: DraftDictation;
  label?: string;
  className?: string;
}) {
  const listening = phase === "starting" || phase === "recording";
  return (
    <button
      type="button"
      className={className}
      aria-label={label}
      aria-pressed={listening}
      aria-disabled={phase === "transcribing"}
      aria-keyshortcuts={ariaKeyShortcut(DICTATE_SHORTCUT)}
      title={buttonTitle(phase)}
      // The caret marks where the text goes, so the message box keeps focus.
      onMouseDown={(event) => { event.preventDefault(); }}
      onClick={toggle}
    >
      <svg className="h-4 w-4" aria-hidden="true" fill="none" stroke="currentColor" viewBox="0 0 24 24">
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={2}
          d="M12 3a3 3 0 0 0-3 3v5a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3zM5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"
        />
      </svg>
    </button>
  );
}

/** Says what dictation is doing, and shows why it added nothing to the `draft`. */
export function DictationNotice({ dictation, draft = "message" }: { dictation: DraftDictation; draft?: string }) {
  const { phase, problem, start, dismiss } = dictation;
  return (
    <>
      <div role="status" className="sr-only" data-testid="dictation-status">{phase && PHASE_LABEL[phase]}</div>
      {problem && (
        <div
          className="hc-composer-notice hc-dictation"
          data-tone={problem === "no_speech" ? undefined : "warn"}
          data-testid="dictation-problem"
        >
          <span className="hc-composer-notice-dot" aria-hidden="true" />
          <span className="hc-dictation-problem" role="alert">{problemLabels(draft)[problem]}</span>
          <button type="button" className="ctl ctl-quiet" onClick={start}>Try again</button>
          <button type="button" className="ctl ctl-quiet" onClick={dismiss}>Dismiss</button>
        </div>
      )}
    </>
  );
}
