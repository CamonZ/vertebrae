import {
  useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, useSyncExternalStore, type Ref,
} from "react";
import { getThinkingLineRenderer, type SceneHandle } from "../../components/ThinkingLine";
import { useReducedMotion } from "../../hooks/useReducedMotion";
import type { VoiceSource } from "../voiceFeed";
import type { Place } from "./flights";
import { AuroraScene, type AuroraOptions } from "./scene";
import { AURORA_PROGRAMS } from "./shaders";
import { reviseWords, type Word } from "./words";

/** Moves time forward when the options are manual. */
export interface AuroraClock { advance: (seconds: number) => void }

interface AuroraWordsProps {
  text: string;
  /** Shown while there are no words. */
  hint: string;
  /** The voice while it is recorded, or null. Keep its identity. */
  voice: VoiceSource | null;
  /** Fixed for as long as this is mounted. */
  options?: AuroraOptions | undefined;
  clock?: Ref<AuroraClock> | undefined;
}

/**
 * The words said so far, as ordinary text, and behind them the landscape of the
 * voice whose grains become new words. Without motion or WebGL2 the words
 * just appear, beside a simple level. The picture fills the parent element.
 */
export function AuroraWords({ text, hint, voice, options, clock }: AuroraWordsProps) {
  const reducedMotion = useReducedMotion();
  const renderer = getThinkingLineRenderer();
  const supported = useSyncExternalStore(renderer.subscribe, () => renderer.isSceneAvailable(AURORA_PROGRAMS));
  const animated = supported && !reducedMotion;
  const words = useWords(text);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const regionRef = useRef<HTMLParagraphElement>(null);
  const surface = useRef<SceneHandle | null>(null);
  const [scene] = useState(() => new AuroraScene(options));
  /** Words that were here when the picture began, or already formed. */
  const seen = useRef(new Set(words.map(({ id }) => id)));

  useLayoutEffect(() => {
    const canvas = canvasRef.current;
    const stage = canvas?.parentElement;
    if (!animated || !canvas || !stage) return;
    scene.onReveal = (word, shown) => {
      const element = elementOf(regionRef.current, word);
      if (!element) return;
      element.style.opacity = shown < 1 ? String(shown) : "";
      element.style.filter = shown < 1 ? `blur(${((1 - shown) * 3).toFixed(2)}px)` : "";
    };
    const attached = renderer.attachScene(canvas, scene);
    surface.current = attached;
    const place = () => {
      attached.resize(stage.clientWidth, stage.clientHeight);
      const current = layoutOf(regionRef.current);
      moveWords(scene, (word) => current?.placeOf(word));
    };
    place();
    const sizes = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(place);
    sizes?.observe(stage);
    const views = typeof IntersectionObserver === "undefined" ? null : new IntersectionObserver((entries) => {
      for (const entry of entries) attached.setVisible(entry.isIntersecting);
    });
    views?.observe(canvas);
    return () => {
      sizes?.disconnect();
      views?.disconnect();
      for (const word of scene.forming) scene.settle(word);
      attached.dispose();
      surface.current = null;
    };
  }, [animated, renderer, scene]);

  useLayoutEffect(() => {
    const current = animated ? layoutOf(regionRef.current) : null;
    const present = new Set(words.map(({ id }) => id));
    moveWords(scene, (word) => (present.has(word) ? current?.placeOf(word) : null));
    for (const { id, text: said } of words) {
      const at = seen.current.has(id) ? null : current?.placeOf(id);
      if (current && at) scene.form(id, said, current.font, at, current.stage);
    }
    seen.current = present;
    surface.current?.invalidate();
  }, [animated, scene, words]);

  const meterRef = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (!voice) return;
    const show = (level: number) => {
      meterRef.current?.setAttribute("aria-valuenow", String(level));
    };
    scene.listen(true);
    surface.current?.invalidate();
    const stop = voice((frame) => {
      scene.hear(frame);
      show(Math.ceil((frame.level / 255) * METER_STEPS.length));
    });
    return () => {
      stop();
      scene.listen(false);
      show(0);
      surface.current?.invalidate();
    };
  }, [scene, voice]);

  useImperativeHandle(clock, () => ({
    advance: (seconds) => {
      scene.advance(seconds);
      surface.current?.invalidate();
    },
  }), [scene]);

  return (
    <>
      {animated && <canvas ref={canvasRef} className="hc-dictation-canvas" aria-hidden="true" data-testid="dictation-canvas" />}
      <p ref={regionRef} className="hc-dictation-words chat-composer-input" data-testid="dictation-preview">
        <span>
          {words.length === 0 && <span className="hc-dictation-hint" aria-hidden="true">{hint}</span>}
          {words.map(({ id, text: said }) => (
            <span key={id}>
              <span data-word={id}>{said}</span>
              {" "}
            </span>
          ))}
        </span>
      </p>
      {!animated && <LevelMeter meterRef={meterRef} />}
    </>
  );
}

const METER_STEPS = [1, 2, 3, 4, 5];

function LevelMeter({ meterRef }: { meterRef: Ref<HTMLSpanElement> }) {
  return (
    <span
      ref={meterRef}
      className="hc-dictation-meter"
      role="meter"
      aria-label="Microphone level"
      aria-valuemin={0}
      aria-valuemax={METER_STEPS.length}
      aria-valuenow={0}
    >
      {METER_STEPS.map((step) => <span key={step} />)}
    </span>
  );
}

const elementOf = (region: HTMLElement | null, word: number) =>
  region?.querySelector<HTMLElement>(`[data-word="${String(word)}"]`);

/** Where the words are now. Those scrolled out of sight have no place. */
function layoutOf(region: HTMLElement | null) {
  const stage = region?.parentElement?.getBoundingClientRect();
  if (!region || !stage) return null;
  const { top, bottom } = region.getBoundingClientRect();
  const { fontStyle, fontWeight, fontSize, fontFamily } = getComputedStyle(region);
  const placeOf = (word: number): Place | null => {
    const box = elementOf(region, word)?.getClientRects()[0];
    if (!box || box.bottom <= top + 1 || box.top >= bottom) return null;
    return { x: box.left - stage.left, y: box.top - stage.top, width: box.width, height: box.height };
  };
  return { stage, font: `${fontStyle} ${fontWeight} ${fontSize} ${fontFamily}`, placeOf };
}

function moveWords(scene: AuroraScene, placeOf: (word: number) => Place | null | undefined) {
  for (const word of scene.forming) {
    const place = placeOf(word);
    if (place) scene.move(word, place);
    else scene.settle(word);
  }
}

/** Words keep their identity while the preview is revised. */
function useWords(text: string): Word[] {
  const [shown, setShown] = useState(() => ({ text, words: reviseWords([], text) }));
  if (shown.text === text) return shown.words;
  const next = { text, words: reviseWords(shown.words, text) };
  setShown(next);
  return next.words;
}
