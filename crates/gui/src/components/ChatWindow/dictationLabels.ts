import type { DictationPhase } from "../../dictation/dictation";

export const PHASE_LABEL: Record<DictationPhase, string> = {
  starting: "Starting the microphone…",
  recording: "Listening…",
  transcribing: "Transcribing…",
};
