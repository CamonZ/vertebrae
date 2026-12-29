import type { VoiceFrame } from "../../../bindings";
import type { DictationPhase } from "../../dictation";
import voices from "./voices.json";

/** What the preview plays. `crates/dictation/tests/voice.rs` makes the voices. */

export const VOICES = {
  /** A recorded sentence, see crates/dictation/tests/speech. */
  speech: voices.speech.map(frameOf),
  /** One tone from 110 Hz to 6 kHz. */
  sweep: voices.sweep.map(frameOf),
  /** 180 Hz, 800 Hz, 3.6 kHz, and 300 Hz with 2.4 kHz, equally loud, every 1.5 seconds. */
  tones: voices.tones.map(frameOf),
};

function frameOf(text: string, index: number): VoiceFrame {
  const [level = 0, flux = 0, ...bands] = (text.match(/../g) ?? []).map((value) => Number.parseInt(value, 16));
  return { sequence: index + 1, level, flux, bands };
}

export interface Script {
  voice: keyof typeof VOICES;
  draft: string;
  /** Each preview replaces the one before, from this second on. */
  partials: [second: number, text: string][];
  stop: number;
  final: [second: number, text: string];
}

const ENGLISH = "The Internet combines elements of both mass and interpersonal communication.";
const SPANISH = "Los luchadores compañeros de Luna también le rindieron homenaje.";
const LONG = Array.from({ length: 9 }, (_, part) => `Part ${String(part + 1)} says that the ${ENGLISH.slice(4, -1)}.`).join(" ");

export const SCRIPTS = {
  english: {
    voice: "speech",
    draft: "",
    partials: [
      [2, "The internet"],
      [2.6, "The internet combines elephants"],
      [3.2, "The Internet combines elements of both"],
      [4, "The Internet combines elements of both mass and interpersonal"],
      [4.8, ENGLISH],
    ],
    stop: 5.8,
    final: [6.4, ENGLISH],
  },
  spanish: {
    voice: "speech",
    draft: "Traduce: ",
    partials: [
      [1.8, "Los luchadores companeros"],
      [2.8, "Los luchadores compañeros de Luna"],
      [3.8, "Los luchadores compañeros de Luna también le rindieron"],
      [4.6, SPANISH],
    ],
    stop: 5.8,
    final: [6.4, `Traduce: ${SPANISH}`],
  },
  sweep: { voice: "sweep", draft: "", partials: [], stop: 4.2, final: [4.8, ""] },
  tones: { voice: "tones", draft: "", partials: [], stop: 6, final: [6.6, ""] },
  long: {
    voice: "speech",
    draft: "",
    partials: [[1.5, LONG], [2.5, `${LONG} And then some more words arrive.`]],
    stop: 5.8,
    final: [6.4, `${LONG} And then some more words arrive.`],
  },
} satisfies Record<string, Script>;

export type ScriptName = keyof typeof SCRIPTS;

export const lengthOf = ({ final }: Script) => final[0] + 1;

/** Moments worth a picture. */
export const MOMENTS = {
  listening: { script: "english", at: 0.9 },
  speech: { script: "english", at: 1.95 },
  "sweep-early": { script: "sweep", at: 1 },
  tone: { script: "sweep", at: 2.2 },
  "sweep-late": { script: "sweep", at: 3.4 },
  low: { script: "tones", at: 0.7 },
  middle: { script: "tones", at: 2.2 },
  high: { script: "tones", at: 3.7 },
  pair: { script: "tones", at: 5.2 },
  fading: { script: "tones", at: 5.6 },
  words: { script: "english", at: 2.52 },
  wrap: { script: "english", at: 5.2 },
  accents: { script: "spanish", at: 3.3 },
  long: { script: "long", at: 2.95 },
  transcribing: { script: "english", at: 6.3 },
  final: { script: "english", at: 7 },
} satisfies Record<string, { script: ScriptName; at: number }>;

export interface Shown {
  phase: DictationPhase | null;
  preview: string;
  elapsed: number;
  draft: string;
}

/** What the composer shows at a time. */
export function shownAt(script: Script, time: number): Shown {
  const { draft, partials, stop, final } = script;
  const elapsed = Math.floor(Math.min(time, stop));
  if (time >= final[0]) return { phase: null, preview: "", elapsed, draft: final[1] };
  const preview = partials.filter(([second]) => second <= time).at(-1)?.[1] ?? "";
  return { phase: time < stop ? "recording" : "transcribing", preview, elapsed, draft };
}
