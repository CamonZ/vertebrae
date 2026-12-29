import { vi } from "vitest";
import type { DictationEvent } from "../bindings";

/** Must not import the bindings it stands in for. */

type Listener = (event: { event: string; id: number; payload: DictationEvent }) => void;
export const listeners = new Set<Listener>();

/** For `vi.mock("../bindings")`. */
export function dictationBindings() {
  const ok = () => vi.fn(() => Promise.resolve({ status: "ok", data: null }));
  return {
    commands: { startDictation: ok(), stopDictation: ok(), cancelDictation: ok(), dictationVoice: ok() },
    events: {
      dictationEvent: {
        listen: vi.fn((listener: Listener) => {
          listeners.add(listener);
          return Promise.resolve(() => { listeners.delete(listener); });
        }),
      },
    },
  };
}
