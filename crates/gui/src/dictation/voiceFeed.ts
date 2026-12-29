import { commands, type VoiceFrame } from "../bindings";

/** Gives each new frame of a voice to `hear` until the returned function is called. */
export type VoiceSource = (hear: (frame: VoiceFrame) => void) => () => void;

const FRAME_MS = 1000 / 30;

/**
 * The voice of a recording session. It asks again only after the answer, so a
 * busy page skips frames instead of falling behind, and the service never waits.
 */
export const voiceOf = (sessionId: string): VoiceSource => (hear) => {
  let ended = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const ask = async () => {
    const asked = performance.now();
    try {
      const answer = await commands.dictationVoice(sessionId);
      if (ended) return;
      if (answer.status === "error") throw new Error(answer.error.message);
      if (answer.data) hear(answer.data);
    } catch (error) {
      // Dictation works without it.
      if (!ended) console.warn("The voice cannot be shown", error);
      return;
    }
    timer = setTimeout(() => { void ask(); }, Math.max(0, FRAME_MS - (performance.now() - asked)));
  };
  void ask();
  return () => {
    ended = true;
    clearTimeout(timer);
  };
};
